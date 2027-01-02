//! Local instruction combining and peephole canonicalization for SSA IR v3.

use crate::ssa::arena::{BlockId, TypeId, ValueId};
use crate::ssa::inst::{BinOp, FpCastOp, GepIndex, ICmpPred, Inst, InstNode};
use crate::ssa::module::{SsaFunction, SsaModuleData, ValueDef, ValueKind};
use crate::ssa::passes::const_prop::mask_u128;
use crate::ssa::passes::{
    SsaPass, ValueMap, compact_function, ensure_cfg_cache_len, resolve_replacement_dense,
    rewrite_uses_dense,
};
use crate::ssa::types::SsaTypeTable;
use crate::ssa::verify::SsaCfg;

/// Performs local cast, mask, zero-GEP, select, reflexive `ICmp`, same-operand `BinOp`,
/// and commutative canonicalization folds.
#[derive(Debug, Clone, Copy, Default)]
pub struct InstCombinePass;

impl SsaPass for InstCombinePass {
    fn name(&self) -> &'static str {
        "inst-combine"
    }

    fn preserves_cfg(&self) -> bool {
        true
    }

    fn run_on_module(&self, data: &mut SsaModuleData) -> bool {
        let mut cfg_cache = vec![None; data.functions.len()];
        self.run_on_module_with_cfg(data, &mut cfg_cache)
    }

    fn run_on_module_with_cfg(
        &self,
        data: &mut SsaModuleData,
        cfg_cache: &mut Vec<Option<SsaCfg>>,
    ) -> bool {
        ensure_cfg_cache_len(cfg_cache, data.functions.len());
        let types = &data.types;
        let mut scratch = InstCombineScratch::default();
        let mut changed = false;
        for (raw_fid, func) in data.functions.iter_mut() {
            if !func.is_declaration && !func.blocks.is_empty() && func.entry.is_some() {
                let cfg = cfg_cache[raw_fid as usize].get_or_insert_with(|| SsaCfg::build(func));
                changed |= combine_function(types, cfg, func, &mut scratch);
            }
        }
        changed
    }
}

fn val_ty(func: &SsaFunction, val: ValueId) -> Option<TypeId> {
    func.values.get(val.0).map(|d| d.ty)
}

fn def_inst(func: &SsaFunction, val: ValueId) -> Option<&Inst> {
    let ValueKind::Inst { block, index } = func.values.get(val.0)?.kind else {
        return None;
    };
    func.blocks
        .get(block.0)?
        .insts
        .get(index as usize)
        .map(|n| &n.inst)
}

fn const_masked(
    val: ValueId,
    consts: &ValueMap<(TypeId, u128)>,
    types: &SsaTypeTable,
) -> Option<u128> {
    let &(ty, raw) = consts.get(val)?;
    let bits = types.int_bits(ty)?;
    Some(raw & mask_u128(bits))
}

fn is_comm_binop(op: BinOp) -> bool {
    matches!(
        op,
        BinOp::Add | BinOp::Mul | BinOp::And | BinOp::Or | BinOp::Xor
    )
}

fn should_swap_comm(lhs: ValueId, rhs: ValueId, consts: &ValueMap<(TypeId, u128)>) -> bool {
    let lk = u8::from(consts.get(lhs).is_some());
    let rk = u8::from(consts.get(rhs).is_some());
    (lk, lhs.0) > (rk, rhs.0)
}

fn match_binop_const(
    func: &SsaFunction,
    val: ValueId,
    target_op: BinOp,
    replacements: &ValueMap<ValueId>,
    consts: &ValueMap<(TypeId, u128)>,
    types: &SsaTypeTable,
) -> Option<(ValueId, u128)> {
    let Inst::BinOp { op, lhs, rhs } = def_inst(func, val)? else {
        return None;
    };
    if *op != target_op {
        return None;
    }
    let l = resolve_replacement_dense(*lhs, replacements.as_slice());
    let r = resolve_replacement_dense(*rhs, replacements.as_slice());
    if let Some(m) = const_masked(r, consts, types) {
        Some((l, m))
    } else {
        const_masked(l, consts, types).map(|m| (r, m))
    }
}

fn redundant_zext_mask(
    func: &SsaFunction,
    zext_cand: ValueId,
    mask_cand: ValueId,
    result_ty: TypeId,
    consts: &ValueMap<(TypeId, u128)>,
    types: &SsaTypeTable,
) -> Option<ValueId> {
    let mask = const_masked(mask_cand, consts, types)?;
    let Inst::ZExt { val: inner, to } = def_inst(func, zext_cand)? else {
        return None;
    };
    if *to != result_ty {
        return None;
    }
    let src_bits = types.int_bits(val_ty(func, *inner)?)?;
    let dst_bits = types.int_bits(*to)?;
    if src_bits >= dst_bits {
        return None;
    }
    let src_mask = mask_u128(src_bits);
    ((mask & src_mask) == src_mask).then_some(zext_cand)
}

#[derive(Default)]
struct InstCombineScratch {
    consts: ValueMap<(TypeId, u128)>,
    replacements: ValueMap<ValueId>,
    pending_inserts: Vec<(BlockId, usize, InstNode)>,
}

fn combine_function(
    types: &SsaTypeTable,
    cfg: &SsaCfg,
    func: &mut SsaFunction,
    scratch: &mut InstCombineScratch,
) -> bool {
    let consts = &mut scratch.consts;
    let replacements = &mut scratch.replacements;
    let pending_inserts = &mut scratch.pending_inserts;
    consts.clear();
    replacements.clear();
    pending_inserts.clear();
    let mut changed = false;

    for &bb in &cfg.rpo {
        let inst_count = func.blocks.get(bb.0).map_or(0, |b| b.insts.len());
        for idx in 0..inst_count {
            let (inst, result, result_ty, span, debug_loc) = {
                let node = &func.blocks.get(bb.0).expect("rpo block exists").insts[idx];
                (
                    node.inst.clone(),
                    node.result,
                    node.result_ty,
                    node.span.clone(),
                    node.debug_loc.clone(),
                )
            };
            let mut replace_with: Option<ValueId> = None;
            let mut fold_const: Option<(TypeId, u128)> = None;
            let mut rewrite_node: Option<Inst> = None;

            match inst {
                Inst::ConstInt { ty, value } => {
                    consts.insert(result, (ty, value));
                }
                Inst::Trunc { val, to } if to == result_ty => {
                    let src = resolve_replacement_dense(val, replacements.as_slice());
                    if val_ty(func, src) == Some(result_ty) {
                        replace_with = Some(src);
                    } else if let Some(
                        Inst::ZExt {
                            val: inner,
                            to: mid,
                        }
                        | Inst::SExt {
                            val: inner,
                            to: mid,
                        },
                    ) = def_inst(func, src)
                    {
                        let inner_res = resolve_replacement_dense(*inner, replacements.as_slice());
                        if val_ty(func, inner_res) == Some(result_ty)
                            && types.int_bits(*mid) > types.int_bits(result_ty)
                        {
                            replace_with = Some(inner_res);
                        }
                    }
                }
                Inst::ZExt { val, to } | Inst::SExt { val, to } if to == result_ty => {
                    let src = resolve_replacement_dense(val, replacements.as_slice());
                    if val_ty(func, src) == Some(result_ty) {
                        replace_with = Some(src);
                    }
                }
                Inst::FpCast {
                    op: FpCastOp::FpTrunc | FpCastOp::FpExt,
                    val,
                    to,
                } if to == result_ty => {
                    let src = resolve_replacement_dense(val, replacements.as_slice());
                    if val_ty(func, src) == Some(result_ty) {
                        replace_with = Some(src);
                    }
                }
                Inst::BitCast { val, to } if to == result_ty => {
                    let src = resolve_replacement_dense(val, replacements.as_slice());
                    if val_ty(func, src) == Some(result_ty) {
                        replace_with = Some(src);
                    } else if let Some(Inst::BitCast { val: inner, .. }) = def_inst(func, src) {
                        let inner_res = resolve_replacement_dense(*inner, replacements.as_slice());
                        if val_ty(func, inner_res) == Some(result_ty) {
                            replace_with = Some(inner_res);
                        }
                    }
                }
                Inst::Gep { base, indices, .. } => {
                    if let [GepIndex::Elem(idx_v)] = indices.as_slice() {
                        let base_res = resolve_replacement_dense(base, replacements.as_slice());
                        let idx_res = resolve_replacement_dense(*idx_v, replacements.as_slice());
                        if const_masked(idx_res, consts, types) == Some(0)
                            && val_ty(func, base_res) == Some(result_ty)
                        {
                            replace_with = Some(base_res);
                        }
                    }
                }
                Inst::Select {
                    cond,
                    then_val,
                    else_val,
                } => {
                    let c = resolve_replacement_dense(cond, replacements.as_slice());
                    let t = resolve_replacement_dense(then_val, replacements.as_slice());
                    let e = resolve_replacement_dense(else_val, replacements.as_slice());
                    if t == e {
                        replace_with = Some(t);
                    } else if let Some(cv) = const_masked(c, consts, types) {
                        replace_with = Some(if cv != 0 { t } else { e });
                    } else if val_ty(func, c) == Some(SsaTypeTable::I1)
                        && const_masked(t, consts, types) == Some(1)
                        && const_masked(e, consts, types) == Some(0)
                    {
                        if let Some(dst_bits) = types.int_bits(result_ty) {
                            if dst_bits == 1 {
                                replace_with = Some(c);
                            } else {
                                rewrite_node = Some(Inst::ZExt {
                                    val: c,
                                    to: result_ty,
                                });
                            }
                        }
                    }
                }
                Inst::ICmp { pred, lhs, rhs } if result_ty == SsaTypeTable::I1 => {
                    let l = resolve_replacement_dense(lhs, replacements.as_slice());
                    let r = resolve_replacement_dense(rhs, replacements.as_slice());
                    if l == r && val_ty(func, l).is_some_and(|t| types.is_int(t)) {
                        let bit = match pred {
                            ICmpPred::Eq
                            | ICmpPred::Sle
                            | ICmpPred::Sge
                            | ICmpPred::Ule
                            | ICmpPred::Uge => 1_u128,
                            ICmpPred::Ne
                            | ICmpPred::Slt
                            | ICmpPred::Sgt
                            | ICmpPred::Ult
                            | ICmpPred::Ugt => 0_u128,
                        };
                        fold_const = Some((SsaTypeTable::I1, bit));
                    } else if matches!(pred, ICmpPred::Eq | ICmpPred::Ne)
                        && val_ty(func, l).is_some_and(|t| types.is_int(t) || types.is_ptr(t))
                        && should_swap_comm(lhs, rhs, consts)
                    {
                        rewrite_node = Some(Inst::ICmp {
                            pred,
                            lhs: rhs,
                            rhs: lhs,
                        });
                    }
                }
                Inst::BinOp { op, lhs, rhs } if types.is_int(result_ty) => {
                    let l = resolve_replacement_dense(lhs, replacements.as_slice());
                    let r = resolve_replacement_dense(rhs, replacements.as_slice());
                    let bits = types.int_bits(result_ty).expect("int type has bit width");
                    let width_mask = mask_u128(bits);
                    if l == r {
                        match op {
                            BinOp::And | BinOp::Or => replace_with = Some(l),
                            BinOp::Sub | BinOp::Xor => fold_const = Some((result_ty, 0)),
                            _ => {}
                        }
                    } else if op == BinOp::And {
                        if let Some(z) = redundant_zext_mask(func, l, r, result_ty, consts, types)
                            .or_else(|| redundant_zext_mask(func, r, l, result_ty, consts, types))
                        {
                            replace_with = Some(z);
                        } else if let Some((inner_op, outer_vid, outer_mask)) =
                            const_masked(r, consts, types)
                                .map(|m| (l, r, m))
                                .or_else(|| const_masked(l, consts, types).map(|m| (r, l, m)))
                        {
                            if let Some((x, m1)) = match_binop_const(
                                func,
                                inner_op,
                                BinOp::And,
                                replacements,
                                consts,
                                types,
                            ) {
                                let combined = (m1 & outer_mask) & width_mask;
                                if combined == 0 {
                                    fold_const = Some((result_ty, 0));
                                } else if combined == width_mask {
                                    replace_with = Some(x);
                                } else if combined == m1 {
                                    replace_with = Some(inner_op);
                                } else if combined == outer_mask {
                                    rewrite_node = Some(Inst::BinOp {
                                        op: BinOp::And,
                                        lhs: x,
                                        rhs: outer_vid,
                                    });
                                } else {
                                    let c_vid = ValueId(func.values.alloc(ValueDef {
                                        ty: result_ty,
                                        kind: ValueKind::Inst {
                                            block: bb,
                                            index: 0,
                                        },
                                    }));
                                    pending_inserts.push((
                                        bb,
                                        idx,
                                        InstNode {
                                            inst: Inst::ConstInt {
                                                ty: result_ty,
                                                value: combined,
                                            },
                                            result: c_vid,
                                            result_ty,
                                            span: span.clone(),
                                            debug_loc: debug_loc.clone(),
                                        },
                                    ));
                                    consts.insert(c_vid, (result_ty, combined));
                                    rewrite_node = Some(Inst::BinOp {
                                        op: BinOp::And,
                                        lhs: x,
                                        rhs: c_vid,
                                    });
                                }
                            }
                        }
                    } else if op == BinOp::Or {
                        if let Some((inner_op, outer_vid, outer_mask)) =
                            const_masked(r, consts, types)
                                .map(|m| (l, r, m))
                                .or_else(|| const_masked(l, consts, types).map(|m| (r, l, m)))
                        {
                            if let Some((x, m1)) = match_binop_const(
                                func,
                                inner_op,
                                BinOp::Or,
                                replacements,
                                consts,
                                types,
                            ) {
                                let combined = (m1 | outer_mask) & width_mask;
                                if combined == width_mask {
                                    fold_const = Some((result_ty, width_mask));
                                } else if combined == m1 {
                                    replace_with = Some(inner_op);
                                } else if combined == outer_mask {
                                    rewrite_node = Some(Inst::BinOp {
                                        op: BinOp::Or,
                                        lhs: x,
                                        rhs: outer_vid,
                                    });
                                } else {
                                    let c_vid = ValueId(func.values.alloc(ValueDef {
                                        ty: result_ty,
                                        kind: ValueKind::Inst {
                                            block: bb,
                                            index: 0,
                                        },
                                    }));
                                    pending_inserts.push((
                                        bb,
                                        idx,
                                        InstNode {
                                            inst: Inst::ConstInt {
                                                ty: result_ty,
                                                value: combined,
                                            },
                                            result: c_vid,
                                            result_ty,
                                            span: span.clone(),
                                            debug_loc: debug_loc.clone(),
                                        },
                                    ));
                                    consts.insert(c_vid, (result_ty, combined));
                                    rewrite_node = Some(Inst::BinOp {
                                        op: BinOp::Or,
                                        lhs: x,
                                        rhs: c_vid,
                                    });
                                }
                            }
                        }
                    }
                    if fold_const.is_none()
                        && replace_with.is_none()
                        && rewrite_node.is_none()
                        && is_comm_binop(op)
                        && should_swap_comm(lhs, rhs, consts)
                    {
                        rewrite_node = Some(Inst::BinOp {
                            op,
                            lhs: rhs,
                            rhs: lhs,
                        });
                    }
                }
                _ => {}
            }

            if let Some((ty, value)) = fold_const {
                let node = &mut func.blocks.get_mut(bb.0).expect("block exists").insts[idx];
                let new_inst = Inst::ConstInt { ty, value };
                if node.inst != new_inst {
                    node.inst = new_inst;
                    changed = true;
                }
                consts.insert(result, (ty, value));
            } else if let Some(target) = replace_with {
                if target != result {
                    replacements.insert(result, target);
                    if let Some(&c) = consts.get(target) {
                        consts.insert(result, c);
                    }
                }
            } else if let Some(new_inst) = rewrite_node {
                let node = &mut func.blocks.get_mut(bb.0).expect("block exists").insts[idx];
                if node.inst != new_inst {
                    node.inst = new_inst;
                    changed = true;
                }
            }
        }
    }

    changed |= rewrite_uses_dense(func, replacements);
    if !pending_inserts.is_empty() {
        for (bb, idx, node) in pending_inserts.drain(..).rev() {
            func.blocks
                .get_mut(bb.0)
                .expect("block exists")
                .insts
                .insert(idx, node);
        }
        compact_function(func, None);
        changed = true;
    }
    changed
}

//! Local instruction combining and peephole canonicalization for SSA IR v3.

use std::collections::BTreeMap;

use crate::ssa::arena::{TypeId, ValueId};
use crate::ssa::inst::{BinOp, FpCastOp, GepIndex, ICmpPred, Inst};
use crate::ssa::module::{SsaFunction, SsaModuleData, ValueKind};
use crate::ssa::passes::const_prop::mask_u128;
use crate::ssa::passes::{SsaPass, resolve_replacement, rewrite_uses_in_function};
use crate::ssa::types::SsaTypeTable;
use crate::ssa::verify::SsaCfg;

/// Performs local cast, zero-GEP, select, reflexive `ICmp`, and same-operand `BinOp` folds.
#[derive(Debug, Clone, Copy, Default)]
pub struct InstCombinePass;

impl SsaPass for InstCombinePass {
    fn name(&self) -> &'static str {
        "inst-combine"
    }

    fn run_on_module(&self, data: &mut SsaModuleData) -> bool {
        let types = &data.types;
        let mut changed = false;
        for (_, func) in data.functions.iter_mut() {
            if !func.is_declaration && !func.blocks.is_empty() && func.entry.is_some() {
                changed |= combine_function(types, func);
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
    consts: &BTreeMap<ValueId, (TypeId, u128)>,
    types: &SsaTypeTable,
) -> Option<u128> {
    let &(ty, raw) = consts.get(&val)?;
    let bits = types.int_bits(ty)?;
    Some(raw & mask_u128(bits))
}

fn combine_function(types: &SsaTypeTable, func: &mut SsaFunction) -> bool {
    let cfg = SsaCfg::build(func);
    let mut consts: BTreeMap<ValueId, (TypeId, u128)> = BTreeMap::new();
    let mut replacements: BTreeMap<ValueId, ValueId> = BTreeMap::new();
    let mut changed = false;

    for bb in cfg.rpo {
        let inst_count = func.blocks.get(bb.0).map_or(0, |b| b.insts.len());
        for idx in 0..inst_count {
            let (inst, result, result_ty) = {
                let node = &func.blocks.get(bb.0).expect("rpo block exists").insts[idx];
                (node.inst.clone(), node.result, node.result_ty)
            };
            let mut replace_with: Option<ValueId> = None;
            let mut fold_const: Option<(TypeId, u128)> = None;

            match inst {
                Inst::ConstInt { ty, value } => {
                    consts.insert(result, (ty, value));
                }
                Inst::Trunc { val, to } if to == result_ty => {
                    let src = resolve_replacement(val, &replacements);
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
                        let inner_res = resolve_replacement(*inner, &replacements);
                        if val_ty(func, inner_res) == Some(result_ty)
                            && types.int_bits(*mid) > types.int_bits(result_ty)
                        {
                            replace_with = Some(inner_res);
                        }
                    }
                }
                Inst::ZExt { val, to } | Inst::SExt { val, to } if to == result_ty => {
                    let src = resolve_replacement(val, &replacements);
                    if val_ty(func, src) == Some(result_ty) {
                        replace_with = Some(src);
                    }
                }
                Inst::FpCast {
                    op: FpCastOp::FpTrunc | FpCastOp::FpExt,
                    val,
                    to,
                } if to == result_ty => {
                    let src = resolve_replacement(val, &replacements);
                    if val_ty(func, src) == Some(result_ty) {
                        replace_with = Some(src);
                    }
                }
                Inst::BitCast { val, to } if to == result_ty => {
                    let src = resolve_replacement(val, &replacements);
                    if val_ty(func, src) == Some(result_ty) {
                        replace_with = Some(src);
                    } else if let Some(Inst::BitCast { val: inner, .. }) = def_inst(func, src) {
                        let inner_res = resolve_replacement(*inner, &replacements);
                        if val_ty(func, inner_res) == Some(result_ty) {
                            replace_with = Some(inner_res);
                        }
                    }
                }
                Inst::Gep { base, indices, .. } => {
                    if let [GepIndex::Elem(idx_v)] = indices.as_slice() {
                        let base_res = resolve_replacement(base, &replacements);
                        let idx_res = resolve_replacement(*idx_v, &replacements);
                        if const_masked(idx_res, &consts, types) == Some(0)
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
                    let c = resolve_replacement(cond, &replacements);
                    let t = resolve_replacement(then_val, &replacements);
                    let e = resolve_replacement(else_val, &replacements);
                    if t == e {
                        replace_with = Some(t);
                    } else if let Some(cv) = const_masked(c, &consts, types) {
                        replace_with = Some(if cv != 0 { t } else { e });
                    }
                }
                Inst::ICmp { pred, lhs, rhs } if result_ty == SsaTypeTable::I1 => {
                    let l = resolve_replacement(lhs, &replacements);
                    let r = resolve_replacement(rhs, &replacements);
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
                    }
                }
                Inst::BinOp { op, lhs, rhs } if types.is_int(result_ty) => {
                    let l = resolve_replacement(lhs, &replacements);
                    let r = resolve_replacement(rhs, &replacements);
                    if l == r {
                        match op {
                            BinOp::And | BinOp::Or => replace_with = Some(l),
                            BinOp::Sub | BinOp::Xor => fold_const = Some((result_ty, 0)),
                            _ => {}
                        }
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
                    if let Some(&c) = consts.get(&target) {
                        consts.insert(result, c);
                    }
                }
            }
        }
    }

    changed |= rewrite_uses_in_function(func, &replacements);
    changed
}

//! Constant propagation, folding, and safe algebraic identities for SSA IR v3.

use crate::ssa::arena::{BlockId, TypeId, ValueId};
use crate::ssa::inst::{BinOp, ICmpPred, Inst, InstNode, Term, UnaryOp};
use crate::ssa::module::{SsaFunction, SsaModuleData, ValueDef, ValueKind};
use crate::ssa::passes::mem2reg::compute_dom_tree;
use crate::ssa::passes::{
    SsaPass, ValueMap, compact_function, ensure_cfg_cache_len, rewrite_uses_dense,
};
use crate::ssa::types::SsaTypeTable;
use crate::ssa::verify::SsaCfg;

/// Propagates integer constants (including single-pred branch facts), folds pure operations,
/// and simplifies identities.
#[derive(Debug, Clone, Copy, Default)]
pub struct ConstPropPass;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ConstInt {
    ty: TypeId,
    value: u128,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EdgeConst {
    ty: TypeId,
    value: u128,
    dom_val: Option<ValueId>,
}

enum IdentityFold {
    ReplaceWith(ValueId),
    ConstZero,
}

impl SsaPass for ConstPropPass {
    fn name(&self) -> &'static str {
        "const-prop"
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
        let mut changed = false;
        for (raw_fid, func) in data.functions.iter_mut() {
            if !func.is_declaration && !func.blocks.is_empty() && func.entry.is_some() {
                let cfg = cfg_cache[raw_fid as usize].get_or_insert_with(|| SsaCfg::build(func));
                changed |= optimize_function(types, cfg, func);
            }
        }
        changed
    }
}

pub(super) fn mask_u128(bits: u16) -> u128 {
    debug_assert!((1..=128).contains(&bits));
    if bits == 128 {
        u128::MAX
    } else {
        (1_u128 << bits) - 1
    }
}

pub(super) fn sext_u128(val: u128, bits: u16) -> i128 {
    debug_assert!((1..=128).contains(&bits));
    let masked = val & mask_u128(bits);
    if bits == 128 {
        masked as i128
    } else {
        let shift = 128 - u32::from(bits);
        ((masked << shift) as i128) >> shift
    }
}

fn min_signed(bits: u16) -> i128 {
    debug_assert!((1..=128).contains(&bits));
    if bits == 128 {
        i128::MIN
    } else {
        -(1_i128 << (bits - 1))
    }
}

fn fold_binop(op: BinOp, bits: u16, lhs: u128, rhs: u128) -> Option<u128> {
    let mask = mask_u128(bits);
    let lhs_m = lhs & mask;
    let rhs_m = rhs & mask;
    match op {
        BinOp::Add => Some(lhs_m.wrapping_add(rhs_m) & mask),
        BinOp::Sub => Some(lhs_m.wrapping_sub(rhs_m) & mask),
        BinOp::Mul => Some(lhs_m.wrapping_mul(rhs_m) & mask),
        BinOp::And => Some((lhs_m & rhs_m) & mask),
        BinOp::Or => Some((lhs_m | rhs_m) & mask),
        BinOp::Xor => Some((lhs_m ^ rhs_m) & mask),
        BinOp::UDiv => (rhs_m != 0).then(|| (lhs_m / rhs_m) & mask),
        BinOp::URem => (rhs_m != 0).then(|| (lhs_m % rhs_m) & mask),
        BinOp::SDiv => {
            let ls = sext_u128(lhs_m, bits);
            let rs = sext_u128(rhs_m, bits);
            if rs == 0 || (ls == min_signed(bits) && rs == -1) {
                None
            } else {
                Some((ls.wrapping_div(rs) as u128) & mask)
            }
        }
        BinOp::SRem => {
            let ls = sext_u128(lhs_m, bits);
            let rs = sext_u128(rhs_m, bits);
            if rs == 0 || (ls == min_signed(bits) && rs == -1) {
                None
            } else {
                Some((ls.wrapping_rem(rs) as u128) & mask)
            }
        }
        BinOp::Shl => (rhs_m < u128::from(bits)).then(|| lhs_m.wrapping_shl(rhs_m as u32) & mask),
        BinOp::LShr => (rhs_m < u128::from(bits)).then(|| lhs_m >> (rhs_m as u32)),
        BinOp::AShr => (rhs_m < u128::from(bits))
            .then(|| ((sext_u128(lhs_m, bits) >> (rhs_m as u32)) as u128) & mask),
        BinOp::FAdd | BinOp::FSub | BinOp::FMul | BinOp::FDiv | BinOp::FRem => None,
    }
}

fn fold_unary(op: UnaryOp, bits: u16, operand: u128) -> Option<u128> {
    match op {
        UnaryOp::BitNot => Some((!operand) & mask_u128(bits)),
        UnaryOp::FNeg => None,
    }
}

fn fold_icmp(pred: ICmpPred, bits: u16, lhs: u128, rhs: u128) -> bool {
    let mask = mask_u128(bits);
    let lu = lhs & mask;
    let ru = rhs & mask;
    let ls = sext_u128(lu, bits);
    let rs = sext_u128(ru, bits);
    match pred {
        ICmpPred::Eq => lu == ru,
        ICmpPred::Ne => lu != ru,
        ICmpPred::Slt => ls < rs,
        ICmpPred::Sle => ls <= rs,
        ICmpPred::Sgt => ls > rs,
        ICmpPred::Sge => ls >= rs,
        ICmpPred::Ult => lu < ru,
        ICmpPred::Ule => lu <= ru,
        ICmpPred::Ugt => lu > ru,
        ICmpPred::Uge => lu >= ru,
    }
}

fn value_dominates_block_start(
    func: &SsaFunction,
    cfg: &SsaCfg,
    val: ValueId,
    use_bb: BlockId,
) -> bool {
    let Some(def) = func.values.get(val.0) else {
        return false;
    };
    match def.kind {
        ValueKind::Param { .. } => true,
        ValueKind::Inst { block, .. } => cfg.strictly_dominates(block, use_bb),
        ValueKind::CallBrResult { block } => {
            let Some(Term::CallBr {
                normal, indirect, ..
            }) = func.blocks.get(block.0).map(|b| &b.term)
            else {
                return false;
            };
            if indirect.contains(normal) || !cfg.strictly_dominates(block, *normal) {
                return false;
            }
            let sole_pred = cfg
                .predecessors
                .get(normal.0 as usize)
                .is_some_and(|preds| {
                    preds
                        .iter()
                        .filter(|p| cfg.reachable.get(p.0 as usize).copied().unwrap_or(false))
                        .all(|&p| p == block)
                });
            sole_pred && cfg.strictly_dominates(*normal, use_bb)
        }
    }
}

fn is_sole_pred(cfg: &SsaCfg, child: BlockId, parent: BlockId) -> bool {
    let preds = &cfg.predecessors[child.0 as usize];
    preds.len() == 1 && preds[0] == parent
}

fn is_const_int_inst(func: &SsaFunction, val: ValueId) -> bool {
    let Some(ValueKind::Inst { block, index }) = func.values.get(val.0).map(|d| d.kind) else {
        return false;
    };
    func.blocks
        .get(block.0)
        .and_then(|b| b.insts.get(index as usize))
        .is_some_and(|n| matches!(n.inst, Inst::ConstInt { .. }))
}

fn lookup_const(
    val: ValueId,
    consts: &ValueMap<ConstInt>,
    edge_consts: &ValueMap<EdgeConst>,
) -> Option<(ConstInt, bool)> {
    if let Some(&c) = consts.get(val) {
        Some((c, false))
    } else {
        edge_consts.get(val).map(|ec| {
            (
                ConstInt {
                    ty: ec.ty,
                    value: ec.value,
                },
                true,
            )
        })
    }
}

fn fold_identity_combined(
    op: BinOp,
    bits: u16,
    lhs: ValueId,
    rhs: ValueId,
    consts: &ValueMap<ConstInt>,
    edge_consts: &ValueMap<EdgeConst>,
) -> Option<(IdentityFold, bool)> {
    let all_ones = mask_u128(bits);
    let lc = lookup_const(lhs, consts, edge_consts).map(|(c, e)| (c.value & all_ones, e));
    let rc = lookup_const(rhs, consts, edge_consts).map(|(c, e)| (c.value & all_ones, e));
    match op {
        BinOp::Add | BinOp::Or | BinOp::Xor => {
            if let Some((0, e)) = rc {
                return Some((IdentityFold::ReplaceWith(lhs), e));
            }
            if let Some((0, e)) = lc {
                return Some((IdentityFold::ReplaceWith(rhs), e));
            }
            if op == BinOp::Xor && lhs == rhs {
                return Some((IdentityFold::ConstZero, false));
            }
            None
        }
        BinOp::Sub => {
            if let Some((0, e)) = rc {
                Some((IdentityFold::ReplaceWith(lhs), e))
            } else if lhs == rhs {
                Some((IdentityFold::ConstZero, false))
            } else {
                None
            }
        }
        BinOp::Mul => {
            if let Some((1, e)) = rc {
                Some((IdentityFold::ReplaceWith(lhs), e))
            } else if let Some((1, e)) = lc {
                Some((IdentityFold::ReplaceWith(rhs), e))
            } else if let Some((0, e)) = rc {
                Some((IdentityFold::ConstZero, e))
            } else if let Some((0, e)) = lc {
                Some((IdentityFold::ConstZero, e))
            } else {
                None
            }
        }
        BinOp::And => {
            if let Some((v, e)) = rc {
                if v == all_ones {
                    return Some((IdentityFold::ReplaceWith(lhs), e));
                }
                if v == 0 {
                    return Some((IdentityFold::ConstZero, e));
                }
            }
            if let Some((v, e)) = lc {
                if v == all_ones {
                    return Some((IdentityFold::ReplaceWith(rhs), e));
                }
                if v == 0 {
                    return Some((IdentityFold::ConstZero, e));
                }
            }
            None
        }
        BinOp::Shl | BinOp::LShr | BinOp::AShr => match rc {
            Some((0, e)) => Some((IdentityFold::ReplaceWith(lhs), e)),
            _ => None,
        },
        _ => None,
    }
}

fn collect_edge_facts(
    func: &SsaFunction,
    types: &SsaTypeTable,
    parent: BlockId,
    child: BlockId,
    consts: &ValueMap<ConstInt>,
    edge_consts: &ValueMap<EdgeConst>,
) -> Vec<(ValueId, EdgeConst)> {
    let mut facts = Vec::new();
    let Some(Term::CondBr {
        cond,
        then_bb,
        else_bb,
    }) = func.blocks.get(parent.0).map(|b| &b.term)
    else {
        return facts;
    };
    if then_bb == else_bb {
        return facts;
    }
    let is_then = if child == *then_bb {
        true
    } else if child == *else_bb {
        false
    } else {
        return facts;
    };

    if consts.get(*cond).is_none() {
        facts.push((
            *cond,
            EdgeConst {
                ty: SsaTypeTable::I1,
                value: u128::from(is_then),
                dom_val: None,
            },
        ));
    }

    let Some(ValueKind::Inst { block, index }) = func.values.get(cond.0).map(|d| d.kind) else {
        return facts;
    };
    let Some(Inst::ICmp { pred, lhs, rhs }) = func
        .blocks
        .get(block.0)
        .and_then(|b| b.insts.get(index as usize))
        .map(|n| &n.inst)
    else {
        return facts;
    };
    let matches_eq = (is_then && *pred == ICmpPred::Eq) || (!is_then && *pred == ICmpPred::Ne);
    if !matches_eq {
        return facts;
    }
    let l_const = lookup_const(*lhs, consts, edge_consts);
    let r_const = lookup_const(*rhs, consts, edge_consts);
    let pair = match (l_const, r_const) {
        (None, Some((rc, is_edge))) => Some((*lhs, *rhs, rc, is_edge)),
        (Some((lc, is_edge)), None) => Some((*rhs, *lhs, lc, is_edge)),
        _ => None,
    };
    if let Some((var, c_vid, c_val, is_edge)) = pair {
        let var_ty = func.values.get(var.0).map(|d| d.ty);
        if var_ty == Some(c_val.ty) {
            if let Some(bits) = types.int_bits(c_val.ty) {
                let dom_val = if !is_edge && is_const_int_inst(func, c_vid) {
                    Some(c_vid)
                } else {
                    edge_consts.get(c_vid).and_then(|ec| ec.dom_val)
                };
                facts.push((
                    var,
                    EdgeConst {
                        ty: c_val.ty,
                        value: c_val.value & mask_u128(bits),
                        dom_val,
                    },
                ));
            }
        }
    }
    facts
}

fn push_edge_fact(
    edge_consts: &mut ValueMap<EdgeConst>,
    undo_log: &mut Vec<(ValueId, Option<EdgeConst>)>,
    val: ValueId,
    fact: EdgeConst,
) {
    let prev = edge_consts.insert(val, fact);
    undo_log.push((val, prev));
}

fn pop_edge_facts(
    edge_consts: &mut ValueMap<EdgeConst>,
    undo_log: &mut Vec<(ValueId, Option<EdgeConst>)>,
    mark: usize,
) {
    while undo_log.len() > mark {
        let (val, prev) = undo_log.pop().expect("mark <= len");
        if let Some(old) = prev {
            edge_consts.insert(val, old);
        } else {
            edge_consts.remove(val);
        }
    }
}

fn rewrite_term_with_edge_consts(
    func: &mut SsaFunction,
    bb: BlockId,
    consts: &ValueMap<ConstInt>,
    edge_consts: &ValueMap<EdgeConst>,
    inserted_any: &mut bool,
) -> bool {
    let target_val = match &func.blocks.get(bb.0).expect("block exists").term {
        Term::CondBr { cond, .. } => Some(*cond),
        Term::Switch { scrutinee, .. } => Some(*scrutinee),
        Term::Ret(Some(v)) => Some(*v),
        _ => None,
    };
    let Some(v) = target_val else {
        return false;
    };
    if consts.get(v).is_some() {
        return false;
    }
    let Some(&ec) = edge_consts.get(v) else {
        return false;
    };
    let replacement_vid = if let Some(dv) = ec.dom_val {
        dv
    } else {
        let vid = ValueId(func.values.alloc(ValueDef {
            ty: ec.ty,
            kind: ValueKind::Inst {
                block: bb,
                index: 0,
            },
        }));
        func.blocks
            .get_mut(bb.0)
            .expect("block exists")
            .insts
            .push(InstNode {
                inst: Inst::ConstInt {
                    ty: ec.ty,
                    value: ec.value,
                },
                result: vid,
                result_ty: ec.ty,
                span: None,
                debug_loc: None,
            });
        *inserted_any = true;
        vid
    };
    let term = &mut func.blocks.get_mut(bb.0).expect("block exists").term;
    match term {
        Term::CondBr { cond, .. } => *cond = replacement_vid,
        Term::Switch { scrutinee, .. } => *scrutinee = replacement_vid,
        Term::Ret(Some(rv)) => *rv = replacement_vid,
        _ => return false,
    }
    true
}

enum DomFrame {
    Enter {
        parent: Option<BlockId>,
        bb: BlockId,
    },
    ExitEdge(usize),
    ExitClear(Vec<(ValueId, EdgeConst)>),
}

fn optimize_function(types: &SsaTypeTable, cfg: &SsaCfg, func: &mut SsaFunction) -> bool {
    let dom_children = compute_dom_tree(cfg, func.blocks.len());
    let mut consts: ValueMap<ConstInt> = ValueMap::with_capacity(func.values.len());
    let mut edge_consts: ValueMap<EdgeConst> = ValueMap::with_capacity(func.values.len());
    let mut undo_log: Vec<(ValueId, Option<EdgeConst>)> = Vec::new();
    let mut replacements: ValueMap<ValueId> = ValueMap::with_capacity(func.values.len());
    let mut changed = false;
    let mut inserted_any = false;

    let mut stack = vec![DomFrame::Enter {
        parent: None,
        bb: cfg.entry,
    }];
    while let Some(frame) = stack.pop() {
        match frame {
            DomFrame::ExitEdge(mark) => pop_edge_facts(&mut edge_consts, &mut undo_log, mark),
            DomFrame::ExitClear(saved) => {
                for (v, ec) in saved {
                    edge_consts.insert(v, ec);
                }
            }
            DomFrame::Enter { parent, bb } => {
                if let Some(p) = parent {
                    if is_sole_pred(cfg, bb, p) {
                        let mark = undo_log.len();
                        let facts = collect_edge_facts(func, types, p, bb, &consts, &edge_consts);
                        for (v, fact) in facts {
                            push_edge_fact(&mut edge_consts, &mut undo_log, v, fact);
                        }
                        if undo_log.len() > mark {
                            stack.push(DomFrame::ExitEdge(mark));
                        }
                    } else if !edge_consts.is_empty() {
                        let mut saved = Vec::new();
                        for (raw_v, opt) in edge_consts.as_slice().iter().enumerate() {
                            if let Some(ec) = *opt {
                                saved.push((ValueId(raw_v as u32), ec));
                            }
                        }
                        for &(v, _) in &saved {
                            edge_consts.remove(v);
                        }
                        stack.push(DomFrame::ExitClear(saved));
                    }
                }

                let inner_mark = undo_log.len();
                let inst_count = func.blocks.get(bb.0).map_or(0, |b| b.insts.len());
                for idx in 0..inst_count {
                    let (inst, result, result_ty) = {
                        let node = &func.blocks.get(bb.0).expect("dom block exists").insts[idx];
                        (node.inst.clone(), node.result, node.result_ty)
                    };
                    let mut folded_const: Option<(TypeId, u128, bool)> = None;
                    let mut replace_with: Option<(ValueId, bool)> = None;

                    match inst {
                        Inst::ConstInt { ty, value } => {
                            let masked = types.int_bits(ty).map_or(value, |b| value & mask_u128(b));
                            consts.insert(result, ConstInt { ty, value: masked });
                        }
                        Inst::BinOp { op, lhs, rhs } => {
                            if let Some(bits) = types.int_bits(result_ty) {
                                if let (Some((lc, le)), Some((rc, re))) = (
                                    lookup_const(lhs, &consts, &edge_consts),
                                    lookup_const(rhs, &consts, &edge_consts),
                                ) {
                                    if let Some(val) = fold_binop(op, bits, lc.value, rc.value) {
                                        folded_const = Some((result_ty, val, le || re));
                                    }
                                } else if let Some((id_fold, used_edge)) = fold_identity_combined(
                                    op,
                                    bits,
                                    lhs,
                                    rhs,
                                    &consts,
                                    &edge_consts,
                                ) {
                                    match id_fold {
                                        IdentityFold::ReplaceWith(v) => {
                                            replace_with = Some((v, used_edge));
                                        }
                                        IdentityFold::ConstZero => {
                                            folded_const = Some((result_ty, 0, used_edge));
                                        }
                                    }
                                }
                            }
                        }
                        Inst::UnaryOp { op, operand } => {
                            if let (Some(bits), Some((oc, oe))) = (
                                types.int_bits(result_ty),
                                lookup_const(operand, &consts, &edge_consts),
                            ) {
                                if let Some(val) = fold_unary(op, bits, oc.value) {
                                    folded_const = Some((result_ty, val, oe));
                                }
                            }
                        }
                        Inst::ICmp { pred, lhs, rhs } => {
                            if let (Some((lc, le)), Some((rc, re))) = (
                                lookup_const(lhs, &consts, &edge_consts),
                                lookup_const(rhs, &consts, &edge_consts),
                            ) {
                                if lc.ty == rc.ty {
                                    if let Some(bits) = types.int_bits(lc.ty) {
                                        let b = fold_icmp(pred, bits, lc.value, rc.value);
                                        folded_const =
                                            Some((SsaTypeTable::I1, u128::from(b), le || re));
                                    }
                                }
                            }
                        }
                        Inst::Trunc { val, to } if to == result_ty => {
                            if let (Some((vc, ve)), Some(dst_bits)) =
                                (lookup_const(val, &consts, &edge_consts), types.int_bits(to))
                            {
                                if types.int_bits(vc.ty).is_some() {
                                    folded_const = Some((to, vc.value & mask_u128(dst_bits), ve));
                                }
                            }
                        }
                        Inst::ZExt { val, to } if to == result_ty => {
                            if let Some((vc, ve)) = lookup_const(val, &consts, &edge_consts) {
                                if let Some(src_bits) = types.int_bits(vc.ty) {
                                    if types.int_bits(to).is_some() {
                                        folded_const =
                                            Some((to, vc.value & mask_u128(src_bits), ve));
                                    }
                                }
                            }
                        }
                        Inst::SExt { val, to } if to == result_ty => {
                            if let (Some((vc, ve)), Some(dst_bits)) =
                                (lookup_const(val, &consts, &edge_consts), types.int_bits(to))
                            {
                                if let Some(src_bits) = types.int_bits(vc.ty) {
                                    let extended = (sext_u128(vc.value, src_bits) as u128)
                                        & mask_u128(dst_bits);
                                    folded_const = Some((to, extended, ve));
                                }
                            }
                        }
                        Inst::Select {
                            cond,
                            then_val,
                            else_val,
                        } => {
                            if let Some((cc, ce)) = lookup_const(cond, &consts, &edge_consts) {
                                let cond_val = types
                                    .int_bits(cc.ty)
                                    .map_or(cc.value, |b| cc.value & mask_u128(b));
                                replace_with =
                                    Some((if cond_val != 0 { then_val } else { else_val }, ce));
                            } else if then_val == else_val {
                                replace_with = Some((then_val, false));
                            }
                        }
                        Inst::Phi { incoming } => {
                            let mut unique: Option<ValueId> = None;
                            let mut ok = !incoming.is_empty();
                            for (_, v) in incoming {
                                if v == result {
                                    continue;
                                }
                                match unique {
                                    None => unique = Some(v),
                                    Some(prev) if prev == v => {}
                                    Some(_) => {
                                        ok = false;
                                        break;
                                    }
                                }
                            }
                            if ok {
                                if let Some(cand) = unique {
                                    if value_dominates_block_start(func, cfg, cand, bb) {
                                        replace_with = Some((cand, false));
                                    }
                                }
                            }
                        }
                        _ => {}
                    }

                    if let Some((ty, value, used_edge)) = folded_const {
                        let node = &mut func.blocks.get_mut(bb.0).expect("block exists").insts[idx];
                        let new_inst = Inst::ConstInt { ty, value };
                        if node.inst != new_inst {
                            node.inst = new_inst;
                            changed = true;
                        }
                        if used_edge {
                            push_edge_fact(
                                &mut edge_consts,
                                &mut undo_log,
                                result,
                                EdgeConst {
                                    ty,
                                    value,
                                    dom_val: Some(result),
                                },
                            );
                        } else {
                            consts.insert(result, ConstInt { ty, value });
                        }
                    } else if let Some((target, used_edge)) = replace_with {
                        if target != result {
                            replacements.insert(result, target);
                            if !used_edge {
                                if let Some(&c) = consts.get(target) {
                                    consts.insert(result, c);
                                } else if let Some(&ec) = edge_consts.get(target) {
                                    push_edge_fact(&mut edge_consts, &mut undo_log, result, ec);
                                }
                            } else if let Some((c, _)) = lookup_const(target, &consts, &edge_consts)
                            {
                                push_edge_fact(
                                    &mut edge_consts,
                                    &mut undo_log,
                                    result,
                                    EdgeConst {
                                        ty: c.ty,
                                        value: c.value,
                                        dom_val: None,
                                    },
                                );
                            }
                        }
                    }
                }

                changed |= rewrite_term_with_edge_consts(
                    func,
                    bb,
                    &consts,
                    &edge_consts,
                    &mut inserted_any,
                );

                if undo_log.len() > inner_mark {
                    stack.push(DomFrame::ExitEdge(inner_mark));
                }
                for &child in dom_children[bb.0 as usize].iter().rev() {
                    stack.push(DomFrame::Enter {
                        parent: Some(bb),
                        bb: child,
                    });
                }
            }
        }
    }

    changed |= rewrite_uses_dense(func, &replacements);
    if inserted_any {
        compact_function(func, None);
    }
    changed
}

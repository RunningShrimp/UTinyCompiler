//! Constant propagation, folding, and safe algebraic identities for SSA IR v3.

use crate::ssa::arena::{BlockId, TypeId, ValueId};
use crate::ssa::inst::{BinOp, ICmpPred, Inst, Term, UnaryOp};
use crate::ssa::module::{SsaFunction, SsaModuleData, ValueKind};
use crate::ssa::passes::{SsaPass, ValueMap, ensure_cfg_cache_len, rewrite_uses_dense};
use crate::ssa::types::SsaTypeTable;
use crate::ssa::verify::SsaCfg;

/// Propagates integer constants, folds pure operations, and simplifies identities.
#[derive(Debug, Clone, Copy, Default)]
pub struct ConstPropPass;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ConstInt {
    ty: TypeId,
    value: u128,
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

fn fold_identity(
    op: BinOp,
    bits: u16,
    lhs: ValueId,
    rhs: ValueId,
    consts: &ValueMap<ConstInt>,
) -> Option<IdentityFold> {
    let all_ones = mask_u128(bits);
    let lc = consts.get(lhs).map(|c| c.value & all_ones);
    let rc = consts.get(rhs).map(|c| c.value & all_ones);
    match op {
        BinOp::Add | BinOp::Or | BinOp::Xor => {
            if rc == Some(0) {
                return Some(IdentityFold::ReplaceWith(lhs));
            }
            if lc == Some(0) {
                return Some(IdentityFold::ReplaceWith(rhs));
            }
            if op == BinOp::Xor && lhs == rhs {
                return Some(IdentityFold::ConstZero);
            }
            None
        }
        BinOp::Sub => {
            if rc == Some(0) {
                Some(IdentityFold::ReplaceWith(lhs))
            } else if lhs == rhs {
                Some(IdentityFold::ConstZero)
            } else {
                None
            }
        }
        BinOp::Mul => {
            if rc == Some(1) {
                Some(IdentityFold::ReplaceWith(lhs))
            } else if lc == Some(1) {
                Some(IdentityFold::ReplaceWith(rhs))
            } else if rc == Some(0) || lc == Some(0) {
                Some(IdentityFold::ConstZero)
            } else {
                None
            }
        }
        BinOp::And => {
            if rc == Some(all_ones) {
                Some(IdentityFold::ReplaceWith(lhs))
            } else if lc == Some(all_ones) {
                Some(IdentityFold::ReplaceWith(rhs))
            } else if rc == Some(0) || lc == Some(0) {
                Some(IdentityFold::ConstZero)
            } else {
                None
            }
        }
        BinOp::Shl | BinOp::LShr | BinOp::AShr => {
            (rc == Some(0)).then_some(IdentityFold::ReplaceWith(lhs))
        }
        _ => None,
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

fn optimize_function(types: &SsaTypeTable, cfg: &SsaCfg, func: &mut SsaFunction) -> bool {
    let mut consts: ValueMap<ConstInt> = ValueMap::with_capacity(func.values.len());
    let mut replacements: ValueMap<ValueId> = ValueMap::with_capacity(func.values.len());
    let mut changed = false;

    for &bb in &cfg.rpo {
        let inst_count = func.blocks.get(bb.0).map_or(0, |b| b.insts.len());
        for idx in 0..inst_count {
            let (inst, result, result_ty) = {
                let node = &func.blocks.get(bb.0).expect("rpo block exists").insts[idx];
                (node.inst.clone(), node.result, node.result_ty)
            };
            let mut folded_const: Option<(TypeId, u128)> = None;
            let mut replace_with: Option<ValueId> = None;

            match inst {
                Inst::ConstInt { ty, value } => {
                    consts.insert(result, ConstInt { ty, value });
                }
                Inst::BinOp { op, lhs, rhs } => {
                    if let Some(bits) = types.int_bits(result_ty) {
                        if let (Some(lc), Some(rc)) = (consts.get(lhs), consts.get(rhs)) {
                            if let Some(val) = fold_binop(op, bits, lc.value, rc.value) {
                                folded_const = Some((result_ty, val));
                            }
                        } else if let Some(id_fold) = fold_identity(op, bits, lhs, rhs, &consts) {
                            match id_fold {
                                IdentityFold::ReplaceWith(v) => replace_with = Some(v),
                                IdentityFold::ConstZero => folded_const = Some((result_ty, 0)),
                            }
                        }
                    }
                }
                Inst::UnaryOp { op, operand } => {
                    if let (Some(bits), Some(oc)) = (types.int_bits(result_ty), consts.get(operand))
                    {
                        if let Some(val) = fold_unary(op, bits, oc.value) {
                            folded_const = Some((result_ty, val));
                        }
                    }
                }
                Inst::ICmp { pred, lhs, rhs } => {
                    if let (Some(lc), Some(rc)) = (consts.get(lhs), consts.get(rhs)) {
                        if lc.ty == rc.ty {
                            if let Some(bits) = types.int_bits(lc.ty) {
                                let b = fold_icmp(pred, bits, lc.value, rc.value);
                                folded_const = Some((SsaTypeTable::I1, u128::from(b)));
                            }
                        }
                    }
                }
                Inst::Trunc { val, to } if to == result_ty => {
                    if let (Some(vc), Some(dst_bits)) = (consts.get(val), types.int_bits(to)) {
                        if types.int_bits(vc.ty).is_some() {
                            folded_const = Some((to, vc.value & mask_u128(dst_bits)));
                        }
                    }
                }
                Inst::ZExt { val, to } if to == result_ty => {
                    if let (Some(vc), Some(src_bits)) = (
                        consts.get(val),
                        consts.get(val).and_then(|c| types.int_bits(c.ty)),
                    ) {
                        if types.int_bits(to).is_some() {
                            folded_const = Some((to, vc.value & mask_u128(src_bits)));
                        }
                    }
                }
                Inst::SExt { val, to } if to == result_ty => {
                    if let (Some(vc), Some(dst_bits)) = (consts.get(val), types.int_bits(to)) {
                        if let Some(src_bits) = types.int_bits(vc.ty) {
                            let extended =
                                (sext_u128(vc.value, src_bits) as u128) & mask_u128(dst_bits);
                            folded_const = Some((to, extended));
                        }
                    }
                }
                Inst::Select {
                    cond,
                    then_val,
                    else_val,
                } => {
                    if let Some(cc) = consts.get(cond) {
                        replace_with = Some(if cc.value != 0 { then_val } else { else_val });
                    } else if then_val == else_val {
                        replace_with = Some(then_val);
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
                                replace_with = Some(cand);
                            }
                        }
                    }
                }
                _ => {}
            }

            if let Some((ty, value)) = folded_const {
                let node = &mut func.blocks.get_mut(bb.0).expect("block exists").insts[idx];
                let new_inst = Inst::ConstInt { ty, value };
                if node.inst != new_inst {
                    node.inst = new_inst;
                    changed = true;
                }
                consts.insert(result, ConstInt { ty, value });
            } else if let Some(target) = replace_with {
                if target != result {
                    replacements.insert(result, target);
                    if let Some(&c) = consts.get(target) {
                        consts.insert(result, c);
                    }
                }
            }
        }
    }

    changed |= rewrite_uses_dense(func, &replacements);
    changed
}

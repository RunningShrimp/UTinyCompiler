//! Dominator-tree scoped common subexpression elimination (CSE) for SSA IR v3.

use std::collections::BTreeMap;

use crate::ssa::arena::{BlockId, SymbolRef, TypeId, ValueId};
use crate::ssa::inst::{BinOp, FCmpPred, FpCastOp, GepIndex, ICmpPred, Inst, UnaryOp};
use crate::ssa::module::{SsaFunction, SsaModuleData, ValueKind};
use crate::ssa::passes::mem2reg::compute_dom_tree;
use crate::ssa::passes::{
    SsaPass, ValueMap, ensure_cfg_cache_len, resolve_replacement_dense, rewrite_uses_dense,
};
use crate::ssa::verify::SsaCfg;

/// Eliminates redundant pure, trap-free, memory-independent expressions dominated by
/// an earlier equivalent computation.
#[derive(Debug, Clone, Copy, Default)]
pub struct CsePass;

impl SsaPass for CsePass {
    fn name(&self) -> &'static str {
        "cse"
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
        let mut scratch = CseScratch::default();
        let mut changed = false;
        for (raw_fid, func) in data.functions.iter_mut() {
            if !func.is_declaration && !func.blocks.is_empty() && func.entry.is_some() {
                let cfg = cfg_cache[raw_fid as usize].get_or_insert_with(|| SsaCfg::build(func));
                changed |= cse_function(cfg, func, &mut scratch);
            }
        }
        changed
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum NormGepIndex {
    Field(u32),
    Elem(ValueId),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum ExprKey {
    ConstInt {
        ty: TypeId,
        value: u128,
    },
    ConstFloat {
        ty: TypeId,
        bits: u128,
    },
    ConstNull {
        ty: TypeId,
    },
    ConstAddr {
        ty: TypeId,
        sym: SymbolRef,
    },
    BinOp {
        op: u8,
        ty: TypeId,
        lhs: ValueId,
        rhs: ValueId,
    },
    UnaryOp {
        op: u8,
        ty: TypeId,
        operand: ValueId,
    },
    ICmp {
        pred: u8,
        op_ty: Option<TypeId>,
        res_ty: TypeId,
        lhs: ValueId,
        rhs: ValueId,
    },
    FCmp {
        pred: u8,
        op_ty: Option<TypeId>,
        res_ty: TypeId,
        lhs: ValueId,
        rhs: ValueId,
    },
    ZExt {
        val: ValueId,
        to: TypeId,
    },
    SExt {
        val: ValueId,
        to: TypeId,
    },
    Trunc {
        val: ValueId,
        to: TypeId,
    },
    FpCast {
        op: u8,
        val: ValueId,
        to: TypeId,
    },
    BitCast {
        val: ValueId,
        to: TypeId,
    },
    PtrToInt {
        val: ValueId,
        to: TypeId,
    },
    IntToPtr {
        val: ValueId,
        to: TypeId,
    },
    Select {
        ty: TypeId,
        cond: ValueId,
        then_val: ValueId,
        else_val: ValueId,
    },
    Gep {
        res_ty: TypeId,
        base: ValueId,
        base_ty: TypeId,
        indices: Vec<NormGepIndex>,
    },
    ExtractValue {
        res_ty: TypeId,
        agg: ValueId,
        agg_ty: TypeId,
        indices: Vec<u32>,
    },
    InsertValue {
        res_ty: TypeId,
        agg: ValueId,
        agg_ty: TypeId,
        val: ValueId,
        indices: Vec<u32>,
    },
    Phi {
        bb: BlockId,
        ty: TypeId,
        incoming: Vec<(BlockId, ValueId)>,
    },
}

fn binop_key(op: BinOp) -> Option<(u8, bool)> {
    match op {
        BinOp::Add => Some((0, true)),
        BinOp::Sub => Some((1, false)),
        BinOp::Mul => Some((2, true)),
        BinOp::And => Some((3, true)),
        BinOp::Or => Some((4, true)),
        BinOp::Xor => Some((5, true)),
        BinOp::Shl => Some((6, false)),
        BinOp::LShr => Some((7, false)),
        BinOp::AShr => Some((8, false)),
        // Preserve IEEE-754 operand order for floating-point ops (signed zeros / NaN payloads).
        BinOp::FAdd => Some((9, false)),
        BinOp::FSub => Some((10, false)),
        BinOp::FMul => Some((11, false)),
        BinOp::FDiv => Some((12, false)),
        BinOp::FRem => Some((13, false)),
        // Exclude potentially trapping integer division and remainder.
        BinOp::SDiv | BinOp::UDiv | BinOp::SRem | BinOp::URem => None,
    }
}

fn unary_tag(op: UnaryOp) -> u8 {
    match op {
        UnaryOp::FNeg => 0,
        UnaryOp::BitNot => 1,
    }
}

fn icmp_key(pred: ICmpPred) -> (u8, bool, bool) {
    match pred {
        ICmpPred::Eq => (0, true, false),
        ICmpPred::Ne => (1, true, false),
        ICmpPred::Slt => (2, false, false),
        ICmpPred::Sgt => (2, false, true),
        ICmpPred::Sle => (3, false, false),
        ICmpPred::Sge => (3, false, true),
        ICmpPred::Ult => (4, false, false),
        ICmpPred::Ugt => (4, false, true),
        ICmpPred::Ule => (5, false, false),
        ICmpPred::Uge => (5, false, true),
    }
}

fn fcmp_tag(pred: FCmpPred) -> u8 {
    match pred {
        FCmpPred::Oeq => 0,
        FCmpPred::One => 1,
        FCmpPred::Olt => 2,
        FCmpPred::Ole => 3,
        FCmpPred::Ogt => 4,
        FCmpPred::Oge => 5,
        FCmpPred::Une => 6,
        FCmpPred::Ord => 7,
        FCmpPred::Uno => 8,
    }
}

fn fpcast_tag(op: FpCastOp) -> Option<u8> {
    match op {
        FpCastOp::FpTrunc => Some(0),
        FpCastOp::FpExt => Some(1),
        FpCastOp::SIToFp => Some(2),
        FpCastOp::UIToFp => Some(3),
        // Exclude potentially UB/trapping float-to-int conversions.
        FpCastOp::FpToSI | FpCastOp::FpToUI => None,
    }
}

fn val_ty(func: &SsaFunction, val: ValueId) -> Option<TypeId> {
    func.values.get(val.0).map(|d| d.ty)
}

fn val_dominates_block(
    cfg: &SsaCfg,
    func: &SsaFunction,
    val: ValueId,
    bb: BlockId,
    use_idx: u32,
) -> bool {
    let Some(def) = func.values.get(val.0) else {
        return false;
    };
    match def.kind {
        ValueKind::Param { .. } => true,
        ValueKind::Inst {
            block: def_bb,
            index,
        } => (def_bb == bb && index < use_idx) || cfg.strictly_dominates(def_bb, bb),
        // CallBrResult is only valid on the unique normal edge; skip conservatively.
        ValueKind::CallBrResult { .. } => false,
    }
}

fn expr_key(
    func: &SsaFunction,
    inst: &Inst,
    result_ty: TypeId,
    replacements: &ValueMap<ValueId>,
) -> Option<ExprKey> {
    let r = |v: ValueId| resolve_replacement_dense(v, replacements.as_slice());
    match inst {
        Inst::ConstInt { ty, value } => (*ty == result_ty).then_some(ExprKey::ConstInt {
            ty: *ty,
            value: *value,
        }),
        Inst::ConstFloat { ty, bits } => (*ty == result_ty).then_some(ExprKey::ConstFloat {
            ty: *ty,
            bits: *bits,
        }),
        Inst::ConstNull => Some(ExprKey::ConstNull { ty: result_ty }),
        Inst::ConstAddr { sym } => Some(ExprKey::ConstAddr {
            ty: result_ty,
            sym: *sym,
        }),
        Inst::BinOp { op, lhs, rhs } => {
            let (tag, comm) = binop_key(*op)?;
            let l = r(*lhs);
            let rv = r(*rhs);
            let (lhs, rhs) = if comm && rv < l { (rv, l) } else { (l, rv) };
            Some(ExprKey::BinOp {
                op: tag,
                ty: result_ty,
                lhs,
                rhs,
            })
        }
        Inst::UnaryOp { op, operand } => Some(ExprKey::UnaryOp {
            op: unary_tag(*op),
            ty: result_ty,
            operand: r(*operand),
        }),
        Inst::ICmp { pred, lhs, rhs } => {
            let (tag, comm, swap) = icmp_key(*pred);
            let l = r(*lhs);
            let rv = r(*rhs);
            let op_ty = val_ty(func, l);
            let (lhs, rhs) = if swap || (comm && rv < l) {
                (rv, l)
            } else {
                (l, rv)
            };
            Some(ExprKey::ICmp {
                pred: tag,
                op_ty,
                res_ty: result_ty,
                lhs,
                rhs,
            })
        }
        Inst::FCmp { pred, lhs, rhs } => {
            let l = r(*lhs);
            let rv = r(*rhs);
            Some(ExprKey::FCmp {
                pred: fcmp_tag(*pred),
                op_ty: val_ty(func, l),
                res_ty: result_ty,
                lhs: l,
                rhs: rv,
            })
        }
        Inst::ZExt { val, to } => (*to == result_ty).then(|| ExprKey::ZExt {
            val: r(*val),
            to: *to,
        }),
        Inst::SExt { val, to } => (*to == result_ty).then(|| ExprKey::SExt {
            val: r(*val),
            to: *to,
        }),
        Inst::Trunc { val, to } => (*to == result_ty).then(|| ExprKey::Trunc {
            val: r(*val),
            to: *to,
        }),
        Inst::FpCast { op, val, to } => {
            if *to != result_ty {
                return None;
            }
            Some(ExprKey::FpCast {
                op: fpcast_tag(*op)?,
                val: r(*val),
                to: *to,
            })
        }
        Inst::BitCast { val, to } => (*to == result_ty).then(|| ExprKey::BitCast {
            val: r(*val),
            to: *to,
        }),
        Inst::PtrToInt { val, to } => (*to == result_ty).then(|| ExprKey::PtrToInt {
            val: r(*val),
            to: *to,
        }),
        Inst::IntToPtr { val, to } => (*to == result_ty).then(|| ExprKey::IntToPtr {
            val: r(*val),
            to: *to,
        }),
        Inst::Select {
            cond,
            then_val,
            else_val,
        } => Some(ExprKey::Select {
            ty: result_ty,
            cond: r(*cond),
            then_val: r(*then_val),
            else_val: r(*else_val),
        }),
        Inst::Gep {
            base,
            base_ty,
            indices,
        } => {
            let norm_indices = indices
                .iter()
                .map(|gi| match *gi {
                    GepIndex::Field(f) => NormGepIndex::Field(f),
                    GepIndex::Elem(v) => NormGepIndex::Elem(r(v)),
                })
                .collect();
            Some(ExprKey::Gep {
                res_ty: result_ty,
                base: r(*base),
                base_ty: *base_ty,
                indices: norm_indices,
            })
        }
        Inst::ExtractValue {
            agg,
            agg_ty,
            indices,
        } => Some(ExprKey::ExtractValue {
            res_ty: result_ty,
            agg: r(*agg),
            agg_ty: *agg_ty,
            indices: indices.clone(),
        }),
        Inst::InsertValue {
            agg,
            agg_ty,
            val,
            indices,
        } => Some(ExprKey::InsertValue {
            res_ty: result_ty,
            agg: r(*agg),
            agg_ty: *agg_ty,
            val: r(*val),
            indices: indices.clone(),
        }),
        Inst::Alloca { .. }
        | Inst::Load { .. }
        | Inst::Store { .. }
        | Inst::AtomicRmw { .. }
        | Inst::CmpXchg { .. }
        | Inst::Fence { .. }
        | Inst::Memcpy { .. }
        | Inst::Memset { .. }
        | Inst::Call { .. }
        | Inst::CallIndirect { .. }
        | Inst::Phi { .. }
        | Inst::VaCtl { .. }
        | Inst::VaArg { .. }
        | Inst::InlineAsm(_) => None,
    }
}

#[derive(Default)]
struct CseScratch {
    table: BTreeMap<ExprKey, ValueId>,
    undo_stack: Vec<Vec<ExprKey>>,
    replacements: ValueMap<ValueId>,
    dfs_stack: Vec<(BlockId, bool)>,
}

fn cse_function(cfg: &SsaCfg, func: &mut SsaFunction, scratch: &mut CseScratch) -> bool {
    let dom_children = compute_dom_tree(cfg, func.blocks.len());
    let table = &mut scratch.table;
    let undo_stack = &mut scratch.undo_stack;
    let replacements = &mut scratch.replacements;
    let dfs_stack = &mut scratch.dfs_stack;
    table.clear();
    undo_stack.clear();
    replacements.clear();
    dfs_stack.clear();
    dfs_stack.push((cfg.entry, false));

    while let Some((bb, exiting)) = dfs_stack.pop() {
        if exiting {
            let keys = undo_stack.pop().expect("balanced CSE DFS undo stack");
            for key in keys {
                table.remove(&key);
            }
            continue;
        }
        let mut frame_keys = Vec::new();
        if let Some(block) = func.blocks.get(bb.0) {
            for (inst_idx, node) in block.insts.iter().enumerate() {
                if let Inst::Select {
                    then_val, else_val, ..
                } = &node.inst
                {
                    let tv = resolve_replacement_dense(*then_val, replacements.as_slice());
                    let ev = resolve_replacement_dense(*else_val, replacements.as_slice());
                    if tv == ev && tv != node.result && val_ty(func, tv) == Some(node.result_ty) {
                        replacements.insert(node.result, tv);
                        continue;
                    }
                }
                if let Inst::Phi { incoming } = &node.inst {
                    let mut unique: Option<ValueId> = None;
                    let mut is_trivial = true;
                    let mut norm_incoming = Vec::with_capacity(incoming.len());
                    for &(pred, val) in incoming {
                        let rv = resolve_replacement_dense(val, replacements.as_slice());
                        norm_incoming.push((pred, rv));
                        if rv == node.result {
                            continue;
                        }
                        match unique {
                            None => unique = Some(rv),
                            Some(prev) if prev == rv => {}
                            Some(_) => is_trivial = false,
                        }
                    }
                    if is_trivial {
                        if let Some(val) = unique {
                            if val != node.result
                                && val_ty(func, val) == Some(node.result_ty)
                                && val_dominates_block(cfg, func, val, bb, inst_idx as u32)
                            {
                                replacements.insert(node.result, val);
                                continue;
                            }
                        }
                    }
                    norm_incoming.sort();
                    let key = ExprKey::Phi {
                        bb,
                        ty: node.result_ty,
                        incoming: norm_incoming,
                    };
                    if let Some(&existing) = table.get(&key) {
                        if existing != node.result {
                            replacements.insert(node.result, existing);
                        }
                    } else {
                        table.insert(key.clone(), node.result);
                        frame_keys.push(key);
                    }
                    continue;
                }
                if let Some(key) = expr_key(func, &node.inst, node.result_ty, replacements) {
                    if let Some(&existing) = table.get(&key) {
                        if existing != node.result {
                            replacements.insert(node.result, existing);
                        }
                    } else {
                        table.insert(key.clone(), node.result);
                        frame_keys.push(key);
                    }
                }
            }
        }
        undo_stack.push(frame_keys);
        dfs_stack.push((bb, true));
        for &child in dom_children[bb.0 as usize].iter().rev() {
            dfs_stack.push((child, false));
        }
    }

    rewrite_uses_dense(func, replacements)
}

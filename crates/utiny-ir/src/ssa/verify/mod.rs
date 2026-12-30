//! SSA IR v3 CFG construction, Cooper-Harvey-Kennedy dominators, and full verifier.

mod cfg;
mod inst_checks;
mod module_checks;
#[cfg(test)]
mod tests;

pub use cfg::SsaCfg;

use std::collections::BTreeSet;

use utiny_abi::TargetSpec;
use utiny_base::diagnostic::Diagnostic;
use utiny_base::diagnostic_bag::DiagnosticBag;

use crate::ssa::arena::{BlockId, TypeId, ValueId};
use crate::ssa::inst::{Inst, Linkage, Term};
use crate::ssa::module::{
    SsaFunction, SsaModule, SsaModuleData, Unverified, ValueDef, ValueKind, Verified,
};
use crate::ssa::types::{SsaType, SsaTypeTable};
use crate::ssa::visitor::{IrVisitor, walk_inst, walk_term};

use cfg::BlockRefCollector;
use inst_checks::{verify_inst_types, verify_term_types};
use module_checks::{
    verify_abi_layouts, verify_aliases, verify_globals, verify_symbol_visibilities,
    verify_used_symbols,
};

struct DomCheckVisitor<'a> {
    func: &'a SsaFunction,
    cfg: &'a SsaCfg,
    use_bb: BlockId,
    use_idx: u32,
    bag: &'a mut DiagnosticBag,
}

impl IrVisitor for DomCheckVisitor<'_> {
    fn visit_value(&mut self, val: ValueId) {
        check_dom_inst(
            self.func,
            self.cfg,
            val,
            self.use_bb,
            self.use_idx,
            self.bag,
        );
    }
}

fn err(bag: &mut DiagnosticBag, code: &str, msg: impl Into<String>, help: &str) {
    bag.push_boxed(Diagnostic::ir_invalid(code, "ir_verify", msg, help));
}

fn val_ty(func: &SsaFunction, val: ValueId) -> Option<TypeId> {
    func.values.get(val.0).map(|d| d.ty)
}

fn int_fits(bits: u16, value: u128) -> bool {
    bits == 128 || value < (1_u128 << bits)
}

fn valid_align(align: u32) -> bool {
    align == 0 || align.is_power_of_two()
}

/// Verifies every type, global, CFG, Phi, atomic, inline-asm, and SSA dominance invariant.
///
/// This is the sole constructor for `SsaModule<Verified>`.
pub fn verify_ssa(module: SsaModule<Unverified>) -> Result<SsaModule<Verified>, DiagnosticBag> {
    let data = module.into_data();
    let mut bag = DiagnosticBag::default();
    if let Err(diag) = data.types.validate() {
        bag.push_boxed(diag);
        return Err(bag);
    }
    let Some(target) = TargetSpec::from_triple(&data.target_triple) else {
        err(
            &mut bag,
            "E-SSA-TARGET",
            format!("unsupported target triple: {}", data.target_triple),
            "use a supported TargetSpec triple",
        );
        return Err(bag);
    };
    verify_globals(&data, &mut bag);
    let mut fn_names = BTreeSet::new();
    for (raw_fid, func) in data.functions.iter() {
        if !fn_names.insert(func.name.as_str()) {
            err(
                &mut bag,
                "E-SSA-FUNC",
                format!("duplicate function symbol in module: {}", func.name),
                "give every function in a module a unique name",
            );
        }
        verify_function(&data, &target, raw_fid, func, &mut bag);
    }
    verify_aliases(&data, &mut bag);
    verify_used_symbols(&data, &mut bag);
    verify_symbol_visibilities(&data, &mut bag);
    verify_abi_layouts(&data, &target, &mut bag);
    if bag.has_errors() {
        Err(bag)
    } else {
        Ok(SsaModule::from_verified_data(data))
    }
}

fn verify_function(
    data: &SsaModuleData,
    target: &TargetSpec,
    raw_fid: u32,
    func: &SsaFunction,
    bag: &mut DiagnosticBag,
) {
    let tt = &data.types;
    if tt.get(func.ret_ty).is_none() || matches!(tt.get(func.ret_ty), Some(SsaType::Func { .. })) {
        err(
            bag,
            "E-SSA-FUNC",
            format!("func f{raw_fid} ({}): invalid return type", func.name),
            "return Void or a sized type",
        );
    }
    let is_extern_link = matches!(func.linkage, Linkage::ExternDecl | Linkage::ExternWeak);
    if func.is_declaration != is_extern_link {
        err(
            bag,
            "E-SSA-FUNC",
            format!(
                "func `{}`: is_declaration disagrees with linkage {:?}",
                func.name, func.linkage
            ),
            "pair is_declaration=true exclusively with Linkage::ExternDecl/ExternWeak",
        );
    }
    let mut seen_defs = SeenDefs::new(func.values.len());
    for (idx, p) in func.params.iter().enumerate() {
        if !tt.is_sized(p.ty) {
            err(
                bag,
                "E-SSA-FUNC",
                format!("func `{}`: param {idx} has unsized/invalid type", func.name),
                "use a sized parameter type",
            );
        }
        check_value_def(
            func,
            p.value,
            p.ty,
            ValueKind::Param { index: idx as u32 },
            &mut seen_defs,
            bag,
        );
    }
    if func.is_declaration {
        if !func.blocks.is_empty() || func.entry.is_some() {
            err(
                bag,
                "E-SSA-FUNC",
                format!("declaration `{}` cannot contain blocks or entry", func.name),
                "remove blocks from ExternDecl",
            );
        }
        check_no_orphan_defs(func, &seen_defs, bag);
        return;
    }
    let Some(entry) = func.entry else {
        err(
            bag,
            "E-SSA-FUNC",
            format!("func `{}` missing entry block", func.name),
            "set entry to a valid BlockId",
        );
        return;
    };
    if (entry.0 as usize) >= func.blocks.len() {
        err(
            bag,
            "E-SSA-BLOCK-OOB",
            format!(
                "func `{}` entry block b{} out of bounds",
                func.name, entry.0
            ),
            "set entry to an existing block",
        );
        return;
    }
    let mut bb_refs = BlockRefCollector(Vec::new());
    for (raw_bb, block) in func.blocks.iter() {
        let bb = BlockId(raw_bb);
        bb_refs.0.clear();
        for (idx, node) in block.insts.iter().enumerate() {
            if tt.get(node.result_ty).is_none()
                || matches!(tt.get(node.result_ty), Some(SsaType::Func { .. }))
            {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!(
                        "func `{}` b{raw_bb} inst {idx}: invalid result_ty",
                        func.name
                    ),
                    "use Void or a sized type",
                );
            }
            check_value_def(
                func,
                node.result,
                node.result_ty,
                ValueKind::Inst {
                    block: bb,
                    index: idx as u32,
                },
                &mut seen_defs,
                bag,
            );
            walk_inst(&mut bb_refs, &node.inst);
        }
        walk_term(&mut bb_refs, &block.term);
        for &t in &bb_refs.0 {
            if (t.0 as usize) >= func.blocks.len() {
                err(
                    bag,
                    "E-SSA-BLOCK-OOB",
                    format!(
                        "func `{}` b{raw_bb}: block b{} out of bounds",
                        func.name, t.0
                    ),
                    "reference a valid BlockId",
                );
            }
        }
        if let Term::CallBr { ret_ty, result, .. } = &block.term {
            if tt.get(*ret_ty).is_none() || matches!(tt.get(*ret_ty), Some(SsaType::Func { .. })) {
                err(
                    bag,
                    "E-SSA-ASM-TYPE",
                    format!("func `{}` b{raw_bb}: CallBr ret_ty invalid", func.name),
                    "use Void or a sized type",
                );
            }
            check_value_def(
                func,
                *result,
                *ret_ty,
                ValueKind::CallBrResult { block: bb },
                &mut seen_defs,
                bag,
            );
        }
    }
    check_no_orphan_defs(func, &seen_defs, bag);

    let cfg = SsaCfg::build(func);
    if !cfg.predecessors[entry.0 as usize].is_empty() {
        let entry_preds: BTreeSet<BlockId> =
            cfg.predecessors[entry.0 as usize].iter().copied().collect();
        for pred in entry_preds {
            err(
                bag,
                "E-SSA-ENTRY-PRED",
                format!(
                    "func `{}`: entry block b{} has incoming predecessor b{}",
                    func.name, entry.0, pred.0
                ),
                "do not branch to the entry block; insert a separate header block",
            );
        }
    }
    for (raw_bb, block) in func.blocks.iter() {
        let bb = BlockId(raw_bb);
        let mut reach_preds: Option<BTreeSet<BlockId>> = None;
        let mut saw_non_phi = false;
        for (idx, node) in block.insts.iter().enumerate() {
            if let Inst::Phi { incoming } = &node.inst {
                if saw_non_phi {
                    err(
                        bag,
                        "E-SSA-PHI-PLACEMENT",
                        format!(
                            "func `{}` b{raw_bb}: Phi at {idx} follows non-Phi",
                            func.name
                        ),
                        "group Phis at top of block",
                    );
                }
                let preds = reach_preds.get_or_insert_with(|| {
                    cfg.predecessors[raw_bb as usize]
                        .iter()
                        .copied()
                        .filter(|p| cfg.reachable[p.0 as usize])
                        .collect()
                });
                verify_phi(tt, func, &cfg, bb, preds, node.result_ty, incoming, bag);
            } else {
                saw_non_phi = true;
                let mut dom_chk = DomCheckVisitor {
                    func,
                    cfg: &cfg,
                    use_bb: bb,
                    use_idx: idx as u32,
                    bag,
                };
                walk_inst(&mut dom_chk, &node.inst);
                verify_inst_types(data, target, func, node, bag);
            }
        }
        let mut dom_chk = DomCheckVisitor {
            func,
            cfg: &cfg,
            use_bb: bb,
            use_idx: block.insts.len() as u32,
            bag,
        };
        walk_term(&mut dom_chk, &block.term);
        verify_term_types(data, func, bb, &block.term, bag);
    }
}

struct SeenDefs {
    dense: Vec<bool>,
    extra: BTreeSet<ValueId>,
}

impl SeenDefs {
    fn new(len: usize) -> Self {
        Self {
            dense: vec![false; len],
            extra: BTreeSet::new(),
        }
    }
    fn mark(&mut self, val: ValueId) -> bool {
        if let Some(slot) = self.dense.get_mut(val.0 as usize) {
            let dup = *slot;
            *slot = true;
            dup
        } else {
            !self.extra.insert(val)
        }
    }
    fn has(&self, raw: u32) -> bool {
        self.dense.get(raw as usize).copied().unwrap_or(false)
    }
}

fn check_value_def(
    func: &SsaFunction,
    val: ValueId,
    ty: TypeId,
    expected: ValueKind,
    seen: &mut SeenDefs,
    bag: &mut DiagnosticBag,
) {
    if seen.mark(val) {
        err(
            bag,
            "E-SSA-FUNC",
            format!("func `{}`: duplicate ValueId v{}", func.name, val.0),
            "define each ValueId exactly once",
        );
    }
    match func.values.get(val.0) {
        Some(v) if v.ty == ty && v.kind == expected => {}
        Some(_) => err(
            bag,
            "E-SSA-FUNC",
            format!("func `{}`: ValueDef mismatch for v{}", func.name, val.0),
            "synchronize func.values with defining sites",
        ),
        None => err(
            bag,
            "E-SSA-UNDEF-VALUE",
            format!(
                "func `{}`: ValueId v{} missing from func.values",
                func.name, val.0
            ),
            "allocate every ValueId in func.values",
        ),
    }
}

fn check_no_orphan_defs(func: &SsaFunction, seen: &SeenDefs, bag: &mut DiagnosticBag) {
    for (raw, _) in func.values.iter() {
        if !seen.has(raw) {
            err(
                bag,
                "E-SSA-FUNC",
                format!(
                    "func `{}`: orphan ValueDef v{raw} has no defining site",
                    func.name
                ),
                "remove unemitted ValueDef entries from func.values",
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn verify_phi(
    tt: &SsaTypeTable,
    func: &SsaFunction,
    cfg: &SsaCfg,
    bb: BlockId,
    reach_preds: &BTreeSet<BlockId>,
    res_ty: TypeId,
    incoming: &[(BlockId, ValueId)],
    bag: &mut DiagnosticBag,
) {
    if !tt.is_sized(res_ty) {
        err(
            bag,
            "E-SSA-TYPE",
            format!("func `{}` b{}: Phi requires sized type", func.name, bb.0),
            "use a sized non-void type for Phi",
        );
    }
    if incoming.is_empty() {
        err(
            bag,
            "E-SSA-PHI-EMPTY",
            format!(
                "func `{}` b{}: Phi has no incoming operands",
                func.name, bb.0
            ),
            "provide at least one incoming (predecessor, value) pair for Phi",
        );
    }
    let mut seen_preds = BTreeSet::new();
    for &(pred, val) in incoming {
        if !seen_preds.insert(pred) {
            err(
                bag,
                "E-SSA-PHI-DUP-PRED",
                format!(
                    "func `{}` b{}: duplicate Phi pred b{}",
                    func.name, bb.0, pred.0
                ),
                "list each predecessor once",
            );
        }
        if !reach_preds.contains(&pred) {
            err(
                bag,
                "E-SSA-PHI-PRED",
                format!(
                    "func `{}` b{}: Phi pred b{} not reachable predecessor",
                    func.name, bb.0, pred.0
                ),
                "match Phi preds to reachable CFG predecessors",
            );
            continue;
        }
        if let Some(vdef) = value_def_or_err(func, val, bag) {
            if vdef.ty != res_ty {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!(
                        "func `{}` b{}: Phi operand v{} type mismatch",
                        func.name, bb.0, val.0
                    ),
                    "match Phi operand types to result",
                );
            }
            check_dom_phi_edge(func, cfg, val, bb, pred, bag);
        }
    }
    for &pred in reach_preds {
        if !seen_preds.contains(&pred) {
            err(
                bag,
                "E-SSA-PHI-MISSING-PRED",
                format!(
                    "func `{}` b{}: Phi missing pred b{}",
                    func.name, bb.0, pred.0
                ),
                "include every reachable predecessor",
            );
        }
    }
}

fn value_def_or_err<'a>(
    func: &'a SsaFunction,
    val: ValueId,
    bag: &mut DiagnosticBag,
) -> Option<&'a ValueDef> {
    let def = func.values.get(val.0);
    if def.is_none() {
        err(
            bag,
            "E-SSA-UNDEF-VALUE",
            format!("func `{}` references undefined v{}", func.name, val.0),
            "reference a ValueId in func.values",
        );
    }
    def
}

fn callbr_normal_ok(func: &SsaFunction, cfg: &SsaCfg, def_bb: BlockId) -> Option<BlockId> {
    if !cfg
        .reachable
        .get(def_bb.0 as usize)
        .copied()
        .unwrap_or(false)
    {
        return None;
    }
    let Some(Term::CallBr {
        normal, indirect, ..
    }) = func.blocks.get(def_bb.0).map(|b| &b.term)
    else {
        return None;
    };
    if indirect.contains(normal) {
        return None;
    }
    Some(*normal)
}

fn normal_sole_pred(cfg: &SsaCfg, normal: BlockId, block: BlockId) -> bool {
    cfg.strictly_dominates(block, normal)
        && cfg
            .predecessors
            .get(normal.0 as usize)
            .is_some_and(|preds| {
                preds
                    .iter()
                    .filter(|p| cfg.reachable.get(p.0 as usize).copied().unwrap_or(false))
                    .all(|&p| p == block)
            })
}

fn check_dom_inst(
    func: &SsaFunction,
    cfg: &SsaCfg,
    val: ValueId,
    use_bb: BlockId,
    use_idx: u32,
    bag: &mut DiagnosticBag,
) {
    let Some(def) = value_def_or_err(func, val, bag) else {
        return;
    };
    if !cfg.reachable[use_bb.0 as usize] {
        return;
    }
    let ok = match def.kind {
        ValueKind::Param { .. } => true,
        ValueKind::Inst { block, index } => {
            if block == use_bb {
                index < use_idx
            } else {
                cfg.strictly_dominates(block, use_bb)
            }
        }
        ValueKind::CallBrResult { block } => {
            callbr_normal_ok(func, cfg, block).is_some_and(|normal| {
                block != use_bb
                    && normal_sole_pred(cfg, normal, block)
                    && cfg.dominates(normal, use_bb)
            })
        }
    };
    if !ok {
        err(
            bag,
            "E-SSA-DOMINANCE",
            format!(
                "func `{}`: v{} does not dominate use in b{} ({use_idx})",
                func.name, val.0, use_bb.0
            ),
            "ensure definitions strictly dominate all uses",
        );
    }
}

fn check_dom_phi_edge(
    func: &SsaFunction,
    cfg: &SsaCfg,
    val: ValueId,
    phi_bb: BlockId,
    pred: BlockId,
    bag: &mut DiagnosticBag,
) {
    let Some(def) = func.values.get(val.0) else {
        return;
    };
    let ok = match def.kind {
        ValueKind::Param { .. } => true,
        ValueKind::Inst { block, .. } => cfg.dominates(block, pred),
        ValueKind::CallBrResult { block } => {
            callbr_normal_ok(func, cfg, block).is_some_and(|normal| {
                if pred == block {
                    phi_bb == normal
                } else {
                    normal_sole_pred(cfg, normal, block) && cfg.dominates(normal, pred)
                }
            })
        }
    };
    if !ok {
        err(
            bag,
            "E-SSA-DOMINANCE",
            format!(
                "func `{}`: Phi value v{} does not dominate edge b{} -> b{}",
                func.name, val.0, pred.0, phi_bb.0
            ),
            "ensure Phi incoming values dominate predecessor exit",
        );
    }
}

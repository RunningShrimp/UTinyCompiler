//! Typestate-enforced SSA middle-end optimization pass framework.

pub mod const_prop;
pub mod cse;
pub mod dce;
pub mod inline;
pub mod inst_combine;
pub mod licm;
pub mod mem2reg;
pub mod mem_opt;
pub mod simplify_cfg;
pub mod sroa;

use std::collections::{BTreeMap, BTreeSet};

use utiny_base::diagnostic_bag::DiagnosticBag;

use crate::ssa::arena::{Arena, BlockId, ValueId};
use crate::ssa::inst::Term;
use crate::ssa::module::{
    SsaBlock, SsaFunction, SsaModule, SsaModuleData, ValueDef, ValueKind, Verified,
};
use crate::ssa::verify::verify_ssa;
use crate::ssa::visitor::{
    IrRewriter, rewrite_block, rewrite_inline_asm, rewrite_inst, rewrite_term,
};

pub use const_prop::ConstPropPass;
pub use cse::CsePass;
pub use dce::DcePass;
pub use inline::InlinePass;
pub use inst_combine::InstCombinePass;
pub use licm::LicmPass;
pub use mem_opt::MemOptPass;
pub use mem2reg::Mem2RegPass;
pub use simplify_cfg::SimplifyCfgPass;
pub use sroa::SroaPass;

/// Single module-level transformation over mutable `SsaModuleData`.
pub trait SsaPass: Send + Sync {
    fn name(&self) -> &'static str;
    fn reset_state(&self) {}
    fn run_on_module(&self, data: &mut SsaModuleData) -> bool;
}

/// Summary metrics produced by a [`PassManager::run`] execution.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PassStats {
    pub rounds: usize,
    pub changed_passes: usize,
    pub total_runs: usize,
}

/// Fixed-point SSA pass manager gated by `SsaModule<Verified>` input and output.
pub struct PassManager {
    passes: Vec<Box<dyn SsaPass>>,
    post_inline_cleanup: Vec<Box<dyn SsaPass>>,
    max_rounds: usize,
}

impl Default for PassManager {
    fn default() -> Self {
        Self::new()
    }
}

impl PassManager {
    pub fn new() -> Self {
        Self {
            passes: Vec::new(),
            post_inline_cleanup: Vec::new(),
            max_rounds: 4,
        }
    }

    pub fn with_max_rounds(mut self, n: usize) -> Self {
        self.max_rounds = n;
        self
    }

    pub fn add_pass(&mut self, pass: impl SsaPass + 'static) {
        self.passes.push(Box::new(pass));
    }

    pub fn for_opt_level(opt_level: u8) -> Self {
        let mut pm = Self::new();
        if opt_level >= 1 {
            pm.add_pass(SimplifyCfgPass);
            pm.add_pass(SroaPass);
            pm.add_pass(Mem2RegPass);
            pm.add_pass(MemOptPass);
            pm.add_pass(InstCombinePass);
            pm.add_pass(ConstPropPass);
            pm.add_pass(CsePass);
            pm.add_pass(LicmPass);
            pm.add_pass(DcePass);
            if opt_level == 1 {
                pm.max_rounds = 2;
            } else {
                pm.max_rounds = 4;
                pm.add_pass(InlinePass::default());
                pm.post_inline_cleanup = vec![
                    Box::new(SimplifyCfgPass),
                    Box::new(SroaPass),
                    Box::new(Mem2RegPass),
                    Box::new(MemOptPass),
                    Box::new(DcePass),
                ];
            }
        }
        pm
    }

    pub fn run(
        &self,
        module: SsaModule<Verified>,
    ) -> Result<(SsaModule<Verified>, PassStats), DiagnosticBag> {
        if self.passes.is_empty() || self.max_rounds == 0 {
            return Ok((module, PassStats::default()));
        }
        for pass in &self.passes {
            pass.reset_state();
        }
        for pass in &self.post_inline_cleanup {
            pass.reset_state();
        }
        let mut data = module.into_unverified().into_data();
        let mut stats = PassStats::default();
        let mut last_round_inlined = false;
        while stats.rounds < self.max_rounds {
            stats.rounds += 1;
            let mut round_changed = false;
            let mut round_inlined = false;
            for pass in &self.passes {
                stats.total_runs += 1;
                if pass.run_on_module(&mut data) {
                    stats.changed_passes += 1;
                    round_changed = true;
                    if pass.name() == "inline" {
                        round_inlined = true;
                    }
                }
            }
            last_round_inlined = round_inlined;
            if !round_changed {
                break;
            }
        }
        if last_round_inlined && !self.post_inline_cleanup.is_empty() {
            for pass in &self.post_inline_cleanup {
                stats.total_runs += 1;
                if pass.run_on_module(&mut data) {
                    stats.changed_passes += 1;
                }
            }
        }
        let verified = verify_ssa(SsaModule::from_data(data))?;
        Ok((verified, stats))
    }
}

/// Runs the default SSA middle-end pipeline for `opt_level` and re-verifies the output.
pub fn optimize_ssa(
    module: SsaModule<Verified>,
    opt_level: u8,
) -> Result<SsaModule<Verified>, DiagnosticBag> {
    PassManager::for_opt_level(opt_level)
        .run(module)
        .map(|(m, _)| m)
}

fn resolve_replacement(val: ValueId, replacements: &BTreeMap<ValueId, ValueId>) -> ValueId {
    let mut cur = val;
    let mut visited = BTreeSet::new();
    let max_steps = replacements.len();
    for _ in 0..max_steps {
        let Some(&next) = replacements.get(&cur) else {
            return cur;
        };
        if next == cur {
            return cur;
        }
        if visited.contains(&next) {
            return val;
        }
        visited.insert(cur);
        cur = next;
    }
    if replacements.contains_key(&cur) {
        val
    } else {
        cur
    }
}

struct UseOnlyRewriter<'a> {
    replacements: &'a BTreeMap<ValueId, ValueId>,
    changed: bool,
}

impl IrRewriter for UseOnlyRewriter<'_> {
    fn rewrite_value(&mut self, val: ValueId) -> ValueId {
        let next = resolve_replacement(val, self.replacements);
        if next != val {
            self.changed = true;
        }
        next
    }
}

/// Rewrites operand uses across `func` without altering `param.value`, `node.result`,
/// or `Term::CallBr.result`.
pub(super) fn rewrite_uses_in_function(
    func: &mut SsaFunction,
    replacements: &BTreeMap<ValueId, ValueId>,
) -> bool {
    if replacements.is_empty() {
        return false;
    }
    let mut rewriter = UseOnlyRewriter {
        replacements,
        changed: false,
    };
    for (_, block) in func.blocks.iter_mut() {
        for node in &mut block.insts {
            rewrite_inst(&mut rewriter, &mut node.inst);
        }
        match &mut block.term {
            Term::CallBr { asm, .. } => rewrite_inline_asm(&mut rewriter, asm),
            other => rewrite_term(&mut rewriter, other),
        }
    }
    rewriter.changed
}

struct CompactionRewriter<'a> {
    value_map: &'a BTreeMap<ValueId, ValueId>,
    block_map: &'a BTreeMap<BlockId, BlockId>,
}

impl IrRewriter for CompactionRewriter<'_> {
    fn rewrite_value(&mut self, val: ValueId) -> ValueId {
        self.value_map.get(&val).copied().unwrap_or(val)
    }

    fn rewrite_block_ref(&mut self, block: BlockId) -> BlockId {
        self.block_map.get(&block).copied().unwrap_or(block)
    }
}

/// Compacts surviving blocks to dense `BlockId(0..M)` and rebuilds a dense `Arena<ValueDef>`,
/// remapping every definition and reference consistently.
pub(super) fn compact_function(func: &mut SsaFunction, kept_blocks: Option<&BTreeSet<BlockId>>) {
    if func.is_declaration {
        return;
    }
    let mut block_map = BTreeMap::new();
    let mut new_blocks: Arena<SsaBlock> = Arena::new();
    for (raw_bb, block) in func.blocks.iter() {
        let old_id = BlockId(raw_bb);
        if kept_blocks.is_some_and(|kept| !kept.contains(&old_id)) {
            continue;
        }
        let new_id = BlockId(new_blocks.alloc(block.clone()));
        block_map.insert(old_id, new_id);
    }
    func.entry = func.entry.and_then(|e| block_map.get(&e).copied());

    let mut value_map = BTreeMap::new();
    let mut new_values: Arena<ValueDef> = Arena::new();
    for (idx, param) in func.params.iter().enumerate() {
        let new_v = ValueId(new_values.alloc(ValueDef {
            ty: param.ty,
            kind: ValueKind::Param { index: idx as u32 },
        }));
        value_map.insert(param.value, new_v);
    }
    for (raw_bb, block) in new_blocks.iter() {
        let new_bb = BlockId(raw_bb);
        for (idx, node) in block.insts.iter().enumerate() {
            let new_v = ValueId(new_values.alloc(ValueDef {
                ty: node.result_ty,
                kind: ValueKind::Inst {
                    block: new_bb,
                    index: idx as u32,
                },
            }));
            value_map.insert(node.result, new_v);
        }
        if let Term::CallBr { ret_ty, result, .. } = &block.term {
            let new_v = ValueId(new_values.alloc(ValueDef {
                ty: *ret_ty,
                kind: ValueKind::CallBrResult { block: new_bb },
            }));
            value_map.insert(*result, new_v);
        }
    }

    func.blocks = new_blocks;
    func.values = new_values;

    let mut rewriter = CompactionRewriter {
        value_map: &value_map,
        block_map: &block_map,
    };
    for param in &mut func.params {
        param.value = rewriter.rewrite_value(param.value);
    }
    for (_, block) in func.blocks.iter_mut() {
        rewrite_block(&mut rewriter, block);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::ssa::arena::ValueId;
    use crate::ssa::passes::resolve_replacement;

    #[test]
    fn resolve_replacement_handles_cycles_and_chains() {
        let mut map = BTreeMap::new();
        assert_eq!(resolve_replacement(ValueId(0), &map), ValueId(0));

        // Self-loop returns itself immediately.
        map.insert(ValueId(0), ValueId(0));
        assert_eq!(resolve_replacement(ValueId(0), &map), ValueId(0));

        // 2-cycle falls back to original value.
        map.clear();
        map.insert(ValueId(1), ValueId(2));
        map.insert(ValueId(2), ValueId(1));
        assert_eq!(resolve_replacement(ValueId(1), &map), ValueId(1));

        // Tail entering a cycle falls back to original value (bounded by map.len()).
        map.clear();
        map.insert(ValueId(1), ValueId(2));
        map.insert(ValueId(2), ValueId(3));
        map.insert(ValueId(3), ValueId(2));
        assert_eq!(resolve_replacement(ValueId(1), &map), ValueId(1));

        // Acyclic chain of length map.len() resolves completely to terminal value.
        map.clear();
        map.insert(ValueId(1), ValueId(2));
        map.insert(ValueId(2), ValueId(3));
        map.insert(ValueId(3), ValueId(4));
        assert_eq!(resolve_replacement(ValueId(1), &map), ValueId(4));
        assert_eq!(resolve_replacement(ValueId(9), &map), ValueId(9));
    }

    // TEST-V2-W11-11A-BUG-04
    #[test]
    fn test_v2_w11_11a_bug_04_simplify_cfg_masks_const_int() {
        use crate::ssa::builder::SsaModuleBuilder;
        use crate::ssa::inst::{Inst, Linkage, Term};
        use crate::ssa::passes::SsaPass;
        use crate::ssa::passes::simplify_cfg::SimplifyCfgPass;
        use crate::ssa::types::SsaTypeTable;

        // 1) CondBr on I1 ConstInt(2): masked value is 0 -> must branch to else_bb (returns 20).
        let mut b = SsaModuleBuilder::new("cfg_mask", "x86_64-unknown-linux-gnu");
        let mut fb = b.begin_function(
            "cond_mask",
            Linkage::External,
            crate::ssa::inst::CallingConv::C,
            vec![],
            SsaTypeTable::I32,
            false,
        );
        let entry = fb.new_block("entry");
        fb.set_entry(entry);
        let then_bb = fb.new_block("then");
        let else_bb = fb.new_block("else");
        let c2_i1 = fb.emit(
            entry,
            SsaTypeTable::I1,
            Inst::ConstInt {
                ty: SsaTypeTable::I1,
                value: 2,
            },
        );
        fb.terminate(
            entry,
            Term::CondBr {
                cond: c2_i1,
                then_bb,
                else_bb,
            },
        );
        let v10 = fb.emit(
            then_bb,
            SsaTypeTable::I32,
            Inst::ConstInt {
                ty: SsaTypeTable::I32,
                value: 10,
            },
        );
        fb.terminate(then_bb, Term::Ret(Some(v10)));
        let v20 = fb.emit(
            else_bb,
            SsaTypeTable::I32,
            Inst::ConstInt {
                ty: SsaTypeTable::I32,
                value: 20,
            },
        );
        fb.terminate(else_bb, Term::Ret(Some(v20)));
        b.finish_function(fb);

        // 2) Switch on I8 ConstInt(0x102) matching case 2 -> returns 30 (not default 40).
        let mut fb = b.begin_function(
            "sw_scrut",
            Linkage::External,
            crate::ssa::inst::CallingConv::C,
            vec![],
            SsaTypeTable::I32,
            false,
        );
        let entry = fb.new_block("entry");
        fb.set_entry(entry);
        let case_bb = fb.new_block("case2");
        let def_bb = fb.new_block("def");
        let sc = fb.emit(
            entry,
            SsaTypeTable::I8,
            Inst::ConstInt {
                ty: SsaTypeTable::I8,
                value: 0x102,
            },
        );
        fb.terminate(
            entry,
            Term::Switch {
                scrutinee: sc,
                default_bb: def_bb,
                cases: vec![(2, case_bb)],
            },
        );
        let v30 = fb.emit(
            case_bb,
            SsaTypeTable::I32,
            Inst::ConstInt {
                ty: SsaTypeTable::I32,
                value: 30,
            },
        );
        fb.terminate(case_bb, Term::Ret(Some(v30)));
        let v40 = fb.emit(
            def_bb,
            SsaTypeTable::I32,
            Inst::ConstInt {
                ty: SsaTypeTable::I32,
                value: 40,
            },
        );
        fb.terminate(def_bb, Term::Ret(Some(v40)));
        b.finish_function(fb);

        // 3) Switch on I8 ConstInt(2) matching case 0x102 -> returns 50 (not default 60).
        let mut fb = b.begin_function(
            "sw_case",
            Linkage::External,
            crate::ssa::inst::CallingConv::C,
            vec![],
            SsaTypeTable::I32,
            false,
        );
        let entry = fb.new_block("entry");
        fb.set_entry(entry);
        let case_bb = fb.new_block("case102");
        let def_bb = fb.new_block("def");
        let sc = fb.emit(
            entry,
            SsaTypeTable::I8,
            Inst::ConstInt {
                ty: SsaTypeTable::I8,
                value: 2,
            },
        );
        fb.terminate(
            entry,
            Term::Switch {
                scrutinee: sc,
                default_bb: def_bb,
                cases: vec![(0x102, case_bb)],
            },
        );
        let v50 = fb.emit(
            case_bb,
            SsaTypeTable::I32,
            Inst::ConstInt {
                ty: SsaTypeTable::I32,
                value: 50,
            },
        );
        fb.terminate(case_bb, Term::Ret(Some(v50)));
        let v60 = fb.emit(
            def_bb,
            SsaTypeTable::I32,
            Inst::ConstInt {
                ty: SsaTypeTable::I32,
                value: 60,
            },
        );
        fb.terminate(def_bb, Term::Ret(Some(v60)));
        b.finish_function(fb);

        // Defense-in-depth: even if an upstream pass or builder emits unmasked ConstInt/Switch
        // labels (before re-verification), SimplifyCfgPass must mask by bit width.
        let mut data = b.finish().data().clone();
        assert!(SimplifyCfgPass.run_on_module(&mut data));

        let ret_const = |fname: &str| {
            let (_, f) = data
                .functions
                .iter()
                .find(|(_, f)| f.name == fname)
                .expect("func exists");
            let e = f.entry.expect("entry");
            let blk = f.blocks.get(e.0).expect("entry block");
            let Term::Ret(Some(rv)) = blk.term else {
                panic!("expected merged single Ret in {fname}, got {:?}", blk.term);
            };
            blk.insts
                .iter()
                .find_map(|n| match (n.result == rv, &n.inst) {
                    (true, Inst::ConstInt { value, .. }) => Some(*value),
                    _ => None,
                })
                .expect("returned const")
        };
        assert_eq!(
            ret_const("cond_mask"),
            20,
            "I1 value 2 must mask to 0 (else)"
        );
        assert_eq!(
            ret_const("sw_scrut"),
            30,
            "I8 scrutinee 0x102 must mask to 2"
        );
        assert_eq!(ret_const("sw_case"), 50, "I8 case 0x102 must mask to 2");
    }
}

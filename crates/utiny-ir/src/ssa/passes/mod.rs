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

use std::collections::BTreeSet;

use utiny_base::diagnostic_bag::DiagnosticBag;

use crate::ssa::arena::{Arena, BlockId, ValueId};
use crate::ssa::inst::Term;
use crate::ssa::module::{
    SsaBlock, SsaFunction, SsaModule, SsaModuleData, ValueDef, ValueKind, Verified,
};
use crate::ssa::verify::{SsaCfg, verify_ssa};
use crate::ssa::visitor::{
    IrRewriter, rewrite_block, rewrite_inline_asm, rewrite_inst, rewrite_term,
};

pub use const_prop::ConstPropPass;
pub use cse::CsePass;
pub use dce::{DcePass, GlobalDcePass};
pub use inline::InlinePass;
pub use inst_combine::InstCombinePass;
pub use licm::LicmPass;
pub use mem_opt::MemOptPass;
pub use mem2reg::Mem2RegPass;
pub use simplify_cfg::SimplifyCfgPass;
pub use sroa::SroaPass;

/// Dense `ValueId`-indexed map preserving deterministic access without tree/hash overhead.
#[derive(Clone)]
pub(super) struct ValueMap<T> {
    slots: Vec<Option<T>>,
    count: usize,
}

impl<T: Copy> Default for ValueMap<T> {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Copy> ValueMap<T> {
    #[inline]
    pub(super) fn new() -> Self {
        Self {
            slots: Vec::new(),
            count: 0,
        }
    }

    #[inline]
    pub(super) fn with_capacity(len: usize) -> Self {
        Self {
            slots: Vec::with_capacity(len),
            count: 0,
        }
    }

    #[inline]
    pub(super) fn clear(&mut self) {
        if self.count != 0 {
            self.slots.clear();
            self.count = 0;
        }
    }

    #[inline]
    pub(super) fn clear_for_len(&mut self, len: usize) {
        self.clear();
        if self.slots.capacity() < len {
            self.slots.reserve(len - self.slots.len());
        }
    }

    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        self.count == 0
    }

    #[inline]
    pub(super) fn get(&self, id: ValueId) -> Option<&T> {
        self.slots.get(id.0 as usize).and_then(Option::as_ref)
    }

    #[inline]
    pub(super) fn insert(&mut self, id: ValueId, value: T) -> Option<T> {
        let idx = id.0 as usize;
        if idx >= self.slots.len() {
            self.slots.resize(idx + 1, None);
        }
        let prev = self.slots[idx].replace(value);
        if prev.is_none() {
            self.count += 1;
        }
        prev
    }

    #[inline]
    pub(super) fn remove(&mut self, id: ValueId) -> Option<T> {
        let idx = id.0 as usize;
        if let Some(prev) = self.slots.get_mut(idx).and_then(Option::take) {
            self.count -= 1;
            Some(prev)
        } else {
            None
        }
    }

    #[inline]
    pub(super) fn as_slice(&self) -> &[Option<T>] {
        &self.slots
    }
}

/// Dense `ValueId`-indexed boolean set preserving deterministic iteration order.
#[derive(Clone)]
pub(super) struct ValueSet {
    bits: Vec<bool>,
    count: usize,
}

impl Default for ValueSet {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl ValueSet {
    #[inline]
    pub(super) fn new() -> Self {
        Self {
            bits: Vec::new(),
            count: 0,
        }
    }

    #[cfg(test)]
    #[inline]
    pub(super) fn with_capacity(len: usize) -> Self {
        Self {
            bits: Vec::with_capacity(len),
            count: 0,
        }
    }

    #[inline]
    pub(super) fn clear(&mut self) {
        if self.count != 0 {
            self.bits.clear();
            self.count = 0;
        }
    }

    #[inline]
    pub(super) fn copy_from(&mut self, other: &Self) {
        self.bits.clear();
        if other.count != 0 {
            self.bits.extend_from_slice(&other.bits);
        }
        self.count = other.count;
    }

    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        self.count == 0
    }

    #[inline]
    pub(super) fn contains(&self, id: ValueId) -> bool {
        self.bits.get(id.0 as usize).copied().unwrap_or(false)
    }

    #[inline]
    pub(super) fn insert(&mut self, id: ValueId) -> bool {
        let idx = id.0 as usize;
        if idx >= self.bits.len() {
            self.bits.resize(idx + 1, false);
        }
        if self.bits[idx] {
            false
        } else {
            self.bits[idx] = true;
            self.count += 1;
            true
        }
    }

    #[inline]
    pub(super) fn remove(&mut self, id: ValueId) -> bool {
        let idx = id.0 as usize;
        if let Some(flag) = self.bits.get_mut(idx) {
            if *flag {
                *flag = false;
                self.count -= 1;
                return true;
            }
        }
        false
    }
}

#[inline]
pub(super) fn ensure_cfg_cache_len(cache: &mut Vec<Option<SsaCfg>>, func_count: usize) {
    if cache.len() < func_count {
        cache.resize(func_count, None);
    }
}

/// Single module-level transformation over mutable `SsaModuleData`.
pub trait SsaPass: Send + Sync {
    fn name(&self) -> &'static str;
    fn reset_state(&self) {}
    /// Returns `true` only if this pass never modifies block count, block IDs, entry, or terminators.
    fn preserves_cfg(&self) -> bool {
        false
    }
    fn run_on_module(&self, data: &mut SsaModuleData) -> bool;
    /// Runs the pass while reusing and invalidating per-function cached CFGs.
    fn run_on_module_with_cfg(
        &self,
        data: &mut SsaModuleData,
        cfg_cache: &mut Vec<Option<SsaCfg>>,
    ) -> bool {
        let changed = self.run_on_module(data);
        if changed && !self.preserves_cfg() {
            cfg_cache.fill(None);
        }
        changed
    }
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
    pre_passes: Vec<Box<dyn SsaPass>>,
    passes: Vec<Box<dyn SsaPass>>,
    post_inline_cleanup: Vec<Box<dyn SsaPass>>,
    post_passes: Vec<Box<dyn SsaPass>>,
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
            pre_passes: Vec::new(),
            passes: Vec::new(),
            post_inline_cleanup: Vec::new(),
            post_passes: Vec::new(),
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
            pm.pre_passes = vec![Box::new(GlobalDcePass)];
            pm.add_pass(SimplifyCfgPass);
            pm.add_pass(SroaPass);
            pm.add_pass(Mem2RegPass);
            pm.add_pass(MemOptPass);
            pm.add_pass(InstCombinePass);
            pm.add_pass(ConstPropPass);
            pm.add_pass(CsePass);
            pm.add_pass(LicmPass);
            pm.add_pass(DcePass);
            pm.post_passes = vec![Box::new(GlobalDcePass)];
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
        for pass in &self.pre_passes {
            pass.reset_state();
        }
        for pass in &self.passes {
            pass.reset_state();
        }
        for pass in &self.post_inline_cleanup {
            pass.reset_state();
        }
        for pass in &self.post_passes {
            pass.reset_state();
        }
        let mut data = module.into_unverified().into_data();
        let mut cfg_cache: Vec<Option<SsaCfg>> = vec![None; data.functions.len()];
        let mut stats = PassStats::default();
        for pass in &self.pre_passes {
            stats.total_runs += 1;
            ensure_cfg_cache_len(&mut cfg_cache, data.functions.len());
            if pass.run_on_module_with_cfg(&mut data, &mut cfg_cache) {
                stats.changed_passes += 1;
            }
        }
        let mut last_round_inlined = false;
        while stats.rounds < self.max_rounds {
            stats.rounds += 1;
            let mut round_changed = false;
            let mut round_inlined = false;
            for pass in &self.passes {
                stats.total_runs += 1;
                ensure_cfg_cache_len(&mut cfg_cache, data.functions.len());
                if pass.run_on_module_with_cfg(&mut data, &mut cfg_cache) {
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
                ensure_cfg_cache_len(&mut cfg_cache, data.functions.len());
                if pass.run_on_module_with_cfg(&mut data, &mut cfg_cache) {
                    stats.changed_passes += 1;
                }
            }
        }
        if stats.changed_passes > 0 && !self.post_passes.is_empty() {
            for pass in &self.post_passes {
                stats.total_runs += 1;
                ensure_cfg_cache_len(&mut cfg_cache, data.functions.len());
                if pass.run_on_module_with_cfg(&mut data, &mut cfg_cache) {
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

#[inline]
pub(super) fn resolve_replacement_dense(val: ValueId, replacements: &[Option<ValueId>]) -> ValueId {
    let next_of = |v: ValueId| replacements.get(v.0 as usize).copied().flatten();
    let Some(first) = next_of(val) else {
        return val;
    };
    if first == val {
        return val;
    }
    let Some(second) = next_of(first) else {
        return first;
    };
    if second == first {
        return first;
    }
    let mut slow = first;
    let mut fast = second;
    loop {
        if slow == fast {
            return val;
        }
        let Some(f1) = next_of(fast) else {
            return fast;
        };
        if f1 == fast {
            return f1;
        }
        let Some(f2) = next_of(f1) else {
            return f1;
        };
        if f2 == f1 {
            return f2;
        }
        slow = next_of(slow).expect("slow follows validated fast chain");
        fast = f2;
    }
}

struct UseOnlyRewriter<'a> {
    replacements: &'a [Option<ValueId>],
    changed: bool,
}

impl IrRewriter for UseOnlyRewriter<'_> {
    fn rewrite_value(&mut self, val: ValueId) -> ValueId {
        let next = resolve_replacement_dense(val, self.replacements);
        if next != val {
            self.changed = true;
        }
        next
    }
}

/// Rewrites operand uses across `func` using a dense replacement slice without altering
/// `param.value`, `node.result`, or `Term::CallBr.result`.
pub(super) fn rewrite_uses_dense(func: &mut SsaFunction, replacements: &ValueMap<ValueId>) -> bool {
    if replacements.is_empty() {
        return false;
    }
    let mut rewriter = UseOnlyRewriter {
        replacements: replacements.as_slice(),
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

struct SingleUseRewriter {
    from: ValueId,
    to: ValueId,
    changed: bool,
}

impl IrRewriter for SingleUseRewriter {
    fn rewrite_value(&mut self, val: ValueId) -> ValueId {
        if val == self.from {
            self.changed = true;
            self.to
        } else {
            val
        }
    }
}

/// Rewrites all operand occurrences of `from` to `to` without allocating a map.
pub(super) fn rewrite_single_use_in_function(
    func: &mut SsaFunction,
    from: ValueId,
    to: ValueId,
) -> bool {
    if from == to {
        return false;
    }
    let mut rewriter = SingleUseRewriter {
        from,
        to,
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
    value_map: &'a [Option<ValueId>],
    block_map: &'a [Option<BlockId>],
}

impl IrRewriter for CompactionRewriter<'_> {
    fn rewrite_value(&mut self, val: ValueId) -> ValueId {
        self.value_map
            .get(val.0 as usize)
            .copied()
            .flatten()
            .unwrap_or(val)
    }

    fn rewrite_block_ref(&mut self, block: BlockId) -> BlockId {
        self.block_map
            .get(block.0 as usize)
            .copied()
            .flatten()
            .unwrap_or(block)
    }
}

/// Compacts surviving blocks to dense `BlockId(0..M)` and rebuilds a dense `Arena<ValueDef>`,
/// remapping every definition and reference consistently.
pub(super) fn compact_function(func: &mut SsaFunction, kept_blocks: Option<&BTreeSet<BlockId>>) {
    if func.is_declaration {
        return;
    }
    let mut block_map: Vec<Option<BlockId>> = vec![None; func.blocks.len()];
    let mut new_blocks: Arena<SsaBlock> = Arena::new();
    for (raw_bb, block) in func.blocks.iter() {
        let old_id = BlockId(raw_bb);
        if kept_blocks.is_some_and(|kept| !kept.contains(&old_id)) {
            continue;
        }
        let new_id = BlockId(new_blocks.alloc(block.clone()));
        block_map[raw_bb as usize] = Some(new_id);
    }
    func.entry = func
        .entry
        .and_then(|e| block_map.get(e.0 as usize).copied().flatten());

    let mut value_map: Vec<Option<ValueId>> = vec![None; func.values.len()];
    let mut new_values: Arena<ValueDef> = Arena::new();
    for (idx, param) in func.params.iter().enumerate() {
        let new_v = ValueId(new_values.alloc(ValueDef {
            ty: param.ty,
            kind: ValueKind::Param { index: idx as u32 },
        }));
        let old_idx = param.value.0 as usize;
        if old_idx >= value_map.len() {
            value_map.resize(old_idx + 1, None);
        }
        value_map[old_idx] = Some(new_v);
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
            let old_idx = node.result.0 as usize;
            if old_idx >= value_map.len() {
                value_map.resize(old_idx + 1, None);
            }
            value_map[old_idx] = Some(new_v);
        }
        if let Term::CallBr { ret_ty, result, .. } = &block.term {
            let new_v = ValueId(new_values.alloc(ValueDef {
                ty: *ret_ty,
                kind: ValueKind::CallBrResult { block: new_bb },
            }));
            let old_idx = result.0 as usize;
            if old_idx >= value_map.len() {
                value_map.resize(old_idx + 1, None);
            }
            value_map[old_idx] = Some(new_v);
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
    use crate::ssa::arena::ValueId;
    use crate::ssa::passes::{ValueMap, resolve_replacement_dense};

    #[test]
    fn resolve_replacement_handles_cycles_and_chains() {
        let mut map = ValueMap::with_capacity(8);
        assert_eq!(
            resolve_replacement_dense(ValueId(0), map.as_slice()),
            ValueId(0)
        );

        // Self-loop returns itself immediately.
        map.insert(ValueId(0), ValueId(0));
        assert_eq!(
            resolve_replacement_dense(ValueId(0), map.as_slice()),
            ValueId(0)
        );

        // 2-cycle falls back to original value.
        let mut map = ValueMap::with_capacity(8);
        map.insert(ValueId(1), ValueId(2));
        map.insert(ValueId(2), ValueId(1));
        assert_eq!(
            resolve_replacement_dense(ValueId(1), map.as_slice()),
            ValueId(1)
        );

        // Tail entering a cycle falls back to original value.
        let mut map = ValueMap::with_capacity(8);
        map.insert(ValueId(1), ValueId(2));
        map.insert(ValueId(2), ValueId(3));
        map.insert(ValueId(3), ValueId(2));
        assert_eq!(
            resolve_replacement_dense(ValueId(1), map.as_slice()),
            ValueId(1)
        );

        // Tail entering a self-loop resolves to the self-loop node.
        let mut map = ValueMap::with_capacity(8);
        map.insert(ValueId(1), ValueId(2));
        map.insert(ValueId(2), ValueId(3));
        map.insert(ValueId(3), ValueId(3));
        assert_eq!(
            resolve_replacement_dense(ValueId(1), map.as_slice()),
            ValueId(3)
        );

        // Acyclic chain resolves completely to terminal value.
        let mut map = ValueMap::with_capacity(8);
        map.insert(ValueId(1), ValueId(2));
        map.insert(ValueId(2), ValueId(3));
        map.insert(ValueId(3), ValueId(4));
        assert_eq!(
            resolve_replacement_dense(ValueId(1), map.as_slice()),
            ValueId(4)
        );
        assert_eq!(
            resolve_replacement_dense(ValueId(9), map.as_slice()),
            ValueId(9)
        );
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

    // TEST-V2-W11-11E-CFG-CACHE-01
    #[test]
    fn test_v2_w11_11e_cfg_cache_and_standalone_passes() {
        use crate::ssa::builder::SsaModuleBuilder;
        use crate::ssa::inst::{CallingConv, Inst, Linkage, Term};
        use crate::ssa::module::SsaModuleData;
        use crate::ssa::passes::{
            ConstPropPass, CsePass, DcePass, InlinePass, InstCombinePass, LicmPass, Mem2RegPass,
            MemOptPass, SimplifyCfgPass, SroaPass, SsaPass, ValueMap, ValueSet,
            ensure_cfg_cache_len,
        };
        use crate::ssa::types::SsaTypeTable;
        use crate::ssa::verify::SsaCfg;

        assert!(SroaPass.preserves_cfg());
        assert!(Mem2RegPass.preserves_cfg());
        assert!(MemOptPass.preserves_cfg());
        assert!(InstCombinePass.preserves_cfg());
        assert!(ConstPropPass.preserves_cfg());
        assert!(CsePass.preserves_cfg());
        assert!(DcePass.preserves_cfg());
        assert!(!SimplifyCfgPass.preserves_cfg());
        assert!(!LicmPass.preserves_cfg());
        assert!(!InlinePass::default().preserves_cfg());

        let mut vm = ValueMap::with_capacity(0);
        assert_eq!(vm.insert(ValueId(3), 10_u32), None);
        assert_eq!(vm.insert(ValueId(3), 20_u32), Some(10_u32));
        vm.clear_for_len(16);
        assert!(vm.is_empty());
        assert_eq!(vm.get(ValueId(3)), None);
        assert_eq!(vm.insert(ValueId(5), 30_u32), None);
        vm.clear();
        assert!(vm.is_empty());
        assert_eq!(ValueMap::<u32>::new().get(ValueId(0)), None);

        let mut vs = ValueSet::with_capacity(0);
        assert!(vs.insert(ValueId(2)));
        assert!(!vs.insert(ValueId(2)));
        let mut vs_copy = ValueSet::new();
        vs_copy.copy_from(&vs);
        assert!(vs_copy.contains(ValueId(2)));
        assert!(vs.remove(ValueId(2)));
        assert!(!vs.remove(ValueId(2)));
        vs_copy.clear();
        assert!(vs_copy.is_empty());
        assert!(!vs_copy.contains(ValueId(2)));

        let mut b = SsaModuleBuilder::new("standalone_cfg", "x86_64-unknown-linux-gnu");
        let mut fb = b.begin_function(
            "id_fn",
            Linkage::External,
            CallingConv::C,
            vec![],
            SsaTypeTable::I32,
            false,
        );
        let entry = fb.new_block("entry");
        fb.set_entry(entry);
        let c7 = fb.emit(
            entry,
            SsaTypeTable::I32,
            Inst::ConstInt {
                ty: SsaTypeTable::I32,
                value: 7,
            },
        );
        fb.terminate(entry, Term::Ret(Some(c7)));
        b.finish_function(fb);
        let mut data = b.finish().data().clone();

        assert!(!ConstPropPass.run_on_module(&mut data));
        assert!(!CsePass.run_on_module(&mut data));
        assert!(!InstCombinePass.run_on_module(&mut data));
        assert!(!Mem2RegPass.run_on_module(&mut data));
        assert!(!MemOptPass.run_on_module(&mut data));
        assert!(!LicmPass.run_on_module(&mut data));
        assert!(!InlinePass::default().run_on_module(&mut data));

        struct CustomCfgMutPass;
        impl SsaPass for CustomCfgMutPass {
            fn name(&self) -> &'static str {
                "custom-cfg-mut"
            }
            fn run_on_module(&self, _data: &mut SsaModuleData) -> bool {
                true
            }
        }
        let mut cache: Vec<Option<SsaCfg>> = Vec::new();
        ensure_cfg_cache_len(&mut cache, data.functions.len());
        let func = data.functions.get(0).expect("func 0");
        cache[0] = Some(SsaCfg::build(func));
        assert!(cache[0].is_some());
        assert!(CustomCfgMutPass.run_on_module_with_cfg(&mut data, &mut cache));
        assert!(
            cache[0].is_none(),
            "non-CFG-preserving pass returning true must invalidate cfg_cache"
        );
    }
}

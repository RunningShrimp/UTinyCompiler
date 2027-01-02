//! Dead code elimination preserving all side-effecting SSA instructions.

use std::collections::HashMap;

use crate::ssa::arena::{Arena, BlockId, FuncId, SymbolRef, ValueId};
use crate::ssa::inst::{BinOp, Inst, Linkage, Term};
use crate::ssa::module::{SsaFunction, SsaModuleData};
use crate::ssa::passes::{SsaPass, ValueMap, compact_function};
use crate::ssa::verify::SsaCfg;
use crate::ssa::visitor::{
    IrRewriter, IrVisitor, rewrite_module, rewrite_symbol_ref, walk_function, walk_global_init,
    walk_inst, walk_term,
};

/// Removes pure dead instructions and compacts dense `ValueId` arenas.
#[derive(Debug, Clone, Copy, Default)]
pub struct DcePass;

impl SsaPass for DcePass {
    fn name(&self) -> &'static str {
        "dce"
    }

    fn preserves_cfg(&self) -> bool {
        true
    }

    fn run_on_module(&self, data: &mut SsaModuleData) -> bool {
        let mut scratch = DceScratch::default();
        let mut changed = false;
        for (_, func) in data.functions.iter_mut() {
            if !func.is_declaration {
                changed |= eliminate_dead_in_function(func, &mut scratch);
            }
        }
        changed
    }
}

/// Removes unreachable `Linkage::Internal` functions and remaps all surviving `FuncId`s.
#[derive(Debug, Clone, Copy, Default)]
pub struct GlobalDcePass;

impl SsaPass for GlobalDcePass {
    fn name(&self) -> &'static str {
        "global-dce"
    }

    fn run_on_module(&self, data: &mut SsaModuleData) -> bool {
        eliminate_dead_functions(data)
    }

    fn run_on_module_with_cfg(
        &self,
        data: &mut SsaModuleData,
        cfg_cache: &mut Vec<Option<SsaCfg>>,
    ) -> bool {
        let changed = eliminate_dead_functions(data);
        if changed {
            cfg_cache.clear();
            cfg_cache.resize(data.functions.len(), None);
        }
        changed
    }
}

struct FuncRefWorklist<'a> {
    live: &'a mut [bool],
    worklist: &'a mut Vec<FuncId>,
}

impl FuncRefWorklist<'_> {
    #[inline]
    fn mark(&mut self, fid: FuncId) {
        let idx = fid.0 as usize;
        if let Some(flag) = self.live.get_mut(idx) {
            if !*flag {
                *flag = true;
                self.worklist.push(fid);
            }
        }
    }
}

impl IrVisitor for FuncRefWorklist<'_> {
    fn visit_func_ref(&mut self, func: FuncId) {
        self.mark(func);
    }
}

struct FuncIdRemapper<'a> {
    func_map: &'a [Option<FuncId>],
}

impl IrRewriter for FuncIdRemapper<'_> {
    fn rewrite_func_ref(&mut self, func: FuncId) -> FuncId {
        self.func_map
            .get(func.0 as usize)
            .copied()
            .flatten()
            .expect("reachable FuncId must survive GlobalDCE")
    }
}

fn for_each_asm_token<'a>(text: &'a str, mut f: impl FnMut(&'a str)) {
    // Match `utiny-backend-llvm/src/emit/mod.rs` (`collect_asm_tokens`) so AT&T `$sym`
    // immediate references keep exact symbol boundaries.
    for tok in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.')) {
        if !tok.is_empty() {
            f(tok);
        }
    }
}

/// Computes module-level reachability over functions and compacts out dead `Linkage::Internal`
/// definitions while remapping every `FuncId` across functions, globals, aliases, and side tables.
pub fn eliminate_dead_functions(data: &mut SsaModuleData) -> bool {
    let func_count = data.functions.len();
    if func_count == 0 {
        return false;
    }

    let mut internal_by_name: HashMap<&str, Vec<FuncId>> = HashMap::new();
    for (raw_fid, func) in data.functions.iter() {
        if func.linkage == Linkage::Internal && !func.is_declaration && !func.name.is_empty() {
            internal_by_name
                .entry(func.name.as_str())
                .or_default()
                .push(FuncId(raw_fid));
        }
    }
    let mark_asm = |marker: &mut FuncRefWorklist<'_>, template: &str| {
        if internal_by_name.is_empty() || template.is_empty() {
            return;
        }
        for_each_asm_token(template, |tok| {
            if let Some(fids) = internal_by_name.get(tok) {
                for &fid in fids {
                    marker.mark(fid);
                }
            }
        });
    };

    let mut live = vec![false; func_count];
    let mut worklist = Vec::new();
    {
        let mut marker = FuncRefWorklist {
            live: &mut live,
            worklist: &mut worklist,
        };
        for (raw_fid, func) in data.functions.iter() {
            if func.linkage != Linkage::Internal
                || func.is_declaration
                || data.linker_used_symbols.contains(&func.name)
            {
                marker.mark(FuncId(raw_fid));
            }
        }
        for asm in &data.module_asm {
            mark_asm(&mut marker, asm);
        }
        for &sym in &data.used_symbols {
            if let SymbolRef::Func(fid) = sym {
                marker.mark(fid);
            }
        }
        for alias in &data.aliases {
            if let SymbolRef::Func(fid) = alias.target {
                marker.mark(fid);
            }
        }
        for (_, global) in data.globals.iter() {
            walk_global_init(&mut marker, &global.init);
        }
    }

    while let Some(fid) = worklist.pop() {
        let Some(func) = data.functions.get(fid.0) else {
            continue;
        };
        let mut marker = FuncRefWorklist {
            live: &mut live,
            worklist: &mut worklist,
        };
        walk_function(&mut marker, func);
        if !internal_by_name.is_empty() {
            for (_, block) in func.blocks.iter() {
                for node in &block.insts {
                    if let Inst::InlineAsm(asm) = &node.inst {
                        mark_asm(&mut marker, &asm.template);
                    }
                }
                if let Term::CallBr { asm, .. } = &block.term {
                    mark_asm(&mut marker, &asm.template);
                }
            }
        }
    }

    if live.iter().all(|&is_live| is_live) {
        return false;
    }

    let old_funcs = std::mem::take(&mut data.functions).into_vec();
    let mut func_map = vec![None; old_funcs.len()];
    let mut new_funcs = Arena::new();
    for (raw_fid, func) in old_funcs.into_iter().enumerate() {
        if live[raw_fid] {
            let new_id = FuncId(new_funcs.alloc(func));
            func_map[raw_fid] = Some(new_id);
        }
    }
    data.functions = new_funcs;

    data.symbol_visibilities.retain(|(sym, _)| match sym {
        SymbolRef::Func(fid) => func_map.get(fid.0 as usize).copied().flatten().is_some(),
        SymbolRef::Global(_) => true,
    });

    let mut remapper = FuncIdRemapper {
        func_map: &func_map,
    };
    rewrite_module(&mut remapper, data);
    for alias in &mut data.aliases {
        alias.target = rewrite_symbol_ref(&mut remapper, alias.target);
    }
    true
}

/// Exhaustive side-effect classification over all 33 `Inst` variants (no wildcard).
pub(super) fn is_side_effecting(inst: &Inst) -> bool {
    match inst {
        Inst::BinOp {
            op: BinOp::SDiv | BinOp::UDiv | BinOp::SRem | BinOp::URem,
            ..
        }
        | Inst::Alloca { count: Some(_), .. }
        | Inst::Load { .. }
        | Inst::Store { .. }
        | Inst::Memcpy { .. }
        | Inst::Memset { .. }
        | Inst::Call { .. }
        | Inst::CallIndirect { .. }
        | Inst::AtomicRmw { .. }
        | Inst::CmpXchg { .. }
        | Inst::Fence { .. }
        | Inst::InlineAsm(_)
        | Inst::VaArg { .. }
        | Inst::VaCtl { .. } => true,
        Inst::ConstInt { .. }
        | Inst::ConstFloat { .. }
        | Inst::ConstNull
        | Inst::ConstAddr { .. }
        | Inst::BinOp {
            op:
                BinOp::Add
                | BinOp::Sub
                | BinOp::Mul
                | BinOp::And
                | BinOp::Or
                | BinOp::Xor
                | BinOp::Shl
                | BinOp::LShr
                | BinOp::AShr
                | BinOp::FAdd
                | BinOp::FSub
                | BinOp::FMul
                | BinOp::FDiv
                | BinOp::FRem,
            ..
        }
        | Inst::UnaryOp { .. }
        | Inst::ICmp { .. }
        | Inst::FCmp { .. }
        | Inst::Select { .. }
        | Inst::Trunc { .. }
        | Inst::ZExt { .. }
        | Inst::SExt { .. }
        | Inst::FpCast { .. }
        | Inst::BitCast { .. }
        | Inst::PtrToInt { .. }
        | Inst::IntToPtr { .. }
        | Inst::Alloca { count: None, .. }
        | Inst::Gep { .. }
        | Inst::ExtractValue { .. }
        | Inst::InsertValue { .. }
        | Inst::Phi { .. } => false,
    }
}

#[derive(Default)]
struct UseCollector(Vec<ValueId>);

impl IrVisitor for UseCollector {
    fn visit_value(&mut self, val: ValueId) {
        self.0.push(val);
    }
}

#[derive(Default)]
struct DceScratch {
    def_site: ValueMap<(BlockId, usize)>,
    live: Vec<Vec<bool>>,
    worklist: Vec<(BlockId, usize)>,
    uses: UseCollector,
}

fn eliminate_dead_in_function(func: &mut SsaFunction, scratch: &mut DceScratch) -> bool {
    let def_site = &mut scratch.def_site;
    let live = &mut scratch.live;
    let worklist = &mut scratch.worklist;
    let uses = &mut scratch.uses;
    def_site.clear_for_len(func.values.len());
    if live.len() < func.blocks.len() {
        live.resize_with(func.blocks.len(), Vec::new);
    }
    worklist.clear();
    uses.0.clear();
    for (raw_bb, block) in func.blocks.iter() {
        let bb = BlockId(raw_bb);
        let row = &mut live[raw_bb as usize];
        row.clear();
        row.resize(block.insts.len(), false);
        for (idx, node) in block.insts.iter().enumerate() {
            def_site.insert(node.result, (bb, idx));
        }
    }

    for (raw_bb, block) in func.blocks.iter() {
        let bb = BlockId(raw_bb);
        uses.0.clear();
        walk_term(uses, &block.term);
        for &val in &uses.0 {
            if let Some(&loc) = def_site.get(val) {
                let flag = &mut live[loc.0.0 as usize][loc.1];
                if !*flag {
                    *flag = true;
                    worklist.push(loc);
                }
            }
        }
        for (idx, node) in block.insts.iter().enumerate() {
            if is_side_effecting(&node.inst) {
                let flag = &mut live[raw_bb as usize][idx];
                if !*flag {
                    *flag = true;
                    worklist.push((bb, idx));
                }
            }
        }
    }

    while let Some((bb, idx)) = worklist.pop() {
        uses.0.clear();
        let inst = &func.blocks.get(bb.0).expect("def block exists").insts[idx].inst;
        walk_inst(uses, inst);
        for &val in &uses.0 {
            if let Some(&loc) = def_site.get(val) {
                let flag = &mut live[loc.0.0 as usize][loc.1];
                if !*flag {
                    *flag = true;
                    worklist.push(loc);
                }
            }
        }
    }

    let mut removed_any = false;
    for (raw_bb, block) in func.blocks.iter_mut() {
        let block_live = &live[raw_bb as usize];
        let mut idx = 0_usize;
        let before = block.insts.len();
        block.insts.retain(|_| {
            let keep = block_live[idx];
            idx += 1;
            keep
        });
        if block.insts.len() != before {
            removed_any = true;
        }
    }

    if removed_any {
        compact_function(func, None);
    }
    removed_any
}

//! SSA IR v3 CFG construction, Cooper-Harvey-Kennedy dominators, and full verifier.

use std::collections::{BTreeMap, BTreeSet};

use utiny_abi::TargetSpec;
use utiny_base::diagnostic::Diagnostic;
use utiny_base::diagnostic_bag::DiagnosticBag;

use crate::ssa::arena::{BlockId, ValueId};
use crate::ssa::inst::{FpCastOp, GepIndex, InlineAsmPayload, Inst, Term, UnaryOp};
use crate::ssa::module::{
    GlobalData, GlobalInit, SsaFunction, SsaModule, SsaModuleData, Unverified, ValueKind, Verified,
};
use crate::ssa::types::{SsaType, SsaTypeTable};
use crate::ssa::visitor::{IrVisitor, walk_inst, walk_term};

/// Control-flow graph and dominator tree for a single `SsaFunction`.
#[derive(Debug, Clone)]
pub struct SsaCfg {
    pub entry: BlockId,
    pub successors: Vec<Vec<BlockId>>,
    pub predecessors: Vec<Vec<BlockId>>,
    pub reachable: Vec<bool>,
    pub rpo: Vec<BlockId>,
    pub idom: Vec<Option<BlockId>>,
}

struct BlockRefCollector(Vec<BlockId>);
impl IrVisitor for BlockRefCollector {
    fn visit_block_ref(&mut self, block: BlockId) {
        self.0.push(block);
    }
}

struct ValueRefCollector(Vec<ValueId>);
impl IrVisitor for ValueRefCollector {
    fn visit_value(&mut self, val: ValueId) {
        self.0.push(val);
    }
}

impl SsaCfg {
    /// Builds CFG edges, reachability, RPO ordering, and iterative dominators.
    pub fn build(func: &SsaFunction) -> Self {
        let count = func.blocks.len();
        let mut successors = vec![Vec::new(); count];
        let mut predecessors = vec![Vec::new(); count];
        for (raw, block) in func.blocks.iter() {
            let idx = raw as usize;
            let mut collector = BlockRefCollector(Vec::new());
            walk_term(&mut collector, &block.term);
            for target in collector.0 {
                if (target.0 as usize) < count {
                    successors[idx].push(target);
                    predecessors[target.0 as usize].push(BlockId(raw));
                }
            }
        }
        let entry = func
            .entry
            .filter(|b| (b.0 as usize) < count)
            .unwrap_or(BlockId(0));
        let mut reachable = vec![false; count];
        let mut postorder = Vec::new();
        if count > 0 {
            let mut stack: Vec<(usize, usize)> = vec![(entry.0 as usize, 0)];
            reachable[entry.0 as usize] = true;
            while let Some((node, next_i)) = stack.last_mut() {
                if *next_i < successors[*node].len() {
                    let succ = successors[*node][*next_i].0 as usize;
                    *next_i += 1;
                    if !reachable[succ] {
                        reachable[succ] = true;
                        stack.push((succ, 0));
                    }
                } else {
                    postorder.push(BlockId(*node as u32));
                    stack.pop();
                }
            }
        }
        postorder.reverse();
        let rpo = postorder;
        let mut rpo_num = vec![usize::MAX; count];
        for (pos, bb) in rpo.iter().enumerate() {
            rpo_num[bb.0 as usize] = pos;
        }
        let mut idom: Vec<Option<BlockId>> = vec![None; count];
        if !rpo.is_empty() {
            idom[entry.0 as usize] = Some(entry);
            let mut changed = true;
            while changed {
                changed = false;
                for &bb in rpo.iter().skip(1) {
                    let mut new_idom: Option<BlockId> = None;
                    for &pred in &predecessors[bb.0 as usize] {
                        if !reachable[pred.0 as usize] || idom[pred.0 as usize].is_none() {
                            continue;
                        }
                        new_idom = Some(match new_idom {
                            None => pred,
                            Some(cur) => intersect_dom(pred, cur, &idom, &rpo_num),
                        });
                    }
                    if new_idom != idom[bb.0 as usize] {
                        idom[bb.0 as usize] = new_idom;
                        changed = true;
                    }
                }
            }
        }
        Self {
            entry,
            successors,
            predecessors,
            reachable,
            rpo,
            idom,
        }
    }

    pub fn dominates(&self, a: BlockId, b: BlockId) -> bool {
        let (ai, bi) = (a.0 as usize, b.0 as usize);
        if ai >= self.reachable.len() || bi >= self.reachable.len() {
            return false;
        }
        if !self.reachable[ai] || !self.reachable[bi] {
            return false;
        }
        let mut cur = b;
        loop {
            if cur == a {
                return true;
            }
            match self.idom[cur.0 as usize] {
                Some(parent) if parent != cur => cur = parent,
                _ => return false,
            }
        }
    }

    pub fn strictly_dominates(&self, a: BlockId, b: BlockId) -> bool {
        a != b && self.dominates(a, b)
    }
}

fn intersect_dom(
    mut b1: BlockId,
    mut b2: BlockId,
    idom: &[Option<BlockId>],
    rpo_num: &[usize],
) -> BlockId {
    while b1 != b2 {
        while rpo_num[b1.0 as usize] > rpo_num[b2.0 as usize] {
            b1 = idom[b1.0 as usize].expect("reachable predecessor has idom");
        }
        while rpo_num[b2.0 as usize] > rpo_num[b1.0 as usize] {
            b2 = idom[b2.0 as usize].expect("reachable predecessor has idom");
        }
    }
    b1
}

fn push_err(bag: &mut DiagnosticBag, code: &str, msg: impl Into<String>, help: impl Into<String>) {
    bag.push_boxed(Diagnostic::ir_invalid(code, "ir_verify", msg, help));
}

/// Verifies every type, CFG, Phi, inline-asm, and SSA dominance invariant.
///
/// This is the sole constructor for `SsaModule<Verified>`.
pub fn verify_ssa(module: SsaModule<Unverified>) -> Result<SsaModule<Verified>, DiagnosticBag> {
    let data = module.into_data();
    let mut bag = DiagnosticBag::default();
    if let Err(diag) = data.types.validate() {
        bag.push_boxed(diag);
        return Err(bag);
    }
    if TargetSpec::from_triple(&data.target_triple).is_none() {
        push_err(
            &mut bag,
            "E-SSA-TARGET",
            format!(
                "unsupported target triple in SSA module: {}",
                data.target_triple
            ),
            "use a supported TargetSpec triple",
        );
    }
    verify_globals(&data, &mut bag);
    let mut ext_fns = BTreeSet::new();
    for (raw_fid, func) in data.functions.iter() {
        if matches!(func.linkage, crate::ssa::inst::Linkage::External)
            && !ext_fns.insert(func.name.clone())
        {
            push_err(
                &mut bag,
                "E-SSA-FUNC",
                format!("duplicate external function symbol: {}", func.name),
                "give each external function a unique symbol name",
            );
        }
        verify_function(&data, raw_fid, func, &mut bag);
    }
    if bag.has_errors() {
        Err(bag)
    } else {
        Ok(SsaModule::from_verified_data(data))
    }
}

fn verify_globals(data: &SsaModuleData, bag: &mut DiagnosticBag) {
    let mut ext_globals = BTreeSet::new();
    for (raw_gid, global) in data.globals.iter() {
        if matches!(global.linkage, crate::ssa::inst::Linkage::External)
            && !ext_globals.insert(global.name.clone())
        {
            push_err(
                bag,
                "E-SSA-GLOBAL",
                format!("duplicate external global symbol: {}", global.name),
                "give each external global a unique symbol name",
            );
        }
        if !valid_non_void(&data.types, global.ty) {
            push_err(
                bag,
                "E-SSA-GLOBAL",
                format!(
                    "global g{raw_gid} ({}) has invalid or void type",
                    global.name
                ),
                "use a sized non-void type in SsaTypeTable",
            );
            continue;
        }
        verify_global_init(data, global, &global.init, global.ty, bag);
    }
}

fn verify_global_init(
    data: &SsaModuleData,
    global: &GlobalData,
    init: &GlobalInit,
    expected_ty: crate::ssa::arena::TypeId,
    bag: &mut DiagnosticBag,
) {
    match init {
        GlobalInit::ZeroInit | GlobalInit::Extern | GlobalInit::Bytes(_) => {}
        GlobalInit::Int { ty, .. } => {
            if *ty != expected_ty || !data.types.is_int(*ty) {
                push_err(
                    bag,
                    "E-SSA-GLOBAL",
                    format!("global `{}` integer initializer type mismatch", global.name),
                    "match GlobalInit::Int.ty to the global field type",
                );
            }
        }
        GlobalInit::Float { ty, .. } => {
            if *ty != expected_ty || !data.types.is_float(*ty) {
                push_err(
                    bag,
                    "E-SSA-GLOBAL",
                    format!("global `{}` float initializer type mismatch", global.name),
                    "match GlobalInit::Float.ty to the global field type",
                );
            }
        }
        GlobalInit::SymbolAddr(sym) => {
            if !data.types.is_ptr(expected_ty) {
                push_err(
                    bag,
                    "E-SSA-GLOBAL",
                    format!("global `{}` symbol address requires Ptr type", global.name),
                    "declare symbol-address globals as SsaTypeTable::PTR",
                );
            }
            let valid = match sym {
                crate::ssa::arena::SymbolRef::Func(fid) => data.functions.get(fid.0).is_some(),
                crate::ssa::arena::SymbolRef::Global(gid) => data.globals.get(gid.0).is_some(),
            };
            if !valid {
                push_err(
                    bag,
                    "E-SSA-GLOBAL",
                    format!(
                        "global `{}` initializer references out-of-bounds symbol",
                        global.name
                    ),
                    "reference an existing FuncId or GlobalId in the module",
                );
            }
        }
        GlobalInit::Aggregate(items) => match data.types.get(expected_ty) {
            Some(SsaType::Array { elem, len }) => {
                if items.len() as u64 != *len {
                    push_err(
                        bag,
                        "E-SSA-GLOBAL",
                        format!("global `{}` array initializer length mismatch", global.name),
                        "supply one initializer per array element",
                    );
                }
                for item in items {
                    verify_global_init(data, global, item, *elem, bag);
                }
            }
            Some(SsaType::Struct { fields, .. }) => {
                if items.len() != fields.len() {
                    push_err(
                        bag,
                        "E-SSA-GLOBAL",
                        format!(
                            "global `{}` struct initializer field count mismatch",
                            global.name
                        ),
                        "supply one initializer per struct field",
                    );
                }
                for (item, &f_ty) in items.iter().zip(fields) {
                    verify_global_init(data, global, item, f_ty, bag);
                }
            }
            _ => push_err(
                bag,
                "E-SSA-GLOBAL",
                format!(
                    "global `{}` aggregate initializer on non-aggregate type",
                    global.name
                ),
                "use an Array or Struct type for GlobalInit::Aggregate",
            ),
        },
    }
}

fn verify_function(
    data: &SsaModuleData,
    raw_fid: u32,
    func: &SsaFunction,
    bag: &mut DiagnosticBag,
) {
    let tt = &data.types;
    if tt.get(func.ret_ty).is_none() {
        push_err(
            bag,
            "E-SSA-FUNC",
            format!("func f{raw_fid} ({}): invalid return type", func.name),
            "use a valid TypeId from SsaTypeTable",
        );
    }
    let mut seen_defs: BTreeMap<ValueId, ValueKind> = BTreeMap::new();
    for (idx, param) in func.params.iter().enumerate() {
        if !valid_non_void(tt, param.ty) {
            push_err(
                bag,
                "E-SSA-FUNC",
                format!("func `{}` param {idx} has invalid or void type", func.name),
                "use a sized non-void parameter type",
            );
        }
        let expected_kind = ValueKind::Param { index: idx as u32 };
        check_value_def(
            func,
            param.value,
            param.ty,
            expected_kind,
            &mut seen_defs,
            bag,
        );
    }
    if func.is_declaration {
        if !func.blocks.is_empty() || func.entry.is_some() {
            push_err(
                bag,
                "E-SSA-FUNC",
                format!("declaration `{}` cannot contain blocks or entry", func.name),
                "remove blocks from external declarations",
            );
        }
        return;
    }
    let Some(entry) = func.entry else {
        push_err(
            bag,
            "E-SSA-FUNC",
            format!("func `{}` missing entry block", func.name),
            "set entry to a valid BlockId",
        );
        return;
    };
    if (entry.0 as usize) >= func.blocks.len() {
        push_err(
            bag,
            "E-SSA-BLOCK-OOB",
            format!(
                "func `{}` entry block b{} out of bounds",
                func.name, entry.0
            ),
            "set entry to an existing block in func.blocks",
        );
        return;
    }

    // 1. Validate block target bounds via IrVisitor and record all ValueId defs.
    for (raw_bb, block) in func.blocks.iter() {
        let bb = BlockId(raw_bb);
        let mut bb_refs = BlockRefCollector(Vec::new());
        for (idx, node) in block.insts.iter().enumerate() {
            if tt.get(node.result_ty).is_none() {
                push_err(
                    bag,
                    "E-SSA-TYPE",
                    format!(
                        "func `{}` b{raw_bb} inst {idx}: invalid result_ty",
                        func.name
                    ),
                    "reference a valid TypeId",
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
        for target in bb_refs.0 {
            if (target.0 as usize) >= func.blocks.len() {
                push_err(
                    bag,
                    "E-SSA-BLOCK-OOB",
                    format!(
                        "func `{}` b{raw_bb}: block reference b{} out of bounds",
                        func.name, target.0
                    ),
                    "reference a valid BlockId within func.blocks",
                );
            }
        }
        if let Term::CallBr { ret_ty, result, .. } = &block.term {
            if tt.get(*ret_ty).is_none() {
                push_err(
                    bag,
                    "E-SSA-ASM-TYPE",
                    format!("func `{}` b{raw_bb}: CallBr ret_ty invalid", func.name),
                    "use a valid TypeId for CallBr ret_ty",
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

    let cfg = SsaCfg::build(func);

    // 2. Verify Phis, instructions, terminators, and SSA dominance.
    for (raw_bb, block) in func.blocks.iter() {
        let bb = BlockId(raw_bb);
        let reach_preds: BTreeSet<BlockId> = cfg.predecessors[raw_bb as usize]
            .iter()
            .copied()
            .filter(|p| cfg.reachable[p.0 as usize])
            .collect();
        let mut saw_non_phi = false;
        for (idx, node) in block.insts.iter().enumerate() {
            if let Inst::Phi { incoming } = &node.inst {
                if saw_non_phi {
                    push_err(
                        bag,
                        "E-SSA-PHI-PLACEMENT",
                        format!(
                            "func `{}` b{raw_bb}: Phi at index {idx} follows non-Phi instruction",
                            func.name
                        ),
                        "place all Phi instructions contiguously at the top of the block",
                    );
                }
                verify_phi(
                    tt,
                    func,
                    &cfg,
                    bb,
                    &reach_preds,
                    node.result_ty,
                    incoming,
                    bag,
                );
            } else {
                saw_non_phi = true;
                let mut uses = ValueRefCollector(Vec::new());
                walk_inst(&mut uses, &node.inst);
                for u in uses.0 {
                    check_dominates_inst(func, &cfg, u, bb, idx as u32, bag);
                }
                verify_inst_types(data, func, node, bag);
            }
        }
        let mut term_uses = ValueRefCollector(Vec::new());
        walk_term(&mut term_uses, &block.term);
        for u in term_uses.0 {
            check_dominates_inst(func, &cfg, u, bb, block.insts.len() as u32, bag);
        }
        verify_term_types(data, func, bb, &block.term, bag);
    }
}

fn check_value_def(
    func: &SsaFunction,
    val: ValueId,
    ty: crate::ssa::arena::TypeId,
    expected_kind: ValueKind,
    seen_defs: &mut BTreeMap<ValueId, ValueKind>,
    bag: &mut DiagnosticBag,
) {
    if seen_defs.insert(val, expected_kind).is_some() {
        push_err(
            bag,
            "E-SSA-FUNC",
            format!(
                "func `{}`: duplicate definition of ValueId v{}",
                func.name, val.0
            ),
            "every SSA ValueId must be defined exactly once",
        );
    }
    match func.values.get(val.0) {
        Some(vdef) if vdef.ty == ty && vdef.kind == expected_kind => {}
        Some(vdef) => push_err(
            bag,
            "E-SSA-FUNC",
            format!(
                "func `{}`: ValueDef mismatch for v{} (expected {:?}/{ty:?}, got {:?}/{:?})",
                func.name, val.0, expected_kind, vdef.kind, vdef.ty
            ),
            "keep func.values synchronized with defining params, instructions, and CallBr",
        ),
        None => push_err(
            bag,
            "E-SSA-UNDEF-VALUE",
            format!(
                "func `{}`: defining ValueId v{} missing from func.values",
                func.name, val.0
            ),
            "allocate every ValueId through func.values",
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn verify_phi(
    tt: &SsaTypeTable,
    func: &SsaFunction,
    cfg: &SsaCfg,
    bb: BlockId,
    reach_preds: &BTreeSet<BlockId>,
    result_ty: crate::ssa::arena::TypeId,
    incoming: &[(BlockId, ValueId)],
    bag: &mut DiagnosticBag,
) {
    if !valid_non_void(tt, result_ty) {
        push_err(
            bag,
            "E-SSA-TYPE",
            format!(
                "func `{}` b{}: Phi requires a sized non-void type",
                func.name, bb.0
            ),
            "use a non-void value type for Phi nodes",
        );
    }
    let mut seen_preds = BTreeSet::new();
    for &(pred, val) in incoming {
        if !seen_preds.insert(pred) {
            push_err(
                bag,
                "E-SSA-PHI-DUP-PRED",
                format!(
                    "func `{}` b{}: duplicate Phi predecessor b{}",
                    func.name, bb.0, pred.0
                ),
                "list each incoming predecessor block exactly once",
            );
        }
        if !reach_preds.contains(&pred) {
            push_err(
                bag,
                "E-SSA-PHI-PRED",
                format!(
                    "func `{}` b{}: Phi predecessor b{} is not a reachable CFG predecessor",
                    func.name, bb.0, pred.0
                ),
                "match Phi incoming blocks to reachable CFG predecessors",
            );
            continue;
        }
        if let Some(vdef) = value_def_or_err(func, val, bag) {
            if vdef.ty != result_ty {
                push_err(
                    bag,
                    "E-SSA-TYPE",
                    format!(
                        "func `{}` b{}: Phi incoming v{} type mismatch",
                        func.name, bb.0, val.0
                    ),
                    "ensure every Phi operand matches the Phi result type",
                );
            }
            check_dominates_block_end(func, cfg, val, pred, bag);
        }
    }
    for &pred in reach_preds {
        if !seen_preds.contains(&pred) {
            push_err(
                bag,
                "E-SSA-PHI-MISSING-PRED",
                format!(
                    "func `{}` b{}: Phi missing reachable predecessor b{}",
                    func.name, bb.0, pred.0
                ),
                "provide an incoming value for every reachable predecessor",
            );
        }
    }
}

fn value_def_or_err<'a>(
    func: &'a SsaFunction,
    val: ValueId,
    bag: &mut DiagnosticBag,
) -> Option<&'a crate::ssa::module::ValueDef> {
    let Some(def) = func.values.get(val.0) else {
        push_err(
            bag,
            "E-SSA-UNDEF-VALUE",
            format!(
                "func `{}` references undefined ValueId v{}",
                func.name, val.0
            ),
            "reference a ValueId defined in func.values",
        );
        return None;
    };
    Some(def)
}

fn check_dominates_inst(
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
        ValueKind::CallBrResult { block } => match func.blocks.get(block.0).map(|b| &b.term) {
            Some(Term::CallBr { normal, .. }) => block != use_bb && cfg.dominates(*normal, use_bb),
            _ => false,
        },
    };
    if !ok {
        push_err(
            bag,
            "E-SSA-DOMINANCE",
            format!(
                "func `{}`: value v{} does not dominate its use in b{} (inst {use_idx})",
                func.name, val.0, use_bb.0
            ),
            "ensure every SSA register definition strictly dominates all uses",
        );
    }
}

fn check_dominates_block_end(
    func: &SsaFunction,
    cfg: &SsaCfg,
    val: ValueId,
    pred: BlockId,
    bag: &mut DiagnosticBag,
) {
    let Some(def) = func.values.get(val.0) else {
        return;
    };
    let ok = match def.kind {
        ValueKind::Param { .. } => true,
        ValueKind::Inst { block, .. } => cfg.dominates(block, pred),
        ValueKind::CallBrResult { block } => match func.blocks.get(block.0).map(|b| &b.term) {
            Some(Term::CallBr { normal, .. }) => block != pred && cfg.dominates(*normal, pred),
            _ => false,
        },
    };
    if !ok {
        push_err(
            bag,
            "E-SSA-DOMINANCE",
            format!(
                "func `{}`: Phi value v{} does not dominate predecessor b{}",
                func.name, val.0, pred.0
            ),
            "ensure each Phi incoming value dominates the end of its predecessor block",
        );
    }
}

fn val_ty(func: &SsaFunction, val: ValueId) -> Option<crate::ssa::arena::TypeId> {
    func.values.get(val.0).map(|d| d.ty)
}

fn valid_non_void(tt: &SsaTypeTable, ty: crate::ssa::arena::TypeId) -> bool {
    matches!(
        tt.get(ty),
        Some(
            SsaType::Int { .. }
                | SsaType::Float(_)
                | SsaType::Ptr
                | SsaType::Array { .. }
                | SsaType::Struct { .. }
        )
    )
}

fn verify_inline_asm(
    tt: &SsaTypeTable,
    func: &SsaFunction,
    asm: &InlineAsmPayload,
    ctx: &str,
    bag: &mut DiagnosticBag,
) {
    if asm.template.trim().is_empty() {
        push_err(
            bag,
            "E-SSA-ASM",
            format!("func `{}` {ctx}: inline asm template is empty", func.name),
            "provide a non-empty asm template string",
        );
    }
    if asm.args.len() != asm.arg_types.len() {
        push_err(
            bag,
            "E-SSA-ASM-TYPE",
            format!(
                "func `{}` {ctx}: inline asm args ({}) and arg_types ({}) length mismatch",
                func.name,
                asm.args.len(),
                asm.arg_types.len()
            ),
            "supply one TypeId in arg_types per value in args",
        );
        return;
    }
    for (i, (&arg, &declared_ty)) in asm.args.iter().zip(&asm.arg_types).enumerate() {
        if tt.get(declared_ty).is_none() || val_ty(func, arg) != Some(declared_ty) {
            push_err(
                bag,
                "E-SSA-ASM-TYPE",
                format!(
                    "func `{}` {ctx}: inline asm arg {i} has type {:?}, expected {:?}",
                    func.name,
                    val_ty(func, arg),
                    declared_ty
                ),
                "match InlineAsmPayload.arg_types[i] to the type of args[i]",
            );
        }
    }
}

fn verify_inst_types(
    data: &SsaModuleData,
    func: &SsaFunction,
    node: &crate::ssa::inst::InstNode,
    bag: &mut DiagnosticBag,
) {
    let tt = &data.types;
    let res = node.result_ty;
    match &node.inst {
        Inst::ConstInt { ty, .. } => {
            if *ty != res || !tt.is_int(*ty) {
                push_err(
                    bag,
                    "E-SSA-TYPE",
                    format!(
                        "func `{}`: ConstInt requires matching integer type",
                        func.name
                    ),
                    "match ConstInt.ty and result_ty",
                );
            }
        }
        Inst::ConstFloat { ty, .. } => {
            if *ty != res || !tt.is_float(*ty) {
                push_err(
                    bag,
                    "E-SSA-TYPE",
                    format!(
                        "func `{}`: ConstFloat requires matching float type",
                        func.name
                    ),
                    "match ConstFloat.ty and result_ty",
                );
            }
        }
        Inst::ConstNull => {
            if !tt.is_ptr(res) {
                push_err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{}`: ConstNull requires Ptr result", func.name),
                    "set result_ty to SsaTypeTable::PTR",
                );
            }
        }
        Inst::ConstAddr { sym } => {
            if !tt.is_ptr(res) {
                push_err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{}`: ConstAddr requires Ptr result", func.name),
                    "set result_ty to SsaTypeTable::PTR",
                );
            }
            let exists = match sym {
                crate::ssa::arena::SymbolRef::Func(fid) => data.functions.get(fid.0).is_some(),
                crate::ssa::arena::SymbolRef::Global(gid) => data.globals.get(gid.0).is_some(),
            };
            if !exists {
                push_err(
                    bag,
                    "E-SSA-CALL",
                    format!("func `{}`: ConstAddr references invalid symbol", func.name),
                    "reference an existing FuncId or GlobalId",
                );
            }
        }
        Inst::BinOp { op, lhs, rhs } => {
            let (lt, rt) = (val_ty(func, *lhs), val_ty(func, *rhs));
            let kind_ok = if op.is_float() {
                tt.is_float(res)
            } else {
                tt.is_int(res)
            };
            if !kind_ok || lt != Some(res) || rt != Some(res) {
                push_err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{}`: BinOp {op:?} operand/result mismatch", func.name),
                    "match lhs, rhs, and result_ty to compatible scalar types",
                );
            }
        }
        Inst::UnaryOp { op, operand } => {
            let kind_ok = match op {
                UnaryOp::FNeg => tt.is_float(res),
                UnaryOp::BitNot => tt.is_int(res),
            };
            if !kind_ok || val_ty(func, *operand) != Some(res) {
                push_err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{}`: UnaryOp {op:?} type mismatch", func.name),
                    "match operand and result_ty",
                );
            }
        }
        Inst::ICmp { lhs, rhs, .. } => {
            if res != SsaTypeTable::I1
                || val_ty(func, *lhs) != val_ty(func, *rhs)
                || !val_ty(func, *lhs).is_some_and(|t| tt.is_int(t) || tt.is_ptr(t))
            {
                push_err(
                    bag,
                    "E-SSA-TYPE",
                    format!(
                        "func `{}`: ICmp requires matching int/ptr operands and i1 result",
                        func.name
                    ),
                    "compare matching integer or pointer types",
                );
            }
        }
        Inst::FCmp { lhs, rhs, .. } => {
            if res != SsaTypeTable::I1
                || val_ty(func, *lhs) != val_ty(func, *rhs)
                || !val_ty(func, *lhs).is_some_and(|t| tt.is_float(t))
            {
                push_err(
                    bag,
                    "E-SSA-TYPE",
                    format!(
                        "func `{}`: FCmp requires matching float operands and i1 result",
                        func.name
                    ),
                    "compare matching float types",
                );
            }
        }
        Inst::Select {
            cond,
            then_val,
            else_val,
        } => {
            if val_ty(func, *cond) != Some(SsaTypeTable::I1)
                || val_ty(func, *then_val) != Some(res)
                || val_ty(func, *else_val) != Some(res)
            {
                push_err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{}`: Select type mismatch", func.name),
                    "use i1 cond and matching branch value types",
                );
            }
        }
        Inst::Trunc { val, to } => check_int_cast(tt, func, *val, *to, res, true, bag),
        Inst::ZExt { val, to } | Inst::SExt { val, to } => {
            check_int_cast(tt, func, *val, *to, res, false, bag);
        }
        Inst::FpCast { op, val, to } => {
            let src = val_ty(func, *val);
            let ok = *to == res
                && match op {
                    FpCastOp::FpTrunc | FpCastOp::FpExt => {
                        src.is_some_and(|s| tt.is_float(s)) && tt.is_float(*to)
                    }
                    FpCastOp::SIToFp | FpCastOp::UIToFp => {
                        src.is_some_and(|s| tt.is_int(s)) && tt.is_float(*to)
                    }
                    FpCastOp::FpToSI | FpCastOp::FpToUI => {
                        src.is_some_and(|s| tt.is_float(s)) && tt.is_int(*to)
                    }
                };
            if !ok {
                push_err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{}`: FpCast {op:?} type mismatch", func.name),
                    "match source and target scalar classes",
                );
            }
        }
        Inst::BitCast { val, to } => {
            if *to != res || val_ty(func, *val).is_none() {
                push_err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{}`: BitCast type mismatch", func.name),
                    "match BitCast.to and result_ty",
                );
            }
        }
        Inst::PtrToInt { val, to } => {
            if *to != res || val_ty(func, *val) != Some(SsaTypeTable::PTR) || !tt.is_int(*to) {
                push_err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{}`: PtrToInt requires Ptr -> Int", func.name),
                    "cast from Ptr to an integer type",
                );
            }
        }
        Inst::IntToPtr { val, to } => {
            if *to != res || !val_ty(func, *val).is_some_and(|s| tt.is_int(s)) || !tt.is_ptr(*to) {
                push_err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{}`: IntToPtr requires Int -> Ptr", func.name),
                    "cast from integer to Ptr",
                );
            }
        }
        Inst::Alloca { ty, .. } => {
            if !tt.is_ptr(res) || !valid_non_void(tt, *ty) {
                push_err(
                    bag,
                    "E-SSA-TYPE",
                    format!(
                        "func `{}`: Alloca requires non-void type and Ptr result",
                        func.name
                    ),
                    "allocate a sized non-void type",
                );
            }
        }
        Inst::Load { ptr, ty, .. } => {
            if val_ty(func, *ptr) != Some(SsaTypeTable::PTR)
                || *ty != res
                || !valid_non_void(tt, *ty)
            {
                push_err(
                    bag,
                    "E-SSA-TYPE",
                    format!(
                        "func `{}`: Load requires Ptr address and matching non-void type",
                        func.name
                    ),
                    "load a sized type from Ptr",
                );
            }
        }
        Inst::Store { ptr, val, .. } => {
            if res != SsaTypeTable::VOID
                || val_ty(func, *ptr) != Some(SsaTypeTable::PTR)
                || !val_ty(func, *val).is_some_and(|t| valid_non_void(tt, t))
            {
                push_err(
                    bag,
                    "E-SSA-TYPE",
                    format!(
                        "func `{}`: Store requires Ptr, non-void value, and Void result",
                        func.name
                    ),
                    "store a sized value into Ptr",
                );
            }
        }
        Inst::AtomicRmw { ptr, val, .. } => {
            if val_ty(func, *ptr) != Some(SsaTypeTable::PTR)
                || val_ty(func, *val) != Some(res)
                || !tt.is_int(res)
            {
                push_err(
                    bag,
                    "E-SSA-TYPE",
                    format!(
                        "func `{}`: AtomicRmw requires Ptr and matching integer type",
                        func.name
                    ),
                    "use integer operands for AtomicRmw",
                );
            }
        }
        Inst::CmpXchg {
            ptr,
            expected,
            new_val,
            ..
        } => {
            let exp_ty = val_ty(func, *expected);
            let pair_ok = matches!(
                tt.get(res),
                Some(SsaType::Struct { fields, .. })
                    if fields.len() == 2 && Some(fields[0]) == exp_ty && fields[1] == SsaTypeTable::I1
            );
            if val_ty(func, *ptr) != Some(SsaTypeTable::PTR)
                || exp_ty != val_ty(func, *new_val)
                || !exp_ty.is_some_and(|t| tt.is_int(t) || tt.is_ptr(t))
                || !pair_ok
            {
                push_err(
                    bag,
                    "E-SSA-TYPE",
                    format!(
                        "func `{}`: CmpXchg requires Struct {{ T, i1 }} result matching expected/new_val",
                        func.name
                    ),
                    "return Struct { expected_ty, i1 }",
                );
            }
        }
        Inst::Fence { .. } => {
            if res != SsaTypeTable::VOID {
                push_err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{}`: Fence requires Void result", func.name),
                    "set Fence result_ty to VOID",
                );
            }
        }
        Inst::Gep {
            base,
            base_ty,
            indices,
        } => {
            if val_ty(func, *base) != Some(SsaTypeTable::PTR)
                || !tt.is_ptr(res)
                || !valid_non_void(tt, *base_ty)
            {
                push_err(
                    bag,
                    "E-SSA-GEP",
                    format!(
                        "func `{}`: Gep requires Ptr base/result and valid base_ty",
                        func.name
                    ),
                    "pass Ptr and sized base_ty to Gep",
                );
            } else {
                verify_gep_indices(tt, func, *base_ty, indices, bag);
            }
        }
        Inst::ExtractValue {
            agg,
            agg_ty,
            indices,
        } => {
            if val_ty(func, *agg) != Some(*agg_ty)
                || resolve_agg_indices(tt, *agg_ty, indices) != Some(res)
            {
                push_err(
                    bag,
                    "E-SSA-TYPE",
                    format!(
                        "func `{}`: ExtractValue path or result type mismatch",
                        func.name
                    ),
                    "ensure aggregate indices match result_ty",
                );
            }
        }
        Inst::InsertValue {
            agg,
            agg_ty,
            val,
            indices,
        } => {
            if val_ty(func, *agg) != Some(*agg_ty)
                || *agg_ty != res
                || resolve_agg_indices(tt, *agg_ty, indices) != val_ty(func, *val)
            {
                push_err(
                    bag,
                    "E-SSA-TYPE",
                    format!(
                        "func `{}`: InsertValue path or value type mismatch",
                        func.name
                    ),
                    "ensure inserted value matches indexed field type",
                );
            }
        }
        Inst::Memcpy { dst, src, len, .. } => {
            if res != SsaTypeTable::VOID
                || val_ty(func, *dst) != Some(SsaTypeTable::PTR)
                || val_ty(func, *src) != Some(SsaTypeTable::PTR)
                || !val_ty(func, *len).is_some_and(|t| tt.is_int(t))
            {
                push_err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{}`: Memcpy signature mismatch", func.name),
                    "pass (Ptr, Ptr, Int) returning Void",
                );
            }
        }
        Inst::Memset { dst, val, len, .. } => {
            if res != SsaTypeTable::VOID
                || val_ty(func, *dst) != Some(SsaTypeTable::PTR)
                || val_ty(func, *val) != Some(SsaTypeTable::I8)
                || !val_ty(func, *len).is_some_and(|t| tt.is_int(t))
            {
                push_err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{}`: Memset signature mismatch", func.name),
                    "pass (Ptr, I8, Int) returning Void",
                );
            }
        }
        Inst::Call { callee, args } => {
            let Some(target_fn) = data.functions.get(callee.0) else {
                push_err(
                    bag,
                    "E-SSA-CALL",
                    format!(
                        "func `{}`: Call target f{} out of bounds",
                        func.name, callee.0
                    ),
                    "reference a valid FuncId",
                );
                return;
            };
            let params: Vec<_> = target_fn.params.iter().map(|p| p.ty).collect();
            verify_call_sig(
                func,
                &params,
                target_fn.ret_ty,
                target_fn.variadic,
                args,
                res,
                bag,
            );
        }
        Inst::CallIndirect { callee, sig, args } => {
            if val_ty(func, *callee) != Some(SsaTypeTable::PTR) {
                push_err(
                    bag,
                    "E-SSA-CALL",
                    format!("func `{}`: CallIndirect callee must be Ptr", func.name),
                    "pass a function pointer",
                );
            }
            let Some(SsaType::Func {
                params,
                ret,
                variadic,
            }) = tt.get(*sig)
            else {
                push_err(
                    bag,
                    "E-SSA-CALL",
                    format!(
                        "func `{}`: CallIndirect sig must be SsaType::Func",
                        func.name
                    ),
                    "intern a Func signature type",
                );
                return;
            };
            verify_call_sig(func, params, *ret, *variadic, args, res, bag);
        }
        Inst::Phi { .. } => {}
        Inst::InlineAsm(asm) => verify_inline_asm(tt, func, asm, "InlineAsm", bag),
    }
}

fn check_int_cast(
    tt: &SsaTypeTable,
    func: &SsaFunction,
    val: ValueId,
    to: crate::ssa::arena::TypeId,
    res: crate::ssa::arena::TypeId,
    narrow: bool,
    bag: &mut DiagnosticBag,
) {
    let ok = match (
        val_ty(func, val).and_then(|t| tt.int_bits(t)),
        tt.int_bits(to),
    ) {
        (Some(src), Some(dst)) if to == res => {
            if narrow {
                dst < src
            } else {
                dst > src
            }
        }
        _ => false,
    };
    if !ok {
        let op = if narrow { "Trunc" } else { "Ext" };
        push_err(
            bag,
            "E-SSA-TYPE",
            format!("func `{}`: invalid integer {op}", func.name),
            "ensure valid integer bit-width relationship",
        );
    }
}

fn verify_gep_indices(
    tt: &SsaTypeTable,
    func: &SsaFunction,
    base_ty: crate::ssa::arena::TypeId,
    indices: &[GepIndex],
    bag: &mut DiagnosticBag,
) {
    let mut cur = base_ty;
    for (i, idx) in indices.iter().enumerate() {
        match idx {
            GepIndex::Elem(v) => {
                if !val_ty(func, *v).is_some_and(|t| tt.is_int(t)) {
                    push_err(
                        bag,
                        "E-SSA-GEP",
                        format!("func `{}`: Gep Elem index {i} must be integer", func.name),
                        "use an integer index value",
                    );
                }
                if let Some(SsaType::Array { elem, .. }) = tt.get(cur) {
                    cur = *elem;
                }
            }
            GepIndex::Field(field_idx) => match tt.get(cur) {
                Some(SsaType::Struct { fields, .. }) => {
                    if let Some(&f_ty) = fields.get(*field_idx as usize) {
                        cur = f_ty;
                    } else {
                        push_err(
                            bag,
                            "E-SSA-GEP",
                            format!("func `{}`: Gep field {field_idx} out of bounds", func.name),
                            "use a valid struct field index",
                        );
                    }
                }
                _ => push_err(
                    bag,
                    "E-SSA-GEP",
                    format!("func `{}`: Gep Field on non-struct type", func.name),
                    "index structs with Field and arrays/pointers with Elem",
                ),
            },
        }
    }
}

fn resolve_agg_indices(
    tt: &SsaTypeTable,
    mut cur: crate::ssa::arena::TypeId,
    indices: &[u32],
) -> Option<crate::ssa::arena::TypeId> {
    if indices.is_empty() {
        return None;
    }
    for &idx in indices {
        cur = match tt.get(cur)? {
            SsaType::Struct { fields, .. } => *fields.get(idx as usize)?,
            SsaType::Array { elem, len } if (idx as u64) < *len => *elem,
            _ => return None,
        };
    }
    Some(cur)
}

fn verify_call_sig(
    func: &SsaFunction,
    params: &[crate::ssa::arena::TypeId],
    ret: crate::ssa::arena::TypeId,
    variadic: bool,
    args: &[ValueId],
    res: crate::ssa::arena::TypeId,
    bag: &mut DiagnosticBag,
) {
    let arity_ok = if variadic {
        args.len() >= params.len()
    } else {
        args.len() == params.len()
    };
    if !arity_ok || res != ret {
        push_err(
            bag,
            "E-SSA-CALL",
            format!("func `{}`: call arity or return type mismatch", func.name),
            "match call arguments and return type to callee signature",
        );
        return;
    }
    for (i, (&arg, &expected)) in args.iter().zip(params).enumerate() {
        if val_ty(func, arg) != Some(expected) {
            push_err(
                bag,
                "E-SSA-CALL",
                format!("func `{}`: call arg {i} type mismatch", func.name),
                "match argument types to callee parameters",
            );
        }
    }
}

fn verify_term_types(
    data: &SsaModuleData,
    func: &SsaFunction,
    bb: BlockId,
    term: &Term,
    bag: &mut DiagnosticBag,
) {
    let tt = &data.types;
    match term {
        Term::Br(_) | Term::Unreachable | Term::Trap(_) => {}
        Term::CondBr { cond, .. } => {
            if val_ty(func, *cond) != Some(SsaTypeTable::I1) {
                push_err(
                    bag,
                    "E-SSA-TYPE",
                    format!(
                        "func `{}` b{}: CondBr condition must be i1",
                        func.name, bb.0
                    ),
                    "use an i1 condition value",
                );
            }
        }
        Term::Switch { scrutinee, .. } => {
            if !val_ty(func, *scrutinee).is_some_and(|t| tt.is_int(t)) {
                push_err(
                    bag,
                    "E-SSA-TYPE",
                    format!(
                        "func `{}` b{}: Switch scrutinee must be integer",
                        func.name, bb.0
                    ),
                    "use an integer scrutinee",
                );
            }
        }
        Term::CallBr { asm, .. } => {
            verify_inline_asm(tt, func, asm, &format!("b{} CallBr", bb.0), bag);
        }
        Term::Ret(val) => match val {
            None if func.ret_ty == SsaTypeTable::VOID => {}
            Some(v) if val_ty(func, *v) == Some(func.ret_ty) => {}
            _ => push_err(
                bag,
                "E-SSA-RET",
                format!(
                    "func `{}` b{}: return value does not match function return type",
                    func.name, bb.0
                ),
                "return a value matching func.ret_ty",
            ),
        },
    }
}

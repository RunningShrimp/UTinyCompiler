//! SSA IR v3 CFG construction, Cooper-Harvey-Kennedy dominators, and full verifier.

use std::collections::{BTreeMap, BTreeSet};

use utiny_abi::TargetSpec;
use utiny_base::diagnostic::Diagnostic;
use utiny_base::diagnostic_bag::DiagnosticBag;

use crate::ssa::arena::{BlockId, SymbolRef, TypeId, ValueId};
use crate::ssa::inst::{
    AtomicOrdering, FpCastOp, GepIndex, InlineAsmPayload, Inst, InstNode, Linkage, Term, UnaryOp,
    VaOp,
};
use crate::ssa::module::{
    GlobalData, GlobalInit, SsaFunction, SsaModule, SsaModuleData, SymbolVisibility, Unverified,
    ValueDef, ValueKind, Verified,
};
use crate::ssa::types::{FloatKind, SsaType, SsaTypeTable};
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
            let mut refs = BlockRefCollector(Vec::new());
            walk_term(&mut refs, &block.term);
            for target in refs.0 {
                if (target.0 as usize) < count {
                    successors[raw as usize].push(target);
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
            let mut stack = vec![(entry.0 as usize, 0_usize)];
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
        let mut idom = vec![None; count];
        if !rpo.is_empty() {
            idom[entry.0 as usize] = Some(entry);
            let mut changed = true;
            while changed {
                changed = false;
                for &bb in rpo.iter().skip(1) {
                    let mut new_idom = None;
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
        if ai >= self.reachable.len()
            || bi >= self.reachable.len()
            || !self.reachable[ai]
            || !self.reachable[bi]
        {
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
        if !fn_names.insert(func.name.clone()) {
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

fn verify_abi_layouts(data: &SsaModuleData, target: &TargetSpec, bag: &mut DiagnosticBag) {
    for (&tid, layout) in &data.abi_layouts {
        if data.types.get(tid).is_none() {
            err(
                bag,
                "E-SSA-TYPE",
                format!("abi_layouts references unknown type t{}", tid.0),
                "only attach ABI layouts to interned TypeId entries in data.types",
            );
            continue;
        }
        if layout.align == 0 || !layout.align.is_power_of_two() {
            err(
                bag,
                "E-SSA-TYPE",
                format!(
                    "abi_layouts entry for t{} has invalid alignment {}",
                    tid.0, layout.align
                ),
                "set TypeLayout::align to a positive power of two",
            );
        }
        if let Some(sz) = data.types.size_of(target, tid) {
            if sz != layout.size {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!(
                        "abi_layouts entry for t{} has size {} but SSA type size is {sz}",
                        tid.0, layout.size
                    ),
                    "keep TypeLayout::size synchronized with the backing SSA type byte size",
                );
            }
        }
        for (fidx, field) in layout.fields.iter().enumerate() {
            if field.size == 0 {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!(
                        "abi_layouts entry for t{} field {fidx} has zero size",
                        tid.0
                    ),
                    "set FieldLayout::size to a positive byte count",
                );
            } else if field
                .offset
                .checked_add(field.size)
                .is_none_or(|end| end > layout.size)
            {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!(
                        "abi_layouts entry for t{} field {fidx} (offset {}, size {}) exceeds layout size {}",
                        tid.0, field.offset, field.size, layout.size
                    ),
                    "ensure every FieldLayout fits within TypeLayout::size without overflow",
                );
            }
        }
    }
}

fn verify_symbol_visibilities(data: &SsaModuleData, bag: &mut DiagnosticBag) {
    let mut seen = BTreeSet::new();
    for &(sym, vis) in &data.symbol_visibilities {
        if !seen.insert(sym) {
            err(
                bag,
                "E-SSA-VISIBILITY",
                format!("duplicate symbol_visibilities entry for {sym:?}"),
                "store at most one SymbolVisibility entry per SymbolRef",
            );
        }
        match sym {
            SymbolRef::Global(gid) => match data.globals.get(gid.0) {
                Some(g) => {
                    if vis != SymbolVisibility::Default && g.linkage == Linkage::Internal {
                        err(
                            bag,
                            "E-SSA-VISIBILITY",
                            format!(
                                "internal global `{}` cannot have non-default visibility {vis:?}",
                                g.name
                            ),
                            "keep SymbolVisibility::Default for Linkage::Internal globals",
                        );
                    }
                }
                None => err(
                    bag,
                    "E-SSA-VISIBILITY",
                    format!(
                        "symbol_visibilities references out-of-bounds global g{}",
                        gid.0
                    ),
                    "only record visibility for valid GlobalId entries",
                ),
            },
            SymbolRef::Func(fid) => match data.functions.get(fid.0) {
                Some(f) => {
                    if vis != SymbolVisibility::Default && f.linkage == Linkage::Internal {
                        err(
                            bag,
                            "E-SSA-VISIBILITY",
                            format!(
                                "internal function `{}` cannot have non-default visibility {vis:?}",
                                f.name
                            ),
                            "keep SymbolVisibility::Default for Linkage::Internal functions",
                        );
                    }
                }
                None => err(
                    bag,
                    "E-SSA-VISIBILITY",
                    format!(
                        "symbol_visibilities references out-of-bounds function f{}",
                        fid.0
                    ),
                    "only record visibility for valid FuncId entries",
                ),
            },
        }
    }
    let alias_links: BTreeMap<&str, Linkage> = data
        .aliases
        .iter()
        .map(|a| (a.name.as_str(), a.linkage))
        .collect();
    for (name, &vis) in &data.alias_visibilities {
        match alias_links.get(name.as_str()) {
            Some(&linkage) => {
                if vis != SymbolVisibility::Default && linkage == Linkage::Internal {
                    err(
                        bag,
                        "E-SSA-VISIBILITY",
                        format!(
                            "internal alias `{name}` cannot have non-default visibility {vis:?}"
                        ),
                        "keep SymbolVisibility::Default for Linkage::Internal aliases",
                    );
                }
            }
            None => err(
                bag,
                "E-SSA-VISIBILITY",
                format!("alias_visibilities references missing alias `{name}`"),
                "only record visibility for aliases present in data.aliases",
            ),
        }
    }
}

fn verify_used_symbols(data: &SsaModuleData, bag: &mut DiagnosticBag) {
    for &sym in &data.used_symbols {
        match sym {
            SymbolRef::Global(gid) => {
                if data.globals.get(gid.0).is_none() {
                    err(
                        bag,
                        "E-SSA-GLOBAL",
                        format!("used_symbols references out-of-bounds global g{}", gid.0),
                        "only add valid GlobalId entries to used_symbols",
                    );
                }
            }
            SymbolRef::Func(fid) => {
                if data.functions.get(fid.0).is_none() {
                    err(
                        bag,
                        "E-SSA-GLOBAL",
                        format!("used_symbols references out-of-bounds function f{}", fid.0),
                        "only add valid FuncId entries to used_symbols",
                    );
                }
            }
        }
    }
}

fn verify_aliases(data: &SsaModuleData, bag: &mut DiagnosticBag) {
    let concrete_globals: BTreeSet<&str> = data
        .globals
        .iter()
        .filter(|(_, g)| !matches!(g.linkage, Linkage::ExternDecl | Linkage::ExternWeak))
        .map(|(_, g)| g.name.as_str())
        .collect();
    let concrete_funcs: BTreeSet<&str> = data
        .functions
        .iter()
        .filter(|(_, f)| !f.is_declaration)
        .map(|(_, f)| f.name.as_str())
        .collect();
    let mut seen_aliases: BTreeSet<&str> = BTreeSet::new();
    for alias in &data.aliases {
        if alias.name.is_empty() {
            err(
                bag,
                "E-SSA-ALIAS",
                "symbol alias name cannot be empty",
                "assign a non-empty symbol name to SymbolAlias",
            );
            continue;
        }
        if !seen_aliases.insert(alias.name.as_str()) {
            err(
                bag,
                "E-SSA-ALIAS",
                format!("duplicate symbol alias in module: {}", alias.name),
                "give every SymbolAlias a unique name",
            );
        }
        if concrete_globals.contains(alias.name.as_str())
            || concrete_funcs.contains(alias.name.as_str())
        {
            err(
                bag,
                "E-SSA-ALIAS",
                format!(
                    "symbol alias `{}` collides with a concrete definition",
                    alias.name
                ),
                "allow only declaration placeholders to share a name with an alias",
            );
        }
        if !matches!(
            alias.linkage,
            Linkage::External | Linkage::Weak | Linkage::Internal
        ) {
            err(
                bag,
                "E-SSA-ALIAS",
                format!(
                    "symbol alias `{}` has invalid linkage {:?}",
                    alias.name, alias.linkage
                ),
                "use External, Weak, or Internal linkage for SymbolAlias",
            );
        }
        let target_defined = match alias.target {
            SymbolRef::Func(fid) => data.functions.get(fid.0).is_some_and(|f| !f.is_declaration),
            SymbolRef::Global(gid) => data
                .globals
                .get(gid.0)
                .is_some_and(|g| !matches!(g.linkage, Linkage::ExternDecl | Linkage::ExternWeak)),
        };
        if !target_defined {
            err(
                bag,
                "E-SSA-ALIAS",
                format!(
                    "symbol alias `{}` targets an undefined or extern symbol {:?}",
                    alias.name, alias.target
                ),
                "point SymbolAlias::target to a concrete function or global definition in this module",
            );
        }
    }
}

fn verify_globals(data: &SsaModuleData, bag: &mut DiagnosticBag) {
    let mut names = BTreeSet::new();
    for (raw_gid, g) in data.globals.iter() {
        if !names.insert(g.name.clone()) {
            err(
                bag,
                "E-SSA-GLOBAL",
                format!("duplicate global symbol in module: {}", g.name),
                "give every global in a module a unique name",
            );
        }
        if !data.types.is_sized(g.ty) {
            err(
                bag,
                "E-SSA-GLOBAL",
                format!("global g{raw_gid} ({}) has unsized/invalid type", g.name),
                "use a sized non-void type in SsaTypeTable",
            );
            continue;
        }
        if !valid_align(g.align) {
            err(
                bag,
                "E-SSA-GLOBAL",
                format!(
                    "global `{}` alignment {} is not a power of two",
                    g.name, g.align
                ),
                "use 0 or a power-of-two byte alignment",
            );
        }
        let is_extern_init = matches!(g.init, GlobalInit::Extern);
        let is_extern_link = matches!(g.linkage, Linkage::ExternDecl | Linkage::ExternWeak);
        if is_extern_init != is_extern_link {
            err(
                bag,
                "E-SSA-GLOBAL",
                format!(
                    "global `{}` external linkage {:?} and GlobalInit::Extern mismatch",
                    g.name, g.linkage
                ),
                "pair Linkage::ExternDecl/ExternWeak exclusively with GlobalInit::Extern",
            );
        }
        verify_global_init(data, g, &g.init, g.ty, false, bag);
    }
}

fn verify_global_init(
    data: &SsaModuleData,
    g: &GlobalData,
    init: &GlobalInit,
    expected_ty: TypeId,
    in_aggregate: bool,
    bag: &mut DiagnosticBag,
) {
    match init {
        GlobalInit::ZeroInit => {}
        GlobalInit::Extern => {
            if in_aggregate {
                err(
                    bag,
                    "E-SSA-GLOBAL",
                    format!("global `{}`: GlobalInit::Extern inside aggregate", g.name),
                    "use a concrete initializer inside Aggregate",
                );
            }
        }
        GlobalInit::Bytes(bytes) => {
            let ok = matches!(
                data.types.get(expected_ty),
                Some(SsaType::Array { elem, len }) if *elem == SsaTypeTable::I8 && *len == bytes.len() as u64
            );
            if !ok {
                err(
                    bag,
                    "E-SSA-GLOBAL",
                    format!("global `{}`: Bytes length/type mismatch", g.name),
                    "type GlobalInit::Bytes as [N x i8] matching bytes.len()",
                );
            }
        }
        GlobalInit::Int { ty, value } => {
            let ok = if *ty == SsaTypeTable::PTR && expected_ty == SsaTypeTable::PTR {
                TargetSpec::from_triple(&data.target_triple)
                    .is_some_and(|t| int_fits(u16::from(t.pointer_width) * 8, *value))
            } else {
                let bits = data.types.int_bits(*ty);
                *ty == expected_ty && bits.is_some_and(|b| int_fits(b, *value))
            };
            if !ok {
                err(
                    bag,
                    "E-SSA-GLOBAL",
                    format!(
                        "global `{}`: integer initializer type or width mismatch",
                        g.name
                    ),
                    "match GlobalInit::Int.ty and value width",
                );
            }
        }
        GlobalInit::Float { ty, .. } => {
            if *ty != expected_ty || !data.types.is_float(*ty) {
                err(
                    bag,
                    "E-SSA-GLOBAL",
                    format!("global `{}`: float initializer type mismatch", g.name),
                    "match GlobalInit::Float.ty to field type",
                );
            }
        }
        GlobalInit::SymbolAddr(sym) | GlobalInit::SymbolOffset { sym, .. } => {
            let valid = match sym {
                SymbolRef::Func(fid) => data.functions.get(fid.0).is_some(),
                SymbolRef::Global(gid) => data.globals.get(gid.0).is_some(),
            };
            let ty_ok = data.types.is_ptr(expected_ty)
                || TargetSpec::from_triple(&data.target_triple).is_some_and(|t| {
                    data.types.int_bits(expected_ty) == Some(u16::from(t.pointer_width) * 8)
                });
            if !ty_ok || !valid {
                err(
                    bag,
                    "E-SSA-GLOBAL",
                    format!(
                        "global `{}`: invalid SymbolAddr/SymbolOffset initializer or type",
                        g.name
                    ),
                    "use Ptr or pointer-width integer type and an in-bounds symbol",
                );
            }
        }
        GlobalInit::Aggregate(items) => match data.types.get(expected_ty) {
            Some(SsaType::Array { elem, len }) => {
                if items.len() as u64 != *len {
                    err(
                        bag,
                        "E-SSA-GLOBAL",
                        format!("global `{}`: array initializer length mismatch", g.name),
                        "supply one initializer per array element",
                    );
                }
                for item in items {
                    verify_global_init(data, g, item, *elem, true, bag);
                }
            }
            Some(SsaType::Struct { fields, .. }) => {
                if items.len() != fields.len() {
                    err(
                        bag,
                        "E-SSA-GLOBAL",
                        format!("global `{}`: struct initializer field mismatch", g.name),
                        "supply one initializer per struct field",
                    );
                }
                for (item, &f_ty) in items.iter().zip(fields) {
                    verify_global_init(data, g, item, f_ty, true, bag);
                }
            }
            _ => err(
                bag,
                "E-SSA-GLOBAL",
                format!("global `{}`: Aggregate on non-aggregate type", g.name),
                "use Array or Struct for Aggregate",
            ),
        },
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
    let mut seen_defs = BTreeMap::new();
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
    for (raw_bb, block) in func.blocks.iter() {
        let bb = BlockId(raw_bb);
        let mut bb_refs = BlockRefCollector(Vec::new());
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
        for t in bb_refs.0 {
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
                    check_dom_inst(func, &cfg, u, bb, idx as u32, bag);
                }
                verify_inst_types(data, target, func, node, bag);
            }
        }
        let mut term_uses = ValueRefCollector(Vec::new());
        walk_term(&mut term_uses, &block.term);
        for u in term_uses.0 {
            check_dom_inst(func, &cfg, u, bb, block.insts.len() as u32, bag);
        }
        verify_term_types(data, func, bb, &block.term, bag);
    }
}

fn check_value_def(
    func: &SsaFunction,
    val: ValueId,
    ty: TypeId,
    expected: ValueKind,
    seen: &mut BTreeMap<ValueId, ValueKind>,
    bag: &mut DiagnosticBag,
) {
    if seen.insert(val, expected).is_some() {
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

fn check_no_orphan_defs(
    func: &SsaFunction,
    seen: &BTreeMap<ValueId, ValueKind>,
    bag: &mut DiagnosticBag,
) {
    for (raw, _) in func.values.iter() {
        if !seen.contains_key(&ValueId(raw)) {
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

fn verify_inline_asm(
    tt: &SsaTypeTable,
    func: &SsaFunction,
    asm: &InlineAsmPayload,
    ctx: &str,
    bag: &mut DiagnosticBag,
) {
    if asm.template.trim().is_empty() {
        err(
            bag,
            "E-SSA-ASM",
            format!("func `{}` {ctx}: empty inline asm template", func.name),
            "provide a non-empty asm template",
        );
    }
    if asm.args.len() != asm.arg_types.len() {
        err(
            bag,
            "E-SSA-ASM-TYPE",
            format!(
                "func `{}` {ctx}: asm args/arg_types length mismatch",
                func.name
            ),
            "match arg_types length to args",
        );
        return;
    }
    for (i, (&arg, &declared)) in asm.args.iter().zip(&asm.arg_types).enumerate() {
        if !tt.is_sized(declared) || val_ty(func, arg) != Some(declared) {
            err(
                bag,
                "E-SSA-ASM-TYPE",
                format!("func `{}` {ctx}: asm arg {i} type mismatch", func.name),
                "match arg_types[i] to sized operand type",
            );
        }
    }
    if !asm.arg_elem_types.is_empty() {
        if asm.arg_elem_types.len() != asm.args.len() {
            err(
                bag,
                "E-SSA-ASM-TYPE",
                format!(
                    "func `{}` {ctx}: asm args/arg_elem_types length mismatch",
                    func.name
                ),
                "match arg_elem_types length to args or leave empty",
            );
        } else {
            for (i, (&declared, &elem_opt)) in
                asm.arg_types.iter().zip(&asm.arg_elem_types).enumerate()
            {
                if let Some(elem_ty) = elem_opt {
                    if declared != SsaTypeTable::PTR || !tt.is_sized(elem_ty) {
                        err(
                            bag,
                            "E-SSA-ASM-TYPE",
                            format!(
                                "func `{}` {ctx}: asm arg {i} elementtype requires ptr and sized type",
                                func.name
                            ),
                            "set elementtype only on sized indirect ptr operands",
                        );
                    }
                }
            }
        }
    }
}

fn verify_inst_types(
    data: &SsaModuleData,
    target: &TargetSpec,
    func: &SsaFunction,
    node: &InstNode,
    bag: &mut DiagnosticBag,
) {
    let tt = &data.types;
    let res = node.result_ty;
    let n = &func.name;
    match &node.inst {
        Inst::ConstInt { ty, value } => {
            if *ty != res || !tt.int_bits(*ty).is_some_and(|b| int_fits(b, *value)) {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: ConstInt type or range mismatch"),
                    "match ConstInt.ty, width, and result_ty",
                );
            }
        }
        Inst::ConstFloat { ty, .. } => {
            if *ty != res || !tt.is_float(*ty) {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: ConstFloat type mismatch"),
                    "match ConstFloat.ty and result_ty",
                );
            }
        }
        Inst::ConstNull => {
            if !tt.is_ptr(res) {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: ConstNull requires Ptr"),
                    "set result_ty to PTR",
                );
            }
        }
        Inst::ConstAddr { sym } => {
            let exists = match sym {
                SymbolRef::Func(fid) => data.functions.get(fid.0).is_some(),
                SymbolRef::Global(gid) => data.globals.get(gid.0).is_some(),
            };
            if !tt.is_ptr(res) || !exists {
                err(
                    bag,
                    "E-SSA-CALL",
                    format!("func `{n}`: ConstAddr invalid symbol or non-Ptr"),
                    "use PTR and existing symbol",
                );
            }
        }
        Inst::BinOp { op, lhs, rhs } => {
            let kind_ok = if op.is_float() {
                tt.is_float(res)
            } else {
                tt.is_int(res)
            };
            if !kind_ok || val_ty(func, *lhs) != Some(res) || val_ty(func, *rhs) != Some(res) {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: BinOp {op:?} type mismatch"),
                    "match lhs, rhs, and result_ty",
                );
            }
        }
        Inst::UnaryOp { op, operand } => {
            let kind_ok = match op {
                UnaryOp::FNeg => tt.is_float(res),
                UnaryOp::BitNot => tt.is_int(res),
            };
            if !kind_ok || val_ty(func, *operand) != Some(res) {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: UnaryOp {op:?} type mismatch"),
                    "match operand and result_ty",
                );
            }
        }
        Inst::ICmp { lhs, rhs, .. } => {
            if res != SsaTypeTable::I1
                || val_ty(func, *lhs) != val_ty(func, *rhs)
                || !val_ty(func, *lhs).is_some_and(|t| tt.is_int(t) || tt.is_ptr(t))
            {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: ICmp type mismatch"),
                    "compare matching int/ptr types into i1",
                );
            }
        }
        Inst::FCmp { lhs, rhs, .. } => {
            if res != SsaTypeTable::I1
                || val_ty(func, *lhs) != val_ty(func, *rhs)
                || !val_ty(func, *lhs).is_some_and(|t| tt.is_float(t))
            {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: FCmp type mismatch"),
                    "compare matching float types into i1",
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
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: Select type mismatch"),
                    "use i1 cond and matching branch types",
                );
            }
        }
        Inst::Trunc { val, to } => check_int_cast(tt, func, *val, *to, res, true, bag),
        Inst::ZExt { val, to } | Inst::SExt { val, to } => {
            check_int_cast(tt, func, *val, *to, res, false, bag)
        }
        Inst::FpCast { op, val, to } => {
            let src = val_ty(func, *val);
            let ok = *to == res
                && match op {
                    FpCastOp::FpTrunc => {
                        match (src.and_then(|s| tt.float_bits(s)), tt.float_bits(*to)) {
                            (Some(sb), Some(db)) => sb > db,
                            _ => false,
                        }
                    }
                    FpCastOp::FpExt => {
                        match (src.and_then(|s| tt.float_bits(s)), tt.float_bits(*to)) {
                            (Some(sb), Some(db)) => sb < db,
                            _ => false,
                        }
                    }
                    FpCastOp::SIToFp | FpCastOp::UIToFp => {
                        src.is_some_and(|s| tt.is_int(s)) && tt.is_float(*to)
                    }
                    FpCastOp::FpToSI | FpCastOp::FpToUI => {
                        src.is_some_and(|s| tt.is_float(s)) && tt.is_int(*to)
                    }
                };
            if !ok {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: FpCast {op:?} type mismatch"),
                    "match float/int classes",
                );
            }
        }
        Inst::BitCast { val, to } => {
            let src = val_ty(func, *val);
            let same_sz = src.is_some_and(|s| {
                let sz_eq = tt.is_sized(s)
                    && tt.is_sized(*to)
                    && tt.size_of(target, s).is_some()
                    && tt.size_of(target, s) == tt.size_of(target, *to);
                let bits_ok = match (
                    scalar_bit_width(tt, target, s),
                    scalar_bit_width(tt, target, *to),
                ) {
                    (Some(a), Some(b)) => a == b,
                    _ => true,
                };
                sz_eq && bits_ok
            });
            if *to != res || !same_sz {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!(
                        "func `{n}`: BitCast requires equal-sized non-void types with matching scalar bit widths"
                    ),
                    "cast only between equal-sized types with identical scalar bit widths",
                );
            }
        }
        Inst::PtrToInt { val, to } => {
            if *to != res || val_ty(func, *val) != Some(SsaTypeTable::PTR) || !tt.is_int(*to) {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: PtrToInt requires Ptr -> Int"),
                    "cast Ptr to integer",
                );
            }
        }
        Inst::IntToPtr { val, to } => {
            if *to != res || !val_ty(func, *val).is_some_and(|s| tt.is_int(s)) || !tt.is_ptr(*to) {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: IntToPtr requires Int -> Ptr"),
                    "cast integer to Ptr",
                );
            }
        }
        Inst::Alloca { ty, align, count } => {
            let count_ok = match count {
                None => true,
                Some(c) => val_ty(func, *c).is_some_and(|t| tt.is_int(t)),
            };
            if !tt.is_ptr(res) || !tt.is_sized(*ty) || !valid_align(*align) || !count_ok {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!(
                        "func `{n}`: Alloca requires sized type, Ptr result, power-of-two align, and optional integer count"
                    ),
                    "allocate sized type with valid align and optional integer count",
                );
            }
        }
        Inst::Load {
            ptr,
            ty,
            align,
            atomic,
            ..
        } => {
            let ord_ok = !matches!(
                atomic,
                Some(AtomicOrdering::Release | AtomicOrdering::AcqRel)
            );
            if val_ty(func, *ptr) != Some(SsaTypeTable::PTR)
                || *ty != res
                || !tt.is_sized(*ty)
                || !valid_align(*align)
                || !ord_ok
            {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: Load invalid type, align, or atomic ordering"),
                    "use Ptr, sized ty, power-of-two align, and load ordering",
                );
            }
        }
        Inst::Store {
            ptr,
            val,
            align,
            atomic,
            ..
        } => {
            let ord_ok = !matches!(
                atomic,
                Some(AtomicOrdering::Acquire | AtomicOrdering::AcqRel)
            );
            if res != SsaTypeTable::VOID
                || val_ty(func, *ptr) != Some(SsaTypeTable::PTR)
                || !val_ty(func, *val).is_some_and(|t| tt.is_sized(t))
                || !valid_align(*align)
                || !ord_ok
            {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: Store invalid type, align, or atomic ordering"),
                    "use Ptr, sized val, Void result, power-of-two align, and store ordering",
                );
            }
        }
        Inst::AtomicRmw { ptr, val, .. } => {
            if val_ty(func, *ptr) != Some(SsaTypeTable::PTR)
                || val_ty(func, *val) != Some(res)
                || !tt.is_int(res)
            {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: AtomicRmw type mismatch"),
                    "use Ptr and matching integer operands",
                );
            }
        }
        Inst::CmpXchg {
            ptr,
            expected,
            new_val,
            success,
            failure,
        } => {
            let exp_ty = val_ty(func, *expected);
            let pair_ok = matches!(tt.get(res), Some(SsaType::Struct { fields, .. }) if fields.len() == 2 && Some(fields[0]) == exp_ty && fields[1] == SsaTypeTable::I1);
            let ord_ok = !matches!(failure, AtomicOrdering::Release | AtomicOrdering::AcqRel)
                && !matches!(
                    (*success, *failure),
                    (
                        AtomicOrdering::Relaxed | AtomicOrdering::Release,
                        AtomicOrdering::Acquire | AtomicOrdering::SeqCst
                    ) | (
                        AtomicOrdering::Acquire | AtomicOrdering::AcqRel,
                        AtomicOrdering::SeqCst
                    )
                );
            if val_ty(func, *ptr) != Some(SsaTypeTable::PTR)
                || exp_ty != val_ty(func, *new_val)
                || !exp_ty.is_some_and(|t| tt.is_int(t) || tt.is_ptr(t))
                || !pair_ok
                || !ord_ok
            {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: CmpXchg invalid result struct or atomic ordering"),
                    "return Struct { T, i1 } with valid success/failure ordering",
                );
            }
        }
        Inst::Fence { ordering } => {
            if res != SsaTypeTable::VOID {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: Fence requires Void result"),
                    "set Fence result_ty to VOID",
                );
            }
            if *ordering == AtomicOrdering::Relaxed {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: Fence ordering cannot be Relaxed"),
                    "use Acquire, Release, AcqRel, or SeqCst",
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
                || !tt.is_sized(*base_ty)
                || indices.is_empty()
            {
                err(
                    bag,
                    "E-SSA-GEP",
                    format!("func `{n}`: Gep requires Ptr, sized base_ty, and non-empty indices"),
                    "provide Ptr base and >=1 Gep index",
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
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: ExtractValue path or type mismatch"),
                    "match aggregate indices to result_ty",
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
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: InsertValue path or type mismatch"),
                    "match inserted value to indexed field",
                );
            }
        }
        Inst::Memcpy { dst, src, len, .. } => {
            if res != SsaTypeTable::VOID
                || val_ty(func, *dst) != Some(SsaTypeTable::PTR)
                || val_ty(func, *src) != Some(SsaTypeTable::PTR)
                || !val_ty(func, *len).is_some_and(|t| tt.is_int(t))
            {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: Memcpy signature mismatch"),
                    "pass (Ptr, Ptr, Int) -> Void",
                );
            }
        }
        Inst::Memset { dst, val, len, .. } => {
            if res != SsaTypeTable::VOID
                || val_ty(func, *dst) != Some(SsaTypeTable::PTR)
                || val_ty(func, *val) != Some(SsaTypeTable::I8)
                || !val_ty(func, *len).is_some_and(|t| tt.is_int(t))
            {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: Memset signature mismatch"),
                    "pass (Ptr, I8, Int) -> Void",
                );
            }
        }
        Inst::Call { callee, args } => {
            let Some(target_fn) = data.functions.get(callee.0) else {
                err(
                    bag,
                    "E-SSA-CALL",
                    format!("func `{n}`: Call target f{} out of bounds", callee.0),
                    "reference a valid FuncId",
                );
                return;
            };
            let params: Vec<_> = target_fn.params.iter().map(|p| p.ty).collect();
            verify_call_sig(
                tt,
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
                err(
                    bag,
                    "E-SSA-CALL",
                    format!("func `{n}`: CallIndirect callee must be Ptr"),
                    "pass a function pointer",
                );
            }
            let Some(SsaType::Func {
                params,
                ret,
                variadic,
            }) = tt.get(*sig)
            else {
                err(
                    bag,
                    "E-SSA-CALL",
                    format!("func `{n}`: CallIndirect sig must be Func"),
                    "intern an SsaType::Func",
                );
                return;
            };
            verify_call_sig(tt, func, params, *ret, *variadic, args, res, bag);
        }
        Inst::Phi { .. } => {}
        Inst::VaCtl { op, ap, src } => {
            let src_ok = match op {
                VaOp::Start | VaOp::End => src.is_none(),
                VaOp::Copy => src.is_some_and(|s| val_ty(func, s) == Some(SsaTypeTable::PTR)),
            };
            if res != SsaTypeTable::VOID || val_ty(func, *ap) != Some(SsaTypeTable::PTR) || !src_ok
            {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: VaCtl {op:?} invalid operands or result type"),
                    "use Void result, Ptr ap, src=None for Start/End, and Ptr src for Copy",
                );
            }
        }
        Inst::VaArg { ap, ty } => {
            if val_ty(func, *ap) != Some(SsaTypeTable::PTR) || *ty != res || !tt.is_sized(*ty) {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{n}`: VaArg invalid ap or result type"),
                    "pass Ptr ap and match result_ty to a sized non-void type",
                );
            }
        }
        Inst::InlineAsm(asm) => verify_inline_asm(tt, func, asm, "InlineAsm", bag),
    }
}

fn check_int_cast(
    tt: &SsaTypeTable,
    func: &SsaFunction,
    val: ValueId,
    to: TypeId,
    res: TypeId,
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
        err(
            bag,
            "E-SSA-TYPE",
            format!("func `{}`: invalid integer cast", func.name),
            "use valid narrowing/widening integer widths",
        );
    }
}

fn scalar_bit_width(tt: &SsaTypeTable, target: &TargetSpec, ty: TypeId) -> Option<u16> {
    match tt.get(ty)? {
        SsaType::Int { bits } => Some(*bits),
        SsaType::Float(FloatKind::F32) => Some(32),
        SsaType::Float(FloatKind::F64) => Some(64),
        SsaType::Float(FloatKind::F80) => Some(80),
        SsaType::Ptr => Some(u16::from(target.pointer_width) * 8),
        _ => None,
    }
}

fn verify_gep_indices(
    tt: &SsaTypeTable,
    func: &SsaFunction,
    base_ty: TypeId,
    indices: &[GepIndex],
    bag: &mut DiagnosticBag,
) {
    let mut cur = base_ty;
    for (i, idx) in indices.iter().enumerate() {
        match idx {
            GepIndex::Elem(v) => {
                if !val_ty(func, *v).is_some_and(|t| tt.is_int(t)) {
                    err(
                        bag,
                        "E-SSA-GEP",
                        format!("func `{}`: Gep Elem index {i} must be integer", func.name),
                        "use an integer index",
                    );
                }
                if i > 0 {
                    match tt.get(cur) {
                        Some(SsaType::Array { elem, .. }) => cur = *elem,
                        _ => err(
                            bag,
                            "E-SSA-GEP",
                            format!("func `{}`: trailing Gep Elem {i} on non-array", func.name),
                            "use Elem>0 only to index into Array",
                        ),
                    }
                }
            }
            GepIndex::Field(field_idx) => match tt.get(cur) {
                Some(SsaType::Struct { fields, .. }) => match fields.get(*field_idx as usize) {
                    Some(&f_ty) => cur = f_ty,
                    None => err(
                        bag,
                        "E-SSA-GEP",
                        format!("func `{}`: Gep field {field_idx} out of bounds", func.name),
                        "use a valid struct field index",
                    ),
                },
                _ => err(
                    bag,
                    "E-SSA-GEP",
                    format!("func `{}`: Gep Field on non-struct", func.name),
                    "index structs with Field",
                ),
            },
        }
    }
}

fn resolve_agg_indices(tt: &SsaTypeTable, mut cur: TypeId, indices: &[u32]) -> Option<TypeId> {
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

#[allow(clippy::too_many_arguments)]
fn verify_call_sig(
    tt: &SsaTypeTable,
    func: &SsaFunction,
    params: &[TypeId],
    ret: TypeId,
    variadic: bool,
    args: &[ValueId],
    res: TypeId,
    bag: &mut DiagnosticBag,
) {
    let arity_ok = if variadic {
        args.len() >= params.len()
    } else {
        args.len() == params.len()
    };
    if !arity_ok || res != ret {
        err(
            bag,
            "E-SSA-CALL",
            format!("func `{}`: call arity or return type mismatch", func.name),
            "match callee signature",
        );
        return;
    }
    for (i, (&arg, &expected)) in args.iter().zip(params).enumerate() {
        if val_ty(func, arg) != Some(expected) {
            err(
                bag,
                "E-SSA-CALL",
                format!("func `{}`: call arg {i} type mismatch", func.name),
                "match argument types to callee",
            );
        }
    }
    for (i, &extra) in args.iter().enumerate().skip(params.len()) {
        if !val_ty(func, extra).is_some_and(|t| tt.is_sized(t)) {
            err(
                bag,
                "E-SSA-CALL",
                format!("func `{}`: variadic arg {i} must be sized", func.name),
                "pass sized non-void variadic arguments",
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
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!("func `{}` b{}: CondBr cond must be i1", func.name, bb.0),
                    "use an i1 condition",
                );
            }
        }
        Term::Switch {
            scrutinee, cases, ..
        } => {
            let Some(bits) = val_ty(func, *scrutinee).and_then(|t| tt.int_bits(t)) else {
                err(
                    bag,
                    "E-SSA-TYPE",
                    format!(
                        "func `{}` b{}: Switch scrutinee must be integer",
                        func.name, bb.0
                    ),
                    "use an integer scrutinee",
                );
                return;
            };
            let mut seen = BTreeSet::new();
            for &(val, _) in cases {
                if !int_fits(bits, val) {
                    err(
                        bag,
                        "E-SSA-TYPE",
                        format!(
                            "func `{}` b{}: Switch case {val} overflows i{bits}",
                            func.name, bb.0
                        ),
                        "fit case labels in scrutinee width",
                    );
                }
                if !seen.insert(val) {
                    err(
                        bag,
                        "E-SSA-TYPE",
                        format!(
                            "func `{}` b{}: duplicate Switch case {val}",
                            func.name, bb.0
                        ),
                        "give each Switch case a unique value",
                    );
                }
            }
        }
        Term::CallBr { asm, .. } => {
            verify_inline_asm(tt, func, asm, &format!("b{} CallBr", bb.0), bag)
        }
        Term::Ret(val) => match val {
            None if func.ret_ty == SsaTypeTable::VOID => {}
            Some(v) if val_ty(func, *v) == Some(func.ret_ty) => {}
            _ => err(
                bag,
                "E-SSA-RET",
                format!("func `{}` b{}: Ret type mismatch", func.name, bb.0),
                "match func.ret_ty",
            ),
        },
    }
}

#[cfg(test)]
mod tests {
    use utiny_abi::{FieldLayout, ScalarAbiKind, TypeLayout};

    use crate::ssa::module::{SsaModule, SsaModuleData};
    use crate::ssa::types::{SsaType, SsaTypeTable};
    use crate::ssa::verify::verify_ssa;

    fn make_byte_struct_module(size: u64, layout: TypeLayout) -> SsaModuleData {
        let mut data = SsaModuleData::new("abi_verify_test", "x86_64-unknown-linux-gnu");
        let arr = data.types.intern(SsaType::Array {
            elem: SsaTypeTable::I8,
            len: size,
        });
        let sty = data.types.intern(SsaType::Struct {
            name: Some("test_abi_rec".to_owned()),
            fields: vec![arr],
            packed: true,
        });
        data.abi_layouts.insert(sty, layout);
        data
    }

    #[test]
    fn test_v2_w4_verify_abi_layouts_bounds_and_align() {
        let non_pow2 = make_byte_struct_module(
            8,
            TypeLayout {
                size: 8,
                align: 6,
                fields: Vec::new(),
            },
        );
        assert!(verify_ssa(SsaModule::from_data(non_pow2)).is_err());

        let zero_field = make_byte_struct_module(
            8,
            TypeLayout {
                size: 8,
                align: 4,
                fields: vec![FieldLayout {
                    offset: 0,
                    size: 0,
                    kind: ScalarAbiKind::Int(8),
                }],
            },
        );
        assert!(verify_ssa(SsaModule::from_data(zero_field)).is_err());

        let oob_field = make_byte_struct_module(
            3,
            TypeLayout {
                size: 3,
                align: 1,
                fields: vec![FieldLayout {
                    offset: 1,
                    size: 4,
                    kind: ScalarAbiKind::Int(32),
                }],
            },
        );
        assert!(verify_ssa(SsaModule::from_data(oob_field)).is_err());

        let overflow_field = make_byte_struct_module(
            8,
            TypeLayout {
                size: 8,
                align: 8,
                fields: vec![FieldLayout {
                    offset: u64::MAX - 1,
                    size: 4,
                    kind: ScalarAbiKind::Int(32),
                }],
            },
        );
        assert!(verify_ssa(SsaModule::from_data(overflow_field)).is_err());

        let valid = make_byte_struct_module(
            8,
            TypeLayout {
                size: 8,
                align: 8,
                fields: vec![FieldLayout {
                    offset: 0,
                    size: 8,
                    kind: ScalarAbiKind::Float(64),
                }],
            },
        );
        assert!(verify_ssa(SsaModule::from_data(valid)).is_ok());
    }
}

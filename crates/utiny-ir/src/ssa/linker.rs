//! Cross-module SSA IR v3 linker powered solely by `IrRewriter`.

use std::collections::{BTreeMap, BTreeSet};

use utiny_base::diagnostic::Diagnostic;
use utiny_base::diagnostic_bag::DiagnosticBag;

use crate::ssa::arena::{Arena, FuncId, GlobalId, SymbolRef, TypeId};
use crate::ssa::inst::{CallingConv, Linkage};
use crate::ssa::module::{
    GlobalInit, InlineHint, SsaModule, SsaModuleData, SymbolAlias, SymbolVisibility, Verified,
};
use crate::ssa::types::{SsaType, SsaTypeTable};
use crate::ssa::verify::verify_ssa;
use crate::ssa::visitor::{IrRewriter, rewrite_function, rewrite_global};

struct Relocator<'a> {
    type_map: &'a [TypeId],
    func_map: &'a [FuncId],
    global_map: &'a [GlobalId],
}

impl IrRewriter for Relocator<'_> {
    fn rewrite_type(&mut self, ty: TypeId) -> TypeId {
        self.type_map.get(ty.0 as usize).copied().unwrap_or(ty)
    }
    fn rewrite_func_ref(&mut self, func: FuncId) -> FuncId {
        self.func_map.get(func.0 as usize).copied().unwrap_or(func)
    }
    fn rewrite_global_ref(&mut self, global: GlobalId) -> GlobalId {
        self.global_map
            .get(global.0 as usize)
            .copied()
            .unwrap_or(global)
    }
}

struct GlobalWinner {
    slot: GlobalId,
    linkage: Linkage,
    ty: TypeId,
    is_tls: bool,
    owner: (usize, u32),
}

struct FuncWinner {
    slot: FuncId,
    linkage: Linkage,
    sig: (Vec<TypeId>, TypeId, bool, CallingConv),
    owner: (usize, u32),
    is_noreturn: bool,
    inline_hint: InlineHint,
}

/// Links verified SSA modules into a single verified module, isolating
/// `Linkage::Internal` symbols without collision, enforcing linkage precedence
/// (`External > Weak > ExternDecl > ExternWeak`, first-writer-wins on ties), checking
/// cross-module types/signatures, preserving/remapping aliases, and relocating
/// every winner through `IrRewriter`.
pub fn link_ssa_modules(
    module_id: impl Into<String>,
    modules: &[SsaModule<Verified>],
) -> Result<SsaModule<Verified>, DiagnosticBag> {
    let mut bag = DiagnosticBag::default();
    let Some(first) = modules.first() else {
        bag.push_boxed(Diagnostic::ir_invalid(
            "E-SSA-LINK-EMPTY",
            "link",
            "cannot link zero SSA modules",
            "provide at least one verified SsaModule",
        ));
        return Err(bag);
    };
    let target = first.target_triple().to_owned();
    for m in modules.iter().skip(1) {
        if m.target_triple() != target {
            bag.push_boxed(Diagnostic::ir_invalid(
                "E-SSA-LINK-TARGET",
                "link",
                format!(
                    "module `{}` target `{}` does not match `{target}`",
                    m.module_id(),
                    m.target_triple()
                ),
                "link only modules compiled for the same target triple",
            ));
        }
    }
    if bag.has_errors() {
        return Err(bag);
    }

    let mut out = SsaModuleData::new(module_id, target);
    out.source_file = first.source_file().map(str::to_owned);
    let mut type_maps: Vec<Vec<TypeId>> = Vec::with_capacity(modules.len());
    for m in modules {
        out.module_asm.extend(m.module_asm().iter().cloned());
        type_maps.push(merge_types(&mut out.types, m.types()));
    }
    for (mod_idx, m) in modules.iter().enumerate() {
        let tmap = &type_maps[mod_idx];
        for (&tid, layout) in &m.data().abi_layouts {
            let dst_tid = tmap[tid.0 as usize];
            if let Some(existing) = out.abi_layouts.get(&dst_tid) {
                if existing != layout {
                    bag.push_boxed(Diagnostic::ir_invalid(
                        "E-SSA-LINK-DUP",
                        "link",
                        format!(
                            "conflicting ABI layout for linked type t{} in module `{}`",
                            dst_tid.0,
                            m.module_id()
                        ),
                        "ensure linked modules agree on TypeLayout for each interned SSA type",
                    ));
                }
            } else {
                out.abi_layouts.insert(dst_tid, layout.clone());
            }
        }
    }
    if bag.has_errors() {
        return Err(bag);
    }

    // Reserve every non-internal name upfront across globals, functions, and aliases
    // (they share a single LLVM `@name` namespace) so alpha-renamed Internal symbols never collide.
    let mut reserved_names: BTreeSet<String> = modules
        .iter()
        .flat_map(|m| m.globals().iter().map(|(_, g)| g))
        .filter(|g| g.linkage != Linkage::Internal)
        .map(|g| g.name.clone())
        .chain(
            modules
                .iter()
                .flat_map(|m| m.functions().iter().map(|(_, f)| f))
                .filter(|f| f.linkage != Linkage::Internal)
                .map(|f| f.name.clone()),
        )
        .chain(
            modules
                .iter()
                .flat_map(|m| m.aliases().iter())
                .filter(|a| a.linkage != Linkage::Internal)
                .map(|a| a.name.clone()),
        )
        .collect();

    // Pass 1: allocate slots and pick exact winning (mod_idx, raw_id) entries.
    let mut global_maps: Vec<Vec<GlobalId>> = Vec::with_capacity(modules.len());
    let mut global_winners: BTreeMap<String, GlobalWinner> = BTreeMap::new();
    let mut global_owners: BTreeMap<GlobalId, (usize, u32)> = BTreeMap::new();
    let mut global_overrides: BTreeMap<GlobalId, (Linkage, TypeId)> = BTreeMap::new();
    for (mod_idx, m) in modules.iter().enumerate() {
        let mut gmap = Vec::with_capacity(m.globals().len());
        for (raw_gid, g) in m.globals().iter() {
            let remapped_ty = type_maps[mod_idx][g.ty.0 as usize];
            let gid = if g.linkage == Linkage::Internal {
                let mut cloned = g.clone();
                cloned.name = fresh_internal_name(mod_idx, &g.name, &mut reserved_names);
                let id = GlobalId(out.globals.alloc(cloned));
                global_owners.insert(id, (mod_idx, raw_gid));
                id
            } else {
                let is_tls = m.thread_local_globals().contains(&GlobalId(raw_gid));
                resolve_global_slot(
                    &mut out,
                    &mut global_winners,
                    g,
                    remapped_ty,
                    is_tls,
                    (mod_idx, raw_gid),
                    &mut bag,
                )
            };
            gmap.push(gid);
        }
        global_maps.push(gmap);
    }
    for w in global_winners.values() {
        global_owners.insert(w.slot, w.owner);
        global_overrides.insert(w.slot, (w.linkage, w.ty));
    }

    let mut func_maps: Vec<Vec<FuncId>> = Vec::with_capacity(modules.len());
    let mut func_winners: BTreeMap<String, FuncWinner> = BTreeMap::new();
    let mut func_owners: BTreeMap<FuncId, (usize, u32)> = BTreeMap::new();
    for (mod_idx, m) in modules.iter().enumerate() {
        let mut fmap = Vec::with_capacity(m.functions().len());
        for (raw_fid, f) in m.functions().iter() {
            let tmap = &type_maps[mod_idx];
            let sig = (
                f.params.iter().map(|p| tmap[p.ty.0 as usize]).collect(),
                tmap[f.ret_ty.0 as usize],
                f.variadic,
                f.calling_conv,
            );
            let fid = if f.linkage == Linkage::Internal {
                let mut cloned = f.clone();
                cloned.name = fresh_internal_name(mod_idx, &f.name, &mut reserved_names);
                let id = FuncId(out.functions.alloc(cloned));
                func_owners.insert(id, (mod_idx, raw_fid));
                id
            } else {
                resolve_func_slot(
                    &mut out,
                    &mut func_winners,
                    f,
                    sig,
                    (mod_idx, raw_fid),
                    &mut bag,
                )
            };
            fmap.push(fid);
        }
        func_maps.push(fmap);
    }
    let mut noreturn_slots: BTreeSet<FuncId> = BTreeSet::new();
    let mut hint_slots: BTreeMap<FuncId, InlineHint> = BTreeMap::new();
    for w in func_winners.values() {
        func_owners.insert(w.slot, w.owner);
        if w.is_noreturn {
            noreturn_slots.insert(w.slot);
        }
        if w.inline_hint != InlineHint::None {
            hint_slots.insert(w.slot, w.inline_hint);
        }
    }
    if bag.has_errors() {
        return Err(bag);
    }

    // Pass 2: relocate EVERY winning global (incl. ExternDecl/ExternWeak) and function via IrRewriter.
    for (dst_gid, (mod_idx, raw_gid)) in global_owners {
        let mut reloc = Relocator {
            type_map: &type_maps[mod_idx],
            func_map: &func_maps[mod_idx],
            global_map: &global_maps[mod_idx],
        };
        let mut relocated = modules[mod_idx]
            .globals()
            .get(raw_gid)
            .expect("winning global exists")
            .clone();
        relocated.name = out.globals.get(dst_gid.0).unwrap().name.clone();
        rewrite_global(&mut reloc, &mut relocated);
        if let Some(&(linkage, ty)) = global_overrides.get(&dst_gid) {
            relocated.linkage = linkage;
            relocated.ty = ty;
        }
        *out.globals.get_mut(dst_gid.0).unwrap() = relocated;
    }
    for (dst_fid, (mod_idx, raw_fid)) in func_owners {
        let mut reloc = Relocator {
            type_map: &type_maps[mod_idx],
            func_map: &func_maps[mod_idx],
            global_map: &global_maps[mod_idx],
        };
        let mut relocated = modules[mod_idx]
            .functions()
            .get(raw_fid)
            .expect("winning function exists")
            .clone();
        relocated.name = out.functions.get(dst_fid.0).unwrap().name.clone();
        relocated.is_noreturn |= noreturn_slots.contains(&dst_fid);
        if let Some(&hint) = hint_slots.get(&dst_fid) {
            relocated.inline_hint = relocated.inline_hint.merge(hint);
        }
        rewrite_function(&mut reloc, &mut relocated);
        *out.functions.get_mut(dst_fid.0).unwrap() = relocated;
    }
    let mut seen_used: BTreeSet<SymbolRef> = BTreeSet::new();
    for (mod_idx, m) in modules.iter().enumerate() {
        for &sym in m.used_symbols() {
            let mapped = match sym {
                SymbolRef::Func(fid) => SymbolRef::Func(func_maps[mod_idx][fid.0 as usize]),
                SymbolRef::Global(gid) => SymbolRef::Global(global_maps[mod_idx][gid.0 as usize]),
            };
            if seen_used.insert(mapped) {
                out.used_symbols.push(mapped);
            }
        }
    }

    // Pass 3: merge and remap aliases against winning definitions.
    let mut tls_targets: BTreeSet<GlobalId> = BTreeSet::new();
    for (mod_idx, m) in modules.iter().enumerate() {
        for &src_gid in m.thread_local_globals() {
            if let Some(&dst_gid) = global_maps[mod_idx].get(src_gid.0 as usize) {
                tls_targets.insert(dst_gid);
            }
        }
    }
    let mut alias_winners: BTreeMap<String, usize> = BTreeMap::new();
    let mut overridden_targets: BTreeMap<SymbolRef, SymbolRef> = BTreeMap::new();
    let mut internal_alias_maps: Vec<BTreeMap<String, String>> =
        vec![BTreeMap::new(); modules.len()];
    for (mod_idx, m) in modules.iter().enumerate() {
        for alias in m.aliases() {
            let target = match alias.target {
                SymbolRef::Func(fid) => SymbolRef::Func(func_maps[mod_idx][fid.0 as usize]),
                SymbolRef::Global(gid) => SymbolRef::Global(global_maps[mod_idx][gid.0 as usize]),
            };
            if alias.linkage == Linkage::Internal {
                let name = fresh_internal_name(mod_idx, &alias.name, &mut reserved_names);
                internal_alias_maps[mod_idx].insert(alias.name.clone(), name.clone());
                out.aliases.push(SymbolAlias {
                    name,
                    target,
                    linkage: Linkage::Internal,
                    span: alias.span.clone(),
                });
                continue;
            }
            if let Some(gw) = global_winners.get(&alias.name) {
                let mismatch = match target {
                    SymbolRef::Global(tgid) => gw.is_tls != tls_targets.contains(&tgid),
                    SymbolRef::Func(_) => gw.is_tls,
                };
                if mismatch {
                    bag.push_boxed(Diagnostic::ir_invalid(
                        "E-SSA-GLOBAL",
                        "link",
                        format!("TLS mismatch between global `{}` and alias target", alias.name),
                        "ensure aliases overriding or matching a thread_local global target a thread_local global",
                    ));
                    continue;
                }
            }
            let gw_link = global_winners
                .get(&alias.name)
                .map(|w| w.linkage)
                .filter(|l| !matches!(l, Linkage::ExternDecl | Linkage::ExternWeak));
            let fw_link = func_winners
                .get(&alias.name)
                .map(|w| w.linkage)
                .filter(|l| !matches!(l, Linkage::ExternDecl | Linkage::ExternWeak));
            let existing_def_link = gw_link.or(fw_link);
            if alias.linkage == Linkage::Weak {
                if existing_def_link.is_some() || alias_winners.contains_key(&alias.name) {
                    continue;
                }
                alias_winners.insert(alias.name.clone(), out.aliases.len());
                out.aliases.push(SymbolAlias {
                    name: alias.name.clone(),
                    target,
                    linkage: Linkage::Weak,
                    span: alias.span.clone(),
                });
            } else {
                // External (strong) alias.
                if existing_def_link == Some(Linkage::External)
                    || alias_winners
                        .get(&alias.name)
                        .is_some_and(|&idx| out.aliases[idx].linkage == Linkage::External)
                {
                    bag.push_boxed(Diagnostic::ir_invalid(
                        "E-SSA-LINK-DUP",
                        "link",
                        format!("duplicate external symbol alias `{}`", alias.name),
                        "mark TU-local aliases as Internal or Weak",
                    ));
                    continue;
                }
                // Strong alias overrides a weak global/function definition (keep slot as ExternDecl).
                if let Some(gw) = global_winners.get(&alias.name) {
                    if gw.linkage == Linkage::Weak {
                        if let Some(g) = out.globals.get_mut(gw.slot.0) {
                            g.linkage = Linkage::ExternDecl;
                            g.init = GlobalInit::Extern;
                            overridden_targets.insert(SymbolRef::Global(gw.slot), target);
                        }
                    }
                }
                if let Some(fw) = func_winners.get(&alias.name) {
                    if fw.linkage == Linkage::Weak {
                        if let Some(f) = out.functions.get_mut(fw.slot.0) {
                            f.linkage = Linkage::ExternDecl;
                            f.is_declaration = true;
                            f.blocks = Arena::new();
                            f.entry = None;
                            let mut kept = Arena::new();
                            for p in &mut f.params {
                                let new_v = crate::ssa::arena::ValueId(kept.alloc(
                                    crate::ssa::module::ValueDef {
                                        ty: p.ty,
                                        kind: crate::ssa::module::ValueKind::Param {
                                            index: p.value.0,
                                        },
                                    },
                                ));
                                p.value = new_v;
                            }
                            for (idx, p) in f.params.iter().enumerate() {
                                if let Some(vd) = kept.get_mut(p.value.0) {
                                    vd.kind =
                                        crate::ssa::module::ValueKind::Param { index: idx as u32 };
                                }
                            }
                            f.values = kept;
                            overridden_targets.insert(SymbolRef::Func(fw.slot), target);
                        }
                    }
                }
                if let Some(&idx) = alias_winners.get(&alias.name) {
                    out.aliases[idx] = SymbolAlias {
                        name: alias.name.clone(),
                        target,
                        linkage: Linkage::External,
                        span: alias.span.clone(),
                    };
                } else {
                    alias_winners.insert(alias.name.clone(), out.aliases.len());
                    out.aliases.push(SymbolAlias {
                        name: alias.name.clone(),
                        target,
                        linkage: Linkage::External,
                        span: alias.span.clone(),
                    });
                }
            }
        }
    }
    if !overridden_targets.is_empty() {
        for alias in &mut out.aliases {
            let mut cur = alias.target;
            let mut seen = BTreeSet::new();
            seen.insert(cur);
            while let Some(&next) = overridden_targets.get(&cur) {
                if !seen.insert(next) {
                    break;
                }
                cur = next;
            }
            alias.target = cur;
        }
    }
    if bag.has_errors() {
        return Err(bag);
    }

    // Pass 4: merge non-internal symbol and alias visibilities across namespaces (Hidden > Protected > Default).
    let mut name_vis: BTreeMap<String, SymbolVisibility> = BTreeMap::new();
    for m in modules {
        for &(sym, vis) in m.symbol_visibilities() {
            if vis == SymbolVisibility::Default {
                continue;
            }
            let src_name = match sym {
                SymbolRef::Global(gid) => m
                    .globals()
                    .get(gid.0)
                    .filter(|g| g.linkage != Linkage::Internal)
                    .map(|g| g.name.as_str()),
                SymbolRef::Func(fid) => m
                    .functions()
                    .get(fid.0)
                    .filter(|f| f.linkage != Linkage::Internal)
                    .map(|f| f.name.as_str()),
            };
            if let Some(name) = src_name {
                name_vis
                    .entry(name.to_owned())
                    .and_modify(|e| *e = e.merge(vis))
                    .or_insert(vis);
            }
        }
        for (name, &vis) in m.alias_visibilities() {
            if vis == SymbolVisibility::Default {
                continue;
            }
            let src_is_non_internal = m
                .aliases()
                .iter()
                .any(|a| a.name == *name && a.linkage != Linkage::Internal);
            if src_is_non_internal {
                name_vis
                    .entry(name.clone())
                    .and_modify(|e| *e = e.merge(vis))
                    .or_insert(vis);
            }
        }
    }
    let mut merged_sym_vis: BTreeMap<SymbolRef, SymbolVisibility> = BTreeMap::new();
    for (raw_id, g) in out.globals.iter() {
        if g.linkage != Linkage::Internal {
            if let Some(&vis) = name_vis.get(&g.name) {
                if vis != SymbolVisibility::Default {
                    merged_sym_vis.insert(SymbolRef::Global(GlobalId(raw_id)), vis);
                }
            }
        }
    }
    for (raw_id, f) in out.functions.iter() {
        if f.linkage != Linkage::Internal {
            if let Some(&vis) = name_vis.get(&f.name) {
                if vis != SymbolVisibility::Default {
                    merged_sym_vis.insert(SymbolRef::Func(FuncId(raw_id)), vis);
                }
            }
        }
    }
    out.symbol_visibilities = merged_sym_vis.into_iter().collect();

    let mut merged_alias_vis: BTreeMap<String, SymbolVisibility> = BTreeMap::new();
    for alias in &out.aliases {
        if alias.linkage != Linkage::Internal {
            if let Some(&vis) = name_vis.get(&alias.name) {
                if vis != SymbolVisibility::Default {
                    merged_alias_vis.insert(alias.name.clone(), vis);
                }
            }
        }
    }
    out.alias_visibilities = merged_alias_vis;

    let mut merged_tls_globals: BTreeSet<GlobalId> = BTreeSet::new();
    for dst_gid in tls_targets {
        if !overridden_targets.contains_key(&SymbolRef::Global(dst_gid)) {
            merged_tls_globals.insert(dst_gid);
        }
    }
    out.thread_local_globals = merged_tls_globals;

    let mut merged_linker_used: BTreeSet<String> = BTreeSet::new();
    for (mod_idx, m) in modules.iter().enumerate() {
        for sym_name in m.linker_used_symbols() {
            let mapped = m
                .globals()
                .iter()
                .find_map(|(raw_gid, g)| {
                    (g.linkage == Linkage::Internal && g.name == *sym_name).then(|| {
                        let dst = global_maps[mod_idx][raw_gid as usize];
                        out.globals.get(dst.0).map(|dg| dg.name.clone())
                    })?
                })
                .or_else(|| {
                    m.functions().iter().find_map(|(raw_fid, f)| {
                        (f.linkage == Linkage::Internal && f.name == *sym_name).then(|| {
                            let dst = func_maps[mod_idx][raw_fid as usize];
                            out.functions.get(dst.0).map(|df| df.name.clone())
                        })?
                    })
                })
                .or_else(|| internal_alias_maps[mod_idx].get(sym_name).cloned())
                .unwrap_or_else(|| sym_name.clone());
            merged_linker_used.insert(mapped);
        }
    }
    out.linker_used_symbols = merged_linker_used;

    verify_ssa(SsaModule::from_data(out))
}

fn fresh_internal_name(mod_idx: usize, name: &str, reserved: &mut BTreeSet<String>) -> String {
    let base = format!("__utiny_int_{mod_idx}_{name}");
    if reserved.insert(base.clone()) {
        return base;
    }
    let mut n = 1_usize;
    loop {
        let cand = format!("__utiny_int_{mod_idx}_{n}_{name}");
        if reserved.insert(cand.clone()) {
            return cand;
        }
        n += 1;
    }
}

fn linkage_rank(linkage: Linkage) -> u8 {
    match linkage {
        Linkage::ExternWeak => 0,
        Linkage::ExternDecl => 1,
        Linkage::Weak => 2,
        Linkage::External => 3,
        Linkage::Internal => 0,
    }
}

fn is_compatible_incomplete_array(
    types: &SsaTypeTable,
    incomplete: TypeId,
    complete: TypeId,
) -> bool {
    matches!(
        (types.get(incomplete), types.get(complete)),
        (
            Some(SsaType::Array { elem: e1, len: 0 }),
            Some(SsaType::Array { elem: e2, .. }),
        ) if e1 == e2
    )
}

fn resolve_global_slot(
    out: &mut SsaModuleData,
    winners: &mut BTreeMap<String, GlobalWinner>,
    g: &crate::ssa::module::GlobalData,
    remapped_ty: TypeId,
    is_tls: bool,
    owner: (usize, u32),
    bag: &mut DiagnosticBag,
) -> GlobalId {
    if let Some(w) = winners.get_mut(&g.name) {
        let w_is_decl = matches!(w.linkage, Linkage::ExternDecl | Linkage::ExternWeak);
        let g_is_decl = matches!(g.linkage, Linkage::ExternDecl | Linkage::ExternWeak);
        let w_is_incomplete_arr =
            w_is_decl && is_compatible_incomplete_array(&out.types, w.ty, remapped_ty);
        let g_is_incomplete_arr =
            g_is_decl && is_compatible_incomplete_array(&out.types, remapped_ty, w.ty);
        if w.ty != remapped_ty && !w_is_incomplete_arr && !g_is_incomplete_arr {
            bag.push_boxed(Diagnostic::ir_invalid(
                "E-SSA-GLOBAL",
                "link",
                format!("global `{}` type mismatch across modules", g.name),
                "declare matching types for cross-module globals",
            ));
            return w.slot;
        }
        if w.is_tls != is_tls {
            bag.push_boxed(Diagnostic::ir_invalid(
                "E-SSA-GLOBAL",
                "link",
                format!("global `{}` thread-local mismatch across modules", g.name),
                "declare matching _Thread_local storage across all modules",
            ));
            return w.slot;
        }
        if w.linkage == Linkage::External && g.linkage == Linkage::External {
            bag.push_boxed(Diagnostic::ir_invalid(
                "E-SSA-LINK-DUP",
                "link",
                format!("duplicate external global symbol `{}`", g.name),
                "mark TU-local globals as Internal or Weak",
            ));
        } else if w_is_incomplete_arr {
            w.ty = remapped_ty;
            w.owner = owner;
            if linkage_rank(g.linkage) > linkage_rank(w.linkage) {
                w.linkage = g.linkage;
            }
        } else if g_is_incomplete_arr {
            if linkage_rank(g.linkage) > linkage_rank(w.linkage) {
                w.linkage = g.linkage;
            }
        } else if linkage_rank(g.linkage) > linkage_rank(w.linkage) {
            w.linkage = g.linkage;
            w.owner = owner;
        }
        return w.slot;
    }
    let slot = GlobalId(out.globals.alloc(g.clone()));
    winners.insert(
        g.name.clone(),
        GlobalWinner {
            slot,
            linkage: g.linkage,
            ty: remapped_ty,
            is_tls,
            owner,
        },
    );
    slot
}

fn resolve_func_slot(
    out: &mut SsaModuleData,
    winners: &mut BTreeMap<String, FuncWinner>,
    f: &crate::ssa::module::SsaFunction,
    sig: (Vec<TypeId>, TypeId, bool, CallingConv),
    owner: (usize, u32),
    bag: &mut DiagnosticBag,
) -> FuncId {
    if let Some(w) = winners.get_mut(&f.name) {
        if w.sig != sig {
            bag.push_boxed(Diagnostic::ir_invalid(
                "E-SSA-CALL",
                "link",
                format!("function `{}` signature or calling convention mismatch across modules", f.name),
                "declare matching parameter types, return type, variadic flag, and calling convention across modules",
            ));
            return w.slot;
        }
        if w.linkage == Linkage::External && f.linkage == Linkage::External {
            bag.push_boxed(Diagnostic::ir_invalid(
                "E-SSA-LINK-DUP",
                "link",
                format!("duplicate external function symbol `{}`", f.name),
                "mark TU-local functions as Internal or Weak",
            ));
        } else if linkage_rank(f.linkage) > linkage_rank(w.linkage) {
            w.linkage = f.linkage;
            w.owner = owner;
        }
        w.is_noreturn |= f.is_noreturn;
        w.inline_hint = w.inline_hint.merge(f.inline_hint);
        return w.slot;
    }
    let slot = FuncId(out.functions.alloc(f.clone()));
    winners.insert(
        f.name.clone(),
        FuncWinner {
            slot,
            linkage: f.linkage,
            sig,
            owner,
            is_noreturn: f.is_noreturn,
            inline_hint: f.inline_hint,
        },
    );
    slot
}

fn merge_types(dst: &mut SsaTypeTable, src: &SsaTypeTable) -> Vec<TypeId> {
    let mut map: Vec<Option<TypeId>> = vec![None; src.len()];
    let mut unresolved = src.len();
    while unresolved > 0 {
        let mut progressed = false;
        for (id, ty) in src.iter() {
            if map[id.0 as usize].is_some() {
                continue;
            }
            if let Some(remapped) = remap_ssa_type(ty, &map) {
                map[id.0 as usize] = Some(dst.intern(remapped));
                unresolved -= 1;
                progressed = true;
            }
        }
        if !progressed {
            break;
        }
    }
    map.into_iter()
        .map(|opt| opt.expect("verified SsaTypeTable is acyclic"))
        .collect()
}

fn remap_ssa_type(ty: &SsaType, map: &[Option<TypeId>]) -> Option<SsaType> {
    match ty {
        SsaType::Void => Some(SsaType::Void),
        SsaType::Int { bits } => Some(SsaType::Int { bits: *bits }),
        SsaType::Float(k) => Some(SsaType::Float(*k)),
        SsaType::Ptr => Some(SsaType::Ptr),
        SsaType::Array { elem, len } => Some(SsaType::Array {
            elem: map[elem.0 as usize]?,
            len: *len,
        }),
        SsaType::Struct {
            name,
            fields,
            packed,
        } => {
            let mut new_fields = Vec::with_capacity(fields.len());
            for f in fields {
                new_fields.push(map[f.0 as usize]?);
            }
            Some(SsaType::Struct {
                name: name.clone(),
                fields: new_fields,
                packed: *packed,
            })
        }
        SsaType::Func {
            params,
            ret,
            variadic,
        } => {
            let mut new_params = Vec::with_capacity(params.len());
            for p in params {
                new_params.push(map[p.0 as usize]?);
            }
            Some(SsaType::Func {
                params: new_params,
                ret: map[ret.0 as usize]?,
                variadic: *variadic,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use utiny_abi::{FieldLayout, ScalarAbiKind, TypeLayout};

    use crate::ssa::linker::link_ssa_modules;
    use crate::ssa::module::{SsaModule, SsaModuleData};
    use crate::ssa::types::{SsaType, SsaTypeTable};
    use crate::ssa::verify::verify_ssa;

    #[test]
    fn test_v2_w4_linker_conflicting_abi_layouts() {
        let mut d1 = SsaModuleData::new("m1", "x86_64-unknown-linux-gnu");
        let a1 = d1.types.intern(SsaType::Array {
            elem: SsaTypeTable::I8,
            len: 8,
        });
        let s1 = d1.types.intern(SsaType::Struct {
            name: Some("dup_abi_rec".to_owned()),
            fields: vec![a1],
            packed: true,
        });
        d1.abi_layouts.insert(
            s1,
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

        let mut d2 = SsaModuleData::new("m2", "x86_64-unknown-linux-gnu");
        let a2 = d2.types.intern(SsaType::Array {
            elem: SsaTypeTable::I8,
            len: 8,
        });
        let s2 = d2.types.intern(SsaType::Struct {
            name: Some("dup_abi_rec".to_owned()),
            fields: vec![a2],
            packed: true,
        });
        d2.abi_layouts.insert(
            s2,
            TypeLayout {
                size: 8,
                align: 8,
                fields: vec![FieldLayout {
                    offset: 0,
                    size: 8,
                    kind: ScalarAbiKind::Int(64),
                }],
            },
        );

        let m1 = verify_ssa(SsaModule::from_data(d1)).expect("m1 valid");
        let m2 = verify_ssa(SsaModule::from_data(d2)).expect("m2 valid");
        let err = link_ssa_modules("linked", &[m1, m2]).expect_err("must reject conflict");
        assert!(
            err.items().iter().any(|d| d.code == "E-SSA-LINK-DUP"),
            "expected E-SSA-LINK-DUP, got: {err:?}"
        );
    }

    // TEST-V2-W11-11A-BUG-03
    #[test]
    fn test_v2_w11_11a_bug_03_link_rejects_tls_mismatch() {
        use crate::ssa::arena::GlobalId;
        use crate::ssa::inst::Linkage;
        use crate::ssa::module::{GlobalData, GlobalInit};

        let make_mod = |name: &str, linkage: Linkage, init: GlobalInit, tls: bool| {
            let mut d = SsaModuleData::new(name, "x86_64-unknown-linux-gnu");
            let gid = GlobalId(d.globals.alloc(GlobalData {
                name: "tls_sym".to_owned(),
                ty: SsaTypeTable::I32,
                linkage,
                init,
                align: 4,
                is_const: false,
                section: None,
                span: None,
            }));
            if tls {
                d.thread_local_globals.insert(gid);
            }
            verify_ssa(SsaModule::from_data(d)).expect("valid single module")
        };

        let def_init = || GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 7,
        };

        // Case A: non-TLS extern decl + TLS def
        let m_decl_plain = make_mod("m1", Linkage::ExternDecl, GlobalInit::Extern, false);
        let m_def_tls = make_mod("m2", Linkage::External, def_init(), true);
        let err_a = link_ssa_modules("linked", &[m_decl_plain, m_def_tls])
            .expect_err("non-TLS decl + TLS def must fail");
        assert!(
            err_a.items().iter().any(|d| d.code == "E-SSA-GLOBAL"),
            "expected E-SSA-GLOBAL for Case A, got: {err_a:?}"
        );

        // Case B: TLS extern decl + non-TLS def
        let m_decl_tls = make_mod("m1", Linkage::ExternDecl, GlobalInit::Extern, true);
        let m_def_plain = make_mod("m2", Linkage::External, def_init(), false);
        let err_b = link_ssa_modules("linked", &[m_decl_tls, m_def_plain])
            .expect_err("TLS decl + non-TLS def must fail");
        assert!(
            err_b.items().iter().any(|d| d.code == "E-SSA-GLOBAL"),
            "expected E-SSA-GLOBAL for Case B, got: {err_b:?}"
        );

        // Case C: weak TLS def + weak non-TLS def
        let m_wk_tls = make_mod("m1", Linkage::Weak, def_init(), true);
        let m_wk_plain = make_mod("m2", Linkage::Weak, def_init(), false);
        let err_c = link_ssa_modules("linked", &[m_wk_tls, m_wk_plain])
            .expect_err("mixed weak TLS/non-TLS defs must fail");
        assert!(
            err_c.items().iter().any(|d| d.code == "E-SSA-GLOBAL"),
            "expected E-SSA-GLOBAL for Case C, got: {err_c:?}"
        );

        // Case D: matching TLS decl + TLS def succeeds and stays TLS
        let m_decl_tls2 = make_mod("m1", Linkage::ExternDecl, GlobalInit::Extern, true);
        let m_def_tls2 = make_mod("m2", Linkage::External, def_init(), true);
        let ok = link_ssa_modules("linked", &[m_decl_tls2, m_def_tls2])
            .expect("matching TLS decl/def must succeed");
        assert_eq!(ok.thread_local_globals().len(), 1);
    }

    // TEST-V2-W11-11D-COV-IR-LINK-01
    #[test]
    fn test_v2_w11_11d_cov_linker_dup_external_global_and_func() {
        use crate::ssa::builder::SsaModuleBuilder;
        use crate::ssa::inst::Linkage;
        use crate::ssa::module::{GlobalData, GlobalInit};
        use crate::ssa::types::SsaTypeTable;
        use crate::ssa::verify::verify_ssa;

        let make_g = |mname: &str, ty, init| {
            let mut b = SsaModuleBuilder::new(mname, "x86_64-unknown-linux-gnu");
            b.add_global(GlobalData {
                name: "dup_g".to_owned(),
                ty,
                linkage: Linkage::External,
                is_const: false,
                align: 4,
                section: None,
                init,
                span: None,
            });
            verify_ssa(b.finish()).expect("valid mod")
        };
        let m1 = make_g(
            "m1",
            SsaTypeTable::I32,
            GlobalInit::Int {
                ty: SsaTypeTable::I32,
                value: 1,
            },
        );
        let m2 = make_g(
            "m2",
            SsaTypeTable::I32,
            GlobalInit::Int {
                ty: SsaTypeTable::I32,
                value: 2,
            },
        );
        let err_dup = link_ssa_modules("linked", &[m1, m2]).expect_err("dup external global");
        assert!(
            err_dup.items().iter().any(|d| d.code == "E-SSA-LINK-DUP"),
            "expected E-SSA-LINK-DUP, got {err_dup:?}"
        );

        let m_i32 = make_g(
            "m3",
            SsaTypeTable::I32,
            GlobalInit::Int {
                ty: SsaTypeTable::I32,
                value: 1,
            },
        );
        let m_i64 = make_g(
            "m4",
            SsaTypeTable::I64,
            GlobalInit::Int {
                ty: SsaTypeTable::I64,
                value: 1,
            },
        );
        let err_ty = link_ssa_modules("linked", &[m_i32, m_i64]).expect_err("global type mismatch");
        assert!(
            err_ty.items().iter().any(|d| d.code == "E-SSA-GLOBAL"),
            "expected E-SSA-GLOBAL, got {err_ty:?}"
        );
    }

    // TEST-V2-W12-12A-LINKER-TLS-01
    #[test]
    fn test_v2_w12_12a_linker_alias_tls_crosscheck() {
        use crate::ssa::arena::{Arena, FuncId, GlobalId, SymbolRef};
        use crate::ssa::inst::Linkage;
        use crate::ssa::module::{GlobalData, GlobalInit, SsaFunction, SymbolAlias};

        let make_global = |name: &str, linkage: Linkage, init: GlobalInit| GlobalData {
            name: name.to_owned(),
            ty: SsaTypeTable::I32,
            linkage,
            init,
            align: 4,
            is_const: false,
            section: None,
            span: None,
        };
        let def_init = || GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 1,
        };

        // Case A: weak TLS global `x` vs strong alias `x -> plain_y` (non-TLS) => E-SSA-GLOBAL
        let mut d1 = SsaModuleData::new("m1", "x86_64-unknown-linux-gnu");
        let gx1 = GlobalId(
            d1.globals
                .alloc(make_global("x", Linkage::Weak, def_init())),
        );
        d1.thread_local_globals.insert(gx1);
        let m1 = verify_ssa(SsaModule::from_data(d1)).expect("m1");
        let mut d2 = SsaModuleData::new("m2", "x86_64-unknown-linux-gnu");
        let gy2 = GlobalId(
            d2.globals
                .alloc(make_global("plain_y", Linkage::External, def_init())),
        );
        d2.aliases.push(SymbolAlias {
            name: "x".to_owned(),
            target: SymbolRef::Global(gy2),
            linkage: Linkage::External,
            span: None,
        });
        let m2 = verify_ssa(SsaModule::from_data(d2)).expect("m2");
        let err_a = link_ssa_modules("la", &[m1, m2]).expect_err("TLS weak vs non-TLS alias");
        assert!(
            err_a.items().iter().any(|d| d.code == "E-SSA-GLOBAL"),
            "{err_a:?}"
        );

        // Case B: weak non-TLS global `x` vs strong alias `x -> tls_y` (TLS) => E-SSA-GLOBAL
        let mut d3 = SsaModuleData::new("m3", "x86_64-unknown-linux-gnu");
        let _gx3 = GlobalId(
            d3.globals
                .alloc(make_global("x", Linkage::Weak, def_init())),
        );
        let m3 = verify_ssa(SsaModule::from_data(d3)).expect("m3");
        let mut d4 = SsaModuleData::new("m4", "x86_64-unknown-linux-gnu");
        let gy4 = GlobalId(
            d4.globals
                .alloc(make_global("tls_y", Linkage::External, def_init())),
        );
        d4.thread_local_globals.insert(gy4);
        d4.aliases.push(SymbolAlias {
            name: "x".to_owned(),
            target: SymbolRef::Global(gy4),
            linkage: Linkage::External,
            span: None,
        });
        let m4 = verify_ssa(SsaModule::from_data(d4)).expect("m4");
        let err_b = link_ssa_modules("lb", &[m3, m4]).expect_err("non-TLS weak vs TLS alias");
        assert!(
            err_b.items().iter().any(|d| d.code == "E-SSA-GLOBAL"),
            "{err_b:?}"
        );

        // Case C: TLS global `x` vs alias `x -> fn_target` (Func) => E-SSA-GLOBAL
        let mut d5 = SsaModuleData::new("m5", "x86_64-unknown-linux-gnu");
        let gx5 = GlobalId(
            d5.globals
                .alloc(make_global("x", Linkage::Weak, def_init())),
        );
        d5.thread_local_globals.insert(gx5);
        let m5 = verify_ssa(SsaModule::from_data(d5)).expect("m5");
        let mut d6 = SsaModuleData::new("m6", "x86_64-unknown-linux-gnu");
        let mut fn_blocks = Arena::new();
        let entry_bb = crate::ssa::arena::BlockId(fn_blocks.alloc(crate::ssa::module::SsaBlock {
            name: "entry".to_owned(),
            insts: Vec::new(),
            term: crate::ssa::inst::Term::Ret(None),
        }));
        let fid = FuncId(d6.functions.alloc(SsaFunction {
            name: "fn_target".to_owned(),
            linkage: Linkage::External,
            calling_conv: crate::ssa::inst::CallingConv::C,
            params: Vec::new(),
            ret_ty: SsaTypeTable::VOID,
            variadic: false,
            section: None,
            is_declaration: false,
            is_noreturn: false,
            inline_hint: crate::ssa::module::InlineHint::None,
            values: Arena::new(),
            blocks: fn_blocks,
            entry: Some(entry_bb),
            debug_subprogram: None,
            span: None,
        }));
        d6.aliases.push(SymbolAlias {
            name: "x".to_owned(),
            target: SymbolRef::Func(fid),
            linkage: Linkage::External,
            span: None,
        });
        let m6 = verify_ssa(SsaModule::from_data(d6)).expect("m6");
        let err_c = link_ssa_modules("lc", &[m5, m6]).expect_err("TLS global vs func alias");
        assert!(
            err_c.items().iter().any(|d| d.code == "E-SSA-GLOBAL"),
            "{err_c:?}"
        );

        // Case D: weak TLS global `x` overridden by strong TLS alias `x -> tls_y` succeeds,
        // and overridden `gw.slot` (downgraded to ExternDecl) does NOT leak into thread_local_globals.
        let mut d7 = SsaModuleData::new("m7", "x86_64-unknown-linux-gnu");
        let gx7 = GlobalId(
            d7.globals
                .alloc(make_global("x", Linkage::Weak, def_init())),
        );
        d7.thread_local_globals.insert(gx7);
        let m7 = verify_ssa(SsaModule::from_data(d7)).expect("m7");
        let mut d8 = SsaModuleData::new("m8", "x86_64-unknown-linux-gnu");
        let gy8 = GlobalId(
            d8.globals
                .alloc(make_global("tls_y", Linkage::External, def_init())),
        );
        d8.thread_local_globals.insert(gy8);
        d8.aliases.push(SymbolAlias {
            name: "x".to_owned(),
            target: SymbolRef::Global(gy8),
            linkage: Linkage::External,
            span: None,
        });
        let m8 = verify_ssa(SsaModule::from_data(d8)).expect("m8");
        let ok = link_ssa_modules("ld", &[m7, m8]).expect("matching TLS alias override");
        let x_slot = ok
            .globals()
            .iter()
            .find_map(|(id, g)| (g.name == "x").then_some(GlobalId(id)))
            .expect("x slot");
        let y_slot = ok
            .globals()
            .iter()
            .find_map(|(id, g)| (g.name == "tls_y").then_some(GlobalId(id)))
            .expect("tls_y slot");
        assert!(
            !ok.thread_local_globals().contains(&x_slot),
            "overridden weak TLS ExternDecl slot must not leak into thread_local_globals"
        );
        assert!(ok.thread_local_globals().contains(&y_slot));

        // Case E: TLS ExternDecl `x` vs weak alias `x -> plain_y` => E-SSA-GLOBAL
        let mut d9 = SsaModuleData::new("m9", "x86_64-unknown-linux-gnu");
        let gx9 = GlobalId(d9.globals.alloc(make_global(
            "x",
            Linkage::ExternDecl,
            GlobalInit::Extern,
        )));
        d9.thread_local_globals.insert(gx9);
        let m9 = verify_ssa(SsaModule::from_data(d9)).expect("m9");
        let mut d10 = SsaModuleData::new("m10", "x86_64-unknown-linux-gnu");
        let gy10 = GlobalId(d10.globals.alloc(make_global(
            "plain_y",
            Linkage::External,
            def_init(),
        )));
        d10.aliases.push(SymbolAlias {
            name: "x".to_owned(),
            target: SymbolRef::Global(gy10),
            linkage: Linkage::Weak,
            span: None,
        });
        let m10 = verify_ssa(SsaModule::from_data(d10)).expect("m10");
        let err_e = link_ssa_modules("le", &[m9, m10]).expect_err("TLS extern vs weak plain alias");
        assert!(
            err_e.items().iter().any(|d| d.code == "E-SSA-GLOBAL"),
            "{err_e:?}"
        );
    }

    // TEST-V2-W12-12A-FIX-02
    #[test]
    fn test_v2_w12_12a_fix_linker_used_internal_alias_rename() {
        use std::collections::BTreeSet;

        use crate::ssa::arena::{GlobalId, SymbolRef};
        use crate::ssa::inst::Linkage;
        use crate::ssa::module::{GlobalInit, SymbolAlias};

        let make_global = |name: &str, linkage: Linkage| crate::ssa::module::GlobalData {
            name: name.to_owned(),
            ty: SsaTypeTable::I32,
            align: 4,
            is_const: false,
            section: None,
            linkage,
            init: GlobalInit::Int {
                ty: SsaTypeTable::I32,
                value: 1,
            },
            span: None,
        };

        // Module 0: internal alias `a_int` marked linker-used.
        let mut d0 = SsaModuleData::new("m0", "x86_64-unknown-linux-gnu");
        let g0 = GlobalId(d0.globals.alloc(make_global("g_a", Linkage::Internal)));
        d0.aliases.push(SymbolAlias {
            name: "a_int".to_owned(),
            target: SymbolRef::Global(g0),
            linkage: Linkage::Internal,
            span: None,
        });
        d0.linker_used_symbols.insert("a_int".to_owned());
        let m0 = verify_ssa(SsaModule::from_data(d0)).expect("m0");

        // Module 1: colliding internal alias `a_int` marked linker-used.
        let mut d1 = SsaModuleData::new("m1", "x86_64-unknown-linux-gnu");
        let g1 = GlobalId(d1.globals.alloc(make_global("g_a", Linkage::Internal)));
        d1.aliases.push(SymbolAlias {
            name: "a_int".to_owned(),
            target: SymbolRef::Global(g1),
            linkage: Linkage::Internal,
            span: None,
        });
        d1.linker_used_symbols.insert("a_int".to_owned());
        let m1 = verify_ssa(SsaModule::from_data(d1)).expect("m1");

        // Module 2: reserves `__utiny_int_0_a_int` (forcing collision-suffix rename in Pass 3)
        // and defines an external alias `a_int` marked linker-used.
        let mut d2 = SsaModuleData::new("m2", "x86_64-unknown-linux-gnu");
        let _reserved = GlobalId(
            d2.globals
                .alloc(make_global("__utiny_int_0_a_int", Linkage::External)),
        );
        let g2 = GlobalId(d2.globals.alloc(make_global("g_ext", Linkage::External)));
        d2.aliases.push(SymbolAlias {
            name: "a_int".to_owned(),
            target: SymbolRef::Global(g2),
            linkage: Linkage::External,
            span: None,
        });
        d2.linker_used_symbols.insert("a_int".to_owned());
        let m2 = verify_ssa(SsaModule::from_data(d2)).expect("m2");

        let linked = link_ssa_modules("la_used", &[m0, m1, m2])
            .expect("internal aliases in linker_used_symbols must rename and verify cleanly");
        let alias_names: BTreeSet<&str> =
            linked.aliases().iter().map(|a| a.name.as_str()).collect();
        assert!(
            alias_names.contains("__utiny_int_0_1_a_int"),
            "{alias_names:?}"
        );
        assert!(
            alias_names.contains("__utiny_int_1_a_int"),
            "{alias_names:?}"
        );
        assert!(alias_names.contains("a_int"), "{alias_names:?}");
        assert_eq!(
            linked.linker_used_symbols(),
            &BTreeSet::from([
                "__utiny_int_0_1_a_int".to_owned(),
                "__utiny_int_1_a_int".to_owned(),
                "a_int".to_owned(),
            ]),
            "linker_used_symbols must carry the exact Pass 3 renamed internal alias names"
        );
    }
}

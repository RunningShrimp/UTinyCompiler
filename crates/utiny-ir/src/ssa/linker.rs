//! Cross-module SSA IR v3 linker powered solely by `IrRewriter`.

use std::collections::{BTreeMap, BTreeSet};

use utiny_base::diagnostic::Diagnostic;
use utiny_base::diagnostic_bag::DiagnosticBag;

use crate::ssa::arena::{FuncId, GlobalId, TypeId};
use crate::ssa::inst::{CallingConv, Linkage};
use crate::ssa::module::{SsaModule, SsaModuleData, Verified};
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
    owner: (usize, u32),
}

struct FuncWinner {
    slot: FuncId,
    linkage: Linkage,
    sig: (Vec<TypeId>, TypeId, bool, CallingConv),
    owner: (usize, u32),
}

/// Links verified SSA modules into a single verified module, isolating
/// `Linkage::Internal` symbols without collision, enforcing linkage precedence
/// (`External > Weak > ExternDecl`, first-writer-wins on ties), checking
/// cross-module types/signatures, and relocating every winner through `IrRewriter`.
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

    // Reserve every non-internal name upfront so alpha-renamed Internal symbols can never collide.
    let mut reserved_globals: BTreeSet<String> = modules
        .iter()
        .flat_map(|m| m.globals().iter().map(|(_, g)| g))
        .filter(|g| g.linkage != Linkage::Internal)
        .map(|g| g.name.clone())
        .collect();
    let mut reserved_funcs: BTreeSet<String> = modules
        .iter()
        .flat_map(|m| m.functions().iter().map(|(_, f)| f))
        .filter(|f| f.linkage != Linkage::Internal)
        .map(|f| f.name.clone())
        .collect();

    // Pass 1: allocate slots and pick exact winning (mod_idx, raw_id) entries.
    let mut global_maps: Vec<Vec<GlobalId>> = Vec::with_capacity(modules.len());
    let mut global_winners: BTreeMap<String, GlobalWinner> = BTreeMap::new();
    let mut global_owners: BTreeMap<GlobalId, (usize, u32)> = BTreeMap::new();
    for (mod_idx, m) in modules.iter().enumerate() {
        let mut gmap = Vec::with_capacity(m.globals().len());
        for (raw_gid, g) in m.globals().iter() {
            let remapped_ty = type_maps[mod_idx][g.ty.0 as usize];
            let gid = if g.linkage == Linkage::Internal {
                let mut cloned = g.clone();
                cloned.name = fresh_internal_name(mod_idx, &g.name, &mut reserved_globals);
                let id = GlobalId(out.globals.alloc(cloned));
                global_owners.insert(id, (mod_idx, raw_gid));
                id
            } else {
                resolve_global_slot(
                    &mut out,
                    &mut global_winners,
                    g,
                    remapped_ty,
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
                cloned.name = fresh_internal_name(mod_idx, &f.name, &mut reserved_funcs);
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
    for w in func_winners.values() {
        func_owners.insert(w.slot, w.owner);
    }
    if bag.has_errors() {
        return Err(bag);
    }

    // Pass 2: relocate EVERY winning global (incl. ExternDecl) and function via IrRewriter.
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
        rewrite_function(&mut reloc, &mut relocated);
        *out.functions.get_mut(dst_fid.0).unwrap() = relocated;
    }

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
        Linkage::ExternDecl => 0,
        Linkage::Weak => 1,
        Linkage::External => 2,
        Linkage::Internal => 0,
    }
}

fn resolve_global_slot(
    out: &mut SsaModuleData,
    winners: &mut BTreeMap<String, GlobalWinner>,
    g: &crate::ssa::module::GlobalData,
    remapped_ty: TypeId,
    owner: (usize, u32),
    bag: &mut DiagnosticBag,
) -> GlobalId {
    if let Some(w) = winners.get_mut(&g.name) {
        if w.ty != remapped_ty {
            bag.push_boxed(Diagnostic::ir_invalid(
                "E-SSA-GLOBAL",
                "link",
                format!("global `{}` type mismatch across modules", g.name),
                "declare matching types for cross-module globals",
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

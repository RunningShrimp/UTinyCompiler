//! Cross-module SSA IR v3 linker powered solely by `IrRewriter`.

use std::collections::BTreeMap;

use utiny_base::diagnostic::Diagnostic;
use utiny_base::diagnostic_bag::DiagnosticBag;

use crate::ssa::arena::{FuncId, GlobalId, TypeId};
use crate::ssa::inst::Linkage;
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

/// Links verified SSA modules into a single verified module, alpha-renaming
/// `Linkage::Internal` symbols for TU isolation and relocating every type,
/// global, and function reference through `IrRewriter`.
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
    let mut type_maps: Vec<Vec<TypeId>> = Vec::with_capacity(modules.len());
    for m in modules {
        type_maps.push(merge_types(&mut out.types, m.types()));
    }

    // First pass: allocate global & function slots and resolve External / Weak / ExternDecl.
    let mut global_maps: Vec<Vec<GlobalId>> = Vec::with_capacity(modules.len());
    let mut ext_globals: BTreeMap<String, (GlobalId, Linkage)> = BTreeMap::new();
    for (mod_idx, m) in modules.iter().enumerate() {
        let mut gmap = Vec::with_capacity(m.globals().len());
        for (_, g) in m.globals().iter() {
            let gid = match g.linkage {
                Linkage::Internal => {
                    let mut cloned = g.clone();
                    cloned.name = format!("__utiny_int_{mod_idx}_{}", g.name);
                    GlobalId(out.globals.alloc(cloned))
                }
                Linkage::External | Linkage::Weak | Linkage::ExternDecl => {
                    resolve_global_slot(&mut out, &mut ext_globals, g, &mut bag)
                }
            };
            gmap.push(gid);
        }
        global_maps.push(gmap);
    }

    let mut func_maps: Vec<Vec<FuncId>> = Vec::with_capacity(modules.len());
    let mut ext_funcs: BTreeMap<String, (FuncId, Linkage)> = BTreeMap::new();
    for (mod_idx, m) in modules.iter().enumerate() {
        let mut fmap = Vec::with_capacity(m.functions().len());
        for (_, f) in m.functions().iter() {
            let fid = match f.linkage {
                Linkage::Internal => {
                    let mut cloned = f.clone();
                    cloned.name = format!("__utiny_int_{mod_idx}_{}", f.name);
                    FuncId(out.functions.alloc(cloned))
                }
                Linkage::External | Linkage::Weak | Linkage::ExternDecl => {
                    resolve_func_slot(&mut out, &mut ext_funcs, f, &mut bag)
                }
            };
            fmap.push(fid);
        }
        func_maps.push(fmap);
    }
    if bag.has_errors() {
        return Err(bag);
    }

    // Second pass: relocate every winning global and function body via IrRewriter.
    for (mod_idx, m) in modules.iter().enumerate() {
        let mut reloc = Relocator {
            type_map: &type_maps[mod_idx],
            func_map: &func_maps[mod_idx],
            global_map: &global_maps[mod_idx],
        };
        for (raw_gid, src_g) in m.globals().iter() {
            let dst_gid = global_maps[mod_idx][raw_gid as usize];
            let keep_name = out
                .globals
                .get(dst_gid.0)
                .map(|g| g.name.clone())
                .unwrap_or_default();
            if src_g.linkage == Linkage::Internal
                || out.globals.get(dst_gid.0).is_some_and(|d| {
                    d.linkage == src_g.linkage && !matches!(src_g.linkage, Linkage::ExternDecl)
                })
            {
                let mut relocated = src_g.clone();
                relocated.name = keep_name;
                rewrite_global(&mut reloc, &mut relocated);
                if let Some(slot) = out.globals.get_mut(dst_gid.0) {
                    *slot = relocated;
                }
            }
        }
        for (raw_fid, src_f) in m.functions().iter() {
            let dst_fid = func_maps[mod_idx][raw_fid as usize];
            let keep_name = out
                .functions
                .get(dst_fid.0)
                .map(|f| f.name.clone())
                .unwrap_or_default();
            let should_write = src_f.linkage == Linkage::Internal
                || out.functions.get(dst_fid.0).is_some_and(|d| {
                    d.linkage == src_f.linkage
                        && (src_f.linkage == Linkage::ExternDecl || !src_f.is_declaration)
                });
            if should_write {
                let mut relocated = src_f.clone();
                relocated.name = keep_name;
                rewrite_function(&mut reloc, &mut relocated);
                if let Some(slot) = out.functions.get_mut(dst_fid.0) {
                    *slot = relocated;
                }
            }
        }
    }

    verify_ssa(SsaModule::from_data(out))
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
            // Verified type tables are acyclic, so remaining entries cannot occur.
            break;
        }
    }
    map.into_iter()
        .map(|opt| opt.unwrap_or(SsaTypeTable::VOID))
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

fn resolve_global_slot(
    out: &mut SsaModuleData,
    table: &mut BTreeMap<String, (GlobalId, Linkage)>,
    g: &crate::ssa::module::GlobalData,
    bag: &mut DiagnosticBag,
) -> GlobalId {
    if let Some((existing_id, existing_link)) = table.get_mut(&g.name) {
        match (*existing_link, g.linkage) {
            (Linkage::External, Linkage::External) => {
                bag.push_boxed(Diagnostic::ir_invalid(
                    "E-SSA-LINK-DUP",
                    "link",
                    format!("duplicate external global symbol `{}`", g.name),
                    "mark TU-local globals as Internal or Weak",
                ));
            }
            (Linkage::ExternDecl, new_l @ (Linkage::External | Linkage::Weak))
            | (Linkage::Weak, new_l @ Linkage::External) => {
                *existing_link = new_l;
                if let Some(slot) = out.globals.get_mut(existing_id.0) {
                    slot.linkage = new_l;
                }
            }
            _ => {}
        }
        return *existing_id;
    }
    let gid = GlobalId(out.globals.alloc(g.clone()));
    table.insert(g.name.clone(), (gid, g.linkage));
    gid
}

fn resolve_func_slot(
    out: &mut SsaModuleData,
    table: &mut BTreeMap<String, (FuncId, Linkage)>,
    f: &crate::ssa::module::SsaFunction,
    bag: &mut DiagnosticBag,
) -> FuncId {
    if let Some((existing_id, existing_link)) = table.get_mut(&f.name) {
        match (*existing_link, f.linkage) {
            (Linkage::External, Linkage::External) => {
                bag.push_boxed(Diagnostic::ir_invalid(
                    "E-SSA-LINK-DUP",
                    "link",
                    format!("duplicate external function symbol `{}`", f.name),
                    "mark TU-local functions as Internal or Weak",
                ));
            }
            (Linkage::ExternDecl, new_l @ (Linkage::External | Linkage::Weak))
            | (Linkage::Weak, new_l @ Linkage::External) => {
                *existing_link = new_l;
                if let Some(slot) = out.functions.get_mut(existing_id.0) {
                    slot.linkage = new_l;
                    slot.is_declaration = f.is_declaration;
                }
            }
            _ => {}
        }
        return *existing_id;
    }
    let fid = FuncId(out.functions.alloc(f.clone()));
    table.insert(f.name.clone(), (fid, f.linkage));
    fid
}

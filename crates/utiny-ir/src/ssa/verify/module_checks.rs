//! Module-level SSA verifier checks: ABI layouts, visibility, used symbols, aliases, and globals.

use std::collections::{BTreeMap, BTreeSet};

use utiny_abi::TargetSpec;
use utiny_base::diagnostic_bag::DiagnosticBag;

use crate::ssa::arena::{SymbolRef, TypeId};
use crate::ssa::inst::Linkage;
use crate::ssa::module::{GlobalData, GlobalInit, SsaModuleData, SymbolVisibility};
use crate::ssa::types::{SsaType, SsaTypeTable};

use super::{err, int_fits, valid_align};

pub(super) fn verify_abi_layouts(
    data: &SsaModuleData,
    target: &TargetSpec,
    bag: &mut DiagnosticBag,
) {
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

pub(super) fn verify_symbol_visibilities(data: &SsaModuleData, bag: &mut DiagnosticBag) {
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

pub(super) fn verify_used_symbols(data: &SsaModuleData, bag: &mut DiagnosticBag) {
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
    for &gid in &data.thread_local_globals {
        if data.globals.get(gid.0).is_none() {
            err(
                bag,
                "E-SSA-GLOBAL",
                format!(
                    "thread_local_globals references out-of-bounds global g{}",
                    gid.0
                ),
                "only mark valid GlobalId entries as thread_local",
            );
        }
    }
    if !data.linker_used_symbols.is_empty() {
        let known_names: BTreeSet<&str> = data
            .globals
            .iter()
            .map(|(_, g)| g.name.as_str())
            .chain(data.functions.iter().map(|(_, f)| f.name.as_str()))
            .chain(data.aliases.iter().map(|a| a.name.as_str()))
            .collect();
        for name in &data.linker_used_symbols {
            if name.is_empty() || name.bytes().any(|b| b == 0 || b.is_ascii_whitespace()) {
                err(
                    bag,
                    "E-SSA-GLOBAL",
                    format!("linker_used_symbols contains invalid symbol name `{name}`"),
                    "only record valid non-empty symbol names in linker_used_symbols",
                );
            } else if !known_names.contains(name.as_str()) {
                err(
                    bag,
                    "E-SSA-GLOBAL",
                    format!("linker_used_symbols references unknown symbol `{name}`"),
                    "only add globals, functions, or aliases declared in the module",
                );
            }
        }
    }
}

pub(super) fn verify_aliases(data: &SsaModuleData, bag: &mut DiagnosticBag) {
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

pub(super) fn verify_globals(data: &SsaModuleData, bag: &mut DiagnosticBag) {
    let mut names = BTreeSet::new();
    for (raw_gid, g) in data.globals.iter() {
        if !names.insert(g.name.as_str()) {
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

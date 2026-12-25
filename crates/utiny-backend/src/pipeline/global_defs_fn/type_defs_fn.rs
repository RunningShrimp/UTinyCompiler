//! N-03 (2026-12-18): C definitions for the nominal types (struct/union/
//! enum) that the module-level data definitions reference. The entry-less C
//! text never carried source-level aggregate definitions before: the LIR is
//! scalar-only and function bodies touch aggregates through scalar memory
//! ops, so a file-scope struct object had no type to spell and the emitted C
//! could not compile. The definitions are re-rendered from the IR type table
//! (field order, member types, bitfield widths) and laid out by the cc that
//! compiles the emitted C — the same compiler family that produces the
//! clang reference object.

use std::collections::{BTreeMap, BTreeSet};

use utiny_core::diagnostic::DiagnosticResult;
use utiny_ir::v2::types::{TypeId, TypeKind, TypeTable};

use super::c_render_fn::{c_decl, tag_name};
use super::dynamic_init;
use super::global_const::GlobalDefIR;
use super::type_flex_fn::{flex_member_decl, is_packed};

/// The struct/union/enum C definitions every data definition's type needs:
/// enum definitions first (scalar-complete, no dependencies), forward
/// declarations for all struct/union tags (pointer cycles), then the
/// struct/union definitions in topological by-value order with a
/// deterministic TypeId tie-break.
pub(super) fn render_type_defs(
    table: &TypeTable,
    defs: &[GlobalDefIR],
    lits: &[GlobalDefIR],
) -> DiagnosticResult<Vec<String>> {
    let mut wanted: BTreeMap<TypeId, TypeKind> = BTreeMap::new();
    for d in defs.iter().chain(lits.iter()) {
        collect_nominals(table, d.content_ty, &mut wanted)?;
    }
    let mut lines = Vec::new();
    let mut defined: BTreeSet<TypeId> = BTreeSet::new();
    for (&id, kind) in &wanted {
        if let TypeKind::Enum { variants, .. } = kind {
            lines.push(enum_def(table, id, variants)?);
            defined.insert(id);
        }
    }
    let mut deps: BTreeMap<TypeId, BTreeSet<TypeId>> = BTreeMap::new();
    for &id in wanted.keys() {
        let mut set = BTreeSet::new();
        by_value_deps(table, id, &wanted, &mut set);
        deps.insert(id, set);
    }
    for (&id, kind) in &wanted {
        if matches!(kind, TypeKind::Struct { .. } | TypeKind::Union { .. }) {
            lines.push(format!("{} {};", keyword(kind), tag_name(table, id)?));
            // W9M-3: an incomplete record has no definition to render — its
            // forward declaration above is all the C text needs.
            if is_incomplete(kind) {
                defined.insert(id);
            }
        } else {
            defined.insert(id);
        }
    }
    let remaining: Vec<TypeId> = wanted
        .keys()
        .copied()
        .filter(|id| !defined.contains(id))
        .collect();
    let mut pending = remaining;
    while !pending.is_empty() {
        let mut progressed = false;
        let mut still = Vec::new();
        for id in pending {
            let ready = deps
                .get(&id)
                .map(|d| d.iter().all(|dep| defined.contains(dep)))
                .unwrap_or(true);
            if ready {
                let kind = wanted
                    .get(&id)
                    .ok_or_else(|| dynamic_init("a nominal type missing from the type table"))?;
                lines.push(agg_def(table, id, kind)?);
                defined.insert(id);
                progressed = true;
            } else {
                still.push(id);
            }
        }
        if !progressed {
            return Err(dynamic_init(
                "a struct/union definition cycle that by-value embedding cannot express",
            ));
        }
        pending = still;
    }
    Ok(lines)
}

fn keyword(kind: &TypeKind) -> &'static str {
    match kind {
        TypeKind::Union { .. } => "union",
        _ => "struct",
    }
}

/// An incomplete record (W9M-3): the frontend's placeholder carries no field
/// and no size (`incomplete_record_ir_fn`). The mark survives the linker's
/// digest normalization, which rewrites `def_digest` only.
fn is_incomplete(kind: &TypeKind) -> bool {
    match kind {
        TypeKind::Struct { fields, size, .. } => fields.is_empty() && *size == 0,
        TypeKind::Union { fields, size, .. } => fields.is_empty() && *size == 0,
        _ => false,
    }
}

fn enum_def(
    table: &TypeTable,
    id: TypeId,
    variants: &[(String, i128)],
) -> DiagnosticResult<String> {
    let mut text = format!("enum {} {{", tag_name(table, id)?);
    for (name, value) in variants {
        text.push_str(&format!("\n    {name} = {value},"));
    }
    text.push_str("\n};");
    Ok(text)
}

fn agg_def(table: &TypeTable, id: TypeId, kind: &TypeKind) -> DiagnosticResult<String> {
    let mut text = format!("{} {} {{", keyword(kind), tag_name(table, id)?);
    let mut packed = false;
    match kind {
        TypeKind::Struct {
            fields,
            align,
            flex_member,
            ..
        } => {
            packed = is_packed(table, fields, *align);
            for (idx, f) in fields.iter().enumerate() {
                // An embedded (C11 anonymous) member gets a synthesized
                // member name: same offset, same size, ISO C11 text.
                let member = if f.embedded {
                    format!("m_{idx}")
                } else {
                    f.name.clone()
                };
                let decl = c_decl(table, f.ty, &member)?;
                let bf = match &f.bitfield {
                    Some(b) => format!(" : {}", b.bit_width),
                    None => String::new(),
                };
                text.push_str(&format!("\n    {decl}{bf};"));
            }
            if let Some(flex) = flex_member {
                let decl = flex_member_decl(table, flex)?;
                text.push_str(&format!("\n    {decl};"));
            }
        }
        TypeKind::Union { fields, .. } => {
            for f in fields {
                let decl = c_decl(table, f.ty, &f.name)?;
                text.push_str(&format!("\n    {decl};"));
            }
        }
        _ => {
            return Err(dynamic_init(
                "an aggregate definition over a non-aggregate type",
            ));
        }
    }
    if packed {
        text.push_str("\n} __attribute__((packed));");
    } else {
        text.push_str("\n};");
    }
    Ok(text)
}

/// Nominal types reachable from `ty` (through fields, array elements,
/// pointer targets and function signatures), keyed by their resolved id.
fn collect_nominals(
    table: &TypeTable,
    ty: TypeId,
    out: &mut BTreeMap<TypeId, TypeKind>,
) -> DiagnosticResult<()> {
    let resolved = table.unwrap_named(ty);
    let Some(kind) = table.get(resolved) else {
        return Err(dynamic_init("an out-of-bounds type id"));
    };
    match kind {
        TypeKind::Struct {
            fields,
            flex_member,
            ..
        } => {
            if out.insert(resolved, kind.clone()).is_none() {
                for f in fields {
                    collect_nominals(table, f.ty, out)?;
                }
                if let Some(flex) = flex_member {
                    collect_nominals(table, flex.elem, out)?;
                }
            }
        }
        TypeKind::Union { fields, .. } => {
            if out.insert(resolved, kind.clone()).is_none() {
                for f in fields {
                    collect_nominals(table, f.ty, out)?;
                }
            }
        }
        TypeKind::Enum { .. } => {
            out.insert(resolved, kind.clone());
        }
        TypeKind::Array { elem, .. } => collect_nominals(table, *elem, out)?,
        TypeKind::Pointer { target, .. } => collect_nominals(table, *target, out)?,
        TypeKind::Func {
            params, results, ..
        } => {
            for p in params.iter().chain(results.iter()) {
                collect_nominals(table, *p, out)?;
            }
        }
        TypeKind::Named { underlying, .. } => collect_nominals(table, *underlying, out)?,
        _ => {}
    }
    Ok(())
}

/// The nominal ids `id` embeds by value (struct/union fields and
/// array-of-aggregate elements); pointer targets only need the forward
/// declarations above.
fn by_value_deps(
    table: &TypeTable,
    ty: TypeId,
    wanted: &BTreeMap<TypeId, TypeKind>,
    deps: &mut BTreeSet<TypeId>,
) {
    let resolved = table.unwrap_named(ty);
    let Some(kind) = table.get(resolved) else {
        return;
    };
    match kind {
        TypeKind::Struct {
            fields,
            flex_member,
            ..
        } => {
            // Embedding another nominal by value needs its full definition
            // first; the type itself is not its own dependency.
            if resolved != ty && wanted.contains_key(&resolved) {
                deps.insert(resolved);
            }
            for f in fields {
                by_value_deps(table, f.ty, wanted, deps);
            }
            if let Some(flex) = flex_member {
                by_value_deps(table, flex.elem, wanted, deps);
            }
        }
        TypeKind::Union { fields, .. } => {
            if resolved != ty && wanted.contains_key(&resolved) {
                deps.insert(resolved);
            }
            for f in fields {
                by_value_deps(table, f.ty, wanted, deps);
            }
        }
        TypeKind::Array { elem, .. } => by_value_deps(table, *elem, wanted, deps),
        TypeKind::Named { underlying, .. } => by_value_deps(table, *underlying, wanted, deps),
        _ => {}
    }
}

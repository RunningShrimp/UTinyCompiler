//! W9M-3 (2026-12-19): static initializers that reference an extern
//! interface object (C11 6.9.2 — declared in this TU, defined in another
//! one; kernel `__ADDRESSABLE`: `static void *x = &(__SCT__apic_call_read);`).
//!
//! `build_global_init_function` binds those cells to ordinary slots first,
//! so the initializer lowering is unchanged. This pass then rewrites the
//! entry block: the binding triples disappear and every read of such a slot
//! becomes a `GlobalCell` at the point of use. The run carries no slot of
//! the interface object (a const segment stays self-contained when the LIR
//! replays it), and the backend tells the two kinds of cell apart by shape
//! alone: a module owns a cell through exactly one shape — `Local(slot)`,
//! `GlobalCell`, `StoreLocal(slot)` with one and the same slot.

use super::*;
use utiny_ir::v2::types::TypeId;

/// An interface object's cell as the init function bound it: name, pointer
/// type and source span.
type InterfaceCell = (String, TypeId, SourceSpan);

/// The non-owned objects the owned globals' initializers name, in the order
/// the initializers declare them: extern-interface declarations and globals
/// owned by another init chunk. Their binding triples are rewritten into bare
/// `GlobalCell`s at point of use, so they never become TU-defined.
pub(super) fn referenced_cells<'a>(
    owned: &[&'a GlobalVarDecl],
    globals: &'a [GlobalVarDecl],
) -> Vec<&'a GlobalVarDecl> {
    let owned_names: BTreeSet<&str> = owned.iter().map(|gv| gv.name.as_str()).collect();
    let mut refs: Vec<&'a GlobalVarDecl> = Vec::new();
    for gv in owned {
        let Some(init_toks) = gv.init_tokens.as_ref() else {
            continue;
        };
        for tok in init_toks {
            let TokenKind::Ident(name) = &tok.kind else {
                continue;
            };
            if owned_names.contains(name.as_str()) {
                continue;
            }
            let dep = globals
                .iter()
                .find(|g| !g.is_extern_interface && g.name == *name)
                .or_else(|| {
                    globals
                        .iter()
                        .find(|g| g.is_extern_interface && g.name == *name)
                });
            if let Some(dep) = dep {
                if !refs.iter().any(|r| r.name == dep.name) {
                    refs.push(dep);
                }
            }
        }
    }
    refs
}

/// Binds every interface object of `refs` to a slot at the top of the init
/// function and returns those slots keyed by cell.
pub(super) fn bind_interface_refs(
    lowerer: &mut BodyLowerer,
    refs: &[&GlobalVarDecl],
) -> C11Result<BTreeMap<usize, InterfaceCell>> {
    let mut cells = BTreeMap::new();
    for gv in refs {
        let cell_ptr_ty = C11Type::Pointer {
            target: Box::new(gv.ty.clone()),
            quals: Qualifiers::default(),
        };
        let cell_ptr_ir = lowerer.env.intern_ir(&cell_ptr_ty);
        let slot = lowerer.alloc_persistent_slot(&cell_ptr_ty, gv.span.clone())?;
        let source = lowerer.span(&gv.span);
        lowerer.emit(InstructionV2::GlobalCell {
            name: gv.name.clone(),
            ptr_ty: cell_ptr_ir,
            source: source.clone(),
        });
        lowerer.emit(InstructionV2::StoreLocal(slot));
        lowerer.scopes[0].insert(
            gv.name.clone(),
            Local::new(
                slot,
                gv.ty.clone(),
                gv.quals,
                true,
                false,
                true,
                gv.span.clone(),
                InitState::Initialized,
            ),
        );
        cells.insert(slot, (gv.name.clone(), cell_ptr_ir, source));
    }
    Ok(cells)
}

/// Rewrites the init entry block: drops the binding triples of `cells` and
/// replaces every read of such a slot by a `GlobalCell` at the point of use.
pub(super) fn rewrite_interface_refs(
    insts: Vec<InstructionV2>,
    cells: &BTreeMap<usize, InterfaceCell>,
) -> Vec<InstructionV2> {
    if cells.is_empty() {
        return insts;
    }
    let mut out: Vec<InstructionV2> = Vec::with_capacity(insts.len());
    let mut i = 0;
    while i < insts.len() {
        if let InstructionV2::Local(slot, _) = &insts[i] {
            let is_binding = cells.get(slot).is_some_and(|(name, _, _)| {
                matches!(insts.get(i + 1), Some(InstructionV2::GlobalCell { name: n, .. }) if n == name)
                    && matches!(insts.get(i + 2), Some(InstructionV2::StoreLocal(s)) if s == slot)
            });
            if is_binding {
                i += 3;
                continue;
            }
        }
        match &insts[i] {
            InstructionV2::LoadLocal(slot) if cells.contains_key(slot) => {
                let (name, ptr_ty, source) = &cells[slot];
                // No `Local` may sit right before a reference — that is the
                // owned-cell shape — so the declarations at the end of `out`
                // are re-emitted after it.
                let first_parked = out
                    .iter()
                    .rposition(|inst| !matches!(inst, InstructionV2::Local(..)))
                    .map_or(0, |pos| pos + 1);
                let parked = out.split_off(first_parked);
                out.push(InstructionV2::GlobalCell {
                    name: name.clone(),
                    ptr_ty: *ptr_ty,
                    source: source.clone(),
                });
                out.extend(parked);
            }
            inst => out.push(inst.clone()),
        }
        i += 1;
    }
    out
}

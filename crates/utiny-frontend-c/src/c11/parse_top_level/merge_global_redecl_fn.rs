//! Same-name file-scope redeclarations denote ONE object (N-01f, 2026-12-18).
//!
//! C11 6.2.7: two declarations of the same identifier with compatible types
//! at file scope refer to the same entity. Before this merge every
//! redeclaration pushed its own `GlobalVarDecl`, and the by-name maps in
//! `order_globals_fn` (BTreeMap collect: the LAST entry for a name wins) let
//! a later declaration shadow an earlier one:
//!
//! - `const unsigned char tbl[] = {1,2,3}; extern typeof(tbl) tbl;` (the
//!   kernel `EXPORT_SYMBOL` expansion, include/linux/export.h
//!   `__EXPORT_SYMBOL`: `extern typeof(sym) sym;` followed by
//!   `__ADDRESSABLE(sym)`'s static `&sym` initializer) demoted the
//!   definition to an extern interface: `build_global_init_function`
//!   filtered it out of the init-segment run, so `&tbl[0]` in a sibling
//!   static initializer failed name resolution (E-C11-DECLARATION "unknown
//!   identifier") and the emitted object no longer defined the symbol.
//! - an initializer-less redeclaration also replaced the visible entry in
//!   `env.global_var_types`, so later references saw the redeclaration's
//!   type instead of the definition's.
//!
//! Merge rules (one entry per name, storage winner first):
//! 1. A declaration WITH an initializer is the definition (C11 6.9.2) and
//!    replaces any earlier declaration of the name, keeping its position so
//!    downstream ordering stays stable.
//! 2. When an earlier definition exists, every later initializer-less
//!    declaration is absorbed: the definition stays authoritative.
//! 3. Without initializers: a tentative definition replaces an earlier
//!    extern interface (C11 6.9.2p3); two tentative definitions keep the
//!    pre-existing last-wins behavior; an extern interface never replaces
//!    storage or another interface declaration. When the storage winner
//!    carries the unsized fallback length and the other declaration states
//!    a longer one with the same element type, the composite keeps the
//!    longer known length (C11 6.2.7).

use super::*;

/// Merges `incoming` into `globals`: if no entry carries the name yet the
/// declaration is pushed, otherwise the surviving entry is updated in place
/// and its (authoritative) type is returned, so `env.global_var_types`
/// keeps referring to the same object instead of the redeclaration.
pub(super) fn merge_global_redecl(
    globals: &mut Vec<GlobalVarDecl>,
    mut incoming: GlobalVarDecl,
) -> C11Type {
    let Some(pos) = globals.iter().position(|g| g.name == incoming.name) else {
        let ty = incoming.ty.clone();
        globals.push(incoming);
        return ty;
    };
    let existing_defines = globals[pos].init_tokens.is_some();
    let incoming_defines = incoming.init_tokens.is_some();
    if existing_defines && !incoming_defines {
        // Rule 2: absorb the redeclaration into the definition (C11 6.9.2).
        return globals[pos].ty.clone();
    }
    if incoming_defines {
        // Rule 1: the (re)definition wins over any earlier declaration of
        // the name (declaration-before-definition order, C11 6.9.2).
        let ty = incoming.ty.clone();
        globals[pos] = incoming;
        return ty;
    }
    // Rule 3: neither declaration carries an initializer.
    let existing_is_interface = globals[pos].is_extern_interface;
    let incoming_is_interface = incoming.is_extern_interface;
    if existing_is_interface && !incoming_is_interface {
        // A tentative definition adds storage after an extern interface
        // declaration (C11 6.9.2p3); the composite type keeps a length the
        // interface stated (C11 6.2.7).
        incoming.ty = compose_known_array_len(incoming.ty, globals[pos].ty.clone());
        let ty = incoming.ty.clone();
        globals[pos] = incoming;
        return ty;
    }
    if !existing_is_interface && !incoming_is_interface {
        // Two tentative definitions of one object: pre-existing downstream
        // semantics were last-wins; keep them (compatible types denote one
        // entity, C11 6.2.7); the composite keeps the longer known length.
        let composed = compose_known_array_len(incoming.ty.clone(), globals[pos].ty.clone());
        globals[pos].ty = composed;
        let ty = globals[pos].ty.clone();
        globals[pos] = incoming;
        return ty;
    }
    // An extern interface never replaces storage or another interface.
    globals[pos].ty.clone()
}

/// C11 6.2.7 composite for array lengths: when the storage-winning entry
/// carries the unsized fallback (the length-1 placeholder the `[ ]` parse
/// path stores for an initializer-less unsized array) and the other
/// declaration states a longer length with the same element type, the
/// composite keeps the longer known length.
fn compose_known_array_len(winner: C11Type, loser: C11Type) -> C11Type {
    if let (C11Type::Array(w_elem, 1), C11Type::Array(l_elem, l_len)) = (&winner, &loser) {
        if *l_len > 1 && **w_elem == **l_elem {
            return C11Type::Array(w_elem.clone(), *l_len);
        }
    }
    winner
}

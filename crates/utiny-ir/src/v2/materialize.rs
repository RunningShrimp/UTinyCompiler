//! Route C lazy materialization (design
//! `docs/architecture/py3-route-c-lazy-materialization-design-2026-12-11.md` §3.2).
//!
//! The artifact carries lazifiable prelude bodies in `ProgramIrV2::lazy_functions`
//! with `__lazy:<key>` stubs at their main-table slots. Execution requires real
//! bodies, so a caller that intends to *run* the program materializes first:
//! every stub slot is swapped for its side-table body and the whole program is
//! re-verified — the side-table bodies were stored, never verified, and the
//! R4 promise "only verified IR executes" is preserved by re-running the full
//! verifier after the swap. Read-only consumers (`check`/`graph`/`query`) keep
//! seeing the compact stub layout.

use std::collections::BTreeMap;

use utiny_core::diagnostic::{Diagnostic, DiagnosticResult};

use crate::v2::{ProgramIrV2, VerifiedIrV2, verify_ir_v2};

/// Replaces every `__lazy:<key>` stub with its side-table body and re-verifies
/// the whole program. Idempotent: a program without stubs (or with an empty
/// side table) comes back unchanged-and-reverified.
pub fn materialize_lazy_functions(verified: VerifiedIrV2) -> DiagnosticResult<VerifiedIrV2> {
    let mut program = verified.program;
    let profile = verified.language_profile.clone();
    if program.lazy_functions.is_empty() {
        return reverify(program, profile);
    }
    let table = std::mem::take(&mut program.lazy_functions);
    for function in &mut program.functions {
        let Some(key) = function.name.strip_prefix("__lazy:") else {
            continue;
        };
        let body = table.get(key).ok_or_else(|| {
            Diagnostic::project_config(
                "E-IR-LAZY-STUB",
                format!("lazy stub `{}` has no side-table body", function.name),
                "the artifact payload is inconsistent; rebuild the program",
            )
        })?;
        *function = body.clone();
    }
    // Cross-check: no stub is left pointing at a body that never landed, and
    // every instruction still references valid function indexes (the swap is
    // slot-in-place, so indexes are untouched by construction).
    debug_assert!(no_stubs(&program));
    program.lazy_functions = BTreeMap::new();
    reverify(program, profile)
}

fn reverify(program: ProgramIrV2, profile: String) -> DiagnosticResult<VerifiedIrV2> {
    verify_ir_v2(program, &profile)
}

fn no_stubs(program: &ProgramIrV2) -> bool {
    program
        .functions
        .iter()
        .all(|f| !f.name.starts_with("__lazy:"))
}

/// True when the program still carries lazy stubs in its main table — the VM
/// entry points reject such programs with `E-VM-LAZY-UNMATERIALIZED` so a
/// caller can never execute half-materialized IR.
pub fn has_lazy_stubs(program: &ProgramIrV2) -> bool {
    !no_stubs(program) || !program.lazy_functions.is_empty()
}

/// Shared entry guard for the VM execute family.
pub(super) fn ensure_materialized(program: &ProgramIrV2) -> DiagnosticResult<()> {
    if has_lazy_stubs(program) {
        return Err(Diagnostic::project_config(
            "E-VM-LAZY-UNMATERIALIZED",
            "program still carries lazy stubs; call materialize_lazy_functions before executing",
            "run the program through the driver, which materializes lazy bodies automatically",
        ));
    }
    Ok(())
}

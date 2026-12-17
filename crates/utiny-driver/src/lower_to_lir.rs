use utiny_core::diagnostic::Diagnostic;
use utiny_core::project::{C11_PROFILE, EntrySignaturePolicy, GO1_PROFILE, lookup_profile};
use utiny_ir::v2::lift_v1::lift_v1_program_to_v2;
use utiny_ir::v2::verify_ir_v2;

use crate::artifact_io::DiagnosticReport;
use crate::outcomes::CompiledProgram;

/// Wraps one diagnostic in the driver report shape used by every lowering failure.
fn report(diagnostic: Box<Diagnostic>) -> DiagnosticReport {
    DiagnosticReport {
        exit_code: 1,
        diagnostics: vec![*diagnostic],
        sources: std::collections::BTreeMap::new(),
        suppressed_cascade_count: 0,
        truncated_total: None,
    }
}

/// Lowers a verified IR v2 program to SSA LIR and verifies every lowered
/// function (0.8 Phase 2 P2-2). Unsupported constructs surface as ordinary
/// pure-compiler diagnostics, so `utiny --explain E-LIR-*` keeps working.
pub fn lower_to_lir(
    program: &utiny_ir::v2::VerifiedIrV2,
) -> Result<Vec<utiny_lir::LirFunction>, DiagnosticReport> {
    // Route C (design 2026-12-11): lower real bodies — swap lazy side-table
    // stubs in and re-verify before lowering.
    let program = &utiny_ir::v2::materialize_lazy_functions(program.clone()).map_err(report)?;
    let funcs = utiny_lir::lower::lower_program_to_lir(program).map_err(report)?;
    for f in &funcs {
        utiny_lir::verify_lir_ssa(f).map_err(report)?;
    }
    Ok(funcs)
}

/// Lowers a built program to SSA LIR whichever IR version it carries.
///
/// IR v1 programs (the C0 and Go0 profile generations) cross the documented
/// `utiny_ir::v2::lift_v1` bridge first, because LIR is defined over IR v2.
/// The bridge belongs to the lowering path only: `CompiledProgram` still
/// exposes the v1 program, so the 0.1 artifact format and v1 VM execution keep
/// their compatibility contract.
///
/// `language_profile` selects the v2 counterpart used for structural
/// verification of the lifted program; a v2 program was already verified by the
/// compiler pipeline, so the argument is unused on that branch.
pub fn lower_compiled_program_to_lir(
    program: &CompiledProgram,
    language_profile: &str,
) -> Result<Vec<utiny_lir::LirFunction>, DiagnosticReport> {
    match program {
        CompiledProgram::V2(verified) => lower_to_lir(verified),
        CompiledProgram::V1(verified) => {
            let counterpart = lift_verification_profile(language_profile).ok_or_else(|| {
                report(Diagnostic::project_config(
                    "E-IR-PROFILE",
                    "the v1 language profile has no registered v2 counterpart",
                    "register the profile's v2 generation before lowering v1 programs to LIR",
                ))
            })?;
            let lifted = lift_v1_program_to_v2(verified.program().clone()).map_err(report)?;
            let verified = verify_ir_v2(lifted, counterpart).map_err(report)?;
            lower_to_lir(&verified)
        }
    }
}

/// Picks the registered v2 profile that shares the v1 profile's entry policy.
/// The lifted program keeps every instruction's overflow mode, so the v2
/// profile is needed only for its entry-signature contract: C0 (`I32Return`)
/// pairs with `c11/0.2`, Go0 (`UnitReturn`) with `go1/0.2`.
fn lift_verification_profile(language_profile: &str) -> Option<&'static str> {
    match lookup_profile(language_profile)?.entry_policy {
        EntrySignaturePolicy::I32Return => Some(C11_PROFILE),
        EntrySignaturePolicy::UnitReturn | EntrySignaturePolicy::AnyScalarOrUnit => {
            Some(GO1_PROFILE)
        }
        // asm-cpp (`AsmUnit`) has no v1 counterpart and no LIR lowering:
        // assembly text never reaches the mid end (FEAT-F-04).
        EntrySignaturePolicy::AsmUnit => None,
    }
}

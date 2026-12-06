use utiny_core::diagnostic::Diagnostic;

use crate::artifact_io::DiagnosticReport;

/// Lowers a verified IR v2 program to SSA LIR and verifies every lowered
/// function (0.8 Phase 2 P2-2). Unsupported constructs surface as ordinary
/// pure-compiler diagnostics, so `utiny --explain E-LIR-*` keeps working.
pub fn lower_to_lir(
    program: &utiny_ir::v2::VerifiedIrV2,
) -> Result<Vec<utiny_lir::LirFunction>, DiagnosticReport> {
    let report = |d: Box<Diagnostic>| DiagnosticReport {
        exit_code: 1,
        diagnostics: vec![*d],
        sources: std::collections::BTreeMap::new(),
        suppressed_cascade_count: 0,
        truncated_total: None,
    };
    let funcs = utiny_lir::lower::lower_program_to_lir(program).map_err(report)?;
    for f in &funcs {
        utiny_lir::verify_lir_ssa(f).map_err(report)?;
    }
    Ok(funcs)
}

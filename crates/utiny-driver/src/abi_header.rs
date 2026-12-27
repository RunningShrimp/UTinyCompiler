//! The "utiny abi header" entry point: one deterministic header for a modular
//! v2 or SSA IR v3 project (SPEC-ABI-001 section 4.6, ABI-LAYOUT-08).

use crate::workspace::ProjectInput;
use utiny_base::diagnostic::Diagnostic;
use utiny_ir::ssa::link_ssa_modules;

use crate::artifact_io::{CommandError, DiagnosticReport};
use crate::compile::analyze_any_with_session;
use crate::session::Session;

impl Session {
    /// Renders the deterministic utiny_abi.h header for a modular v2/v3 project.
    ///
    /// Whole-project profiles carry no per-module export list, so they fail with
    /// E-ABI-HEADER-UNSUPPORTED instead of guessing an export set.
    pub fn abi_header(&self, input: &ProjectInput) -> Result<String, DiagnosticReport> {
        let mut cache = self.cache_access(input);
        let (_snapshot_id, _analyzed, _warnings, sources, modules, ssa_modules) =
            analyze_any_with_session(self, input, false, &mut cache)
                .map_err(DiagnosticReport::from)?;
        if !ssa_modules.is_empty() {
            let linked = if ssa_modules.len() == 1 {
                ssa_modules.into_iter().next().expect("single module")
            } else {
                link_ssa_modules(&input.manifest.language_profile, &ssa_modules).map_err(|bag| {
                    DiagnosticReport {
                        exit_code: 1,
                        diagnostics: bag.items().to_vec(),
                        sources: sources.clone(),
                        suppressed_cascade_count: 0,
                        truncated_total: None,
                    }
                })?
            };
            let ssa_hdr = utiny_backend_llvm::emit_ssa_c_header(&linked)
                .map_err(|diagnostic| DiagnosticReport::from(CommandError::Invalid(diagnostic)))?;
            if modules.is_empty() {
                return Ok(ssa_hdr);
            }
            let v2_hdr = utiny_backend::abi_header::emit_abi_header_for_modules(&modules)
                .map_err(|diagnostic| DiagnosticReport::from(CommandError::Invalid(diagnostic)))?;
            return Ok(format!("{ssa_hdr}\n{v2_hdr}"));
        }
        if modules.is_empty() {
            return Err(DiagnosticReport::from(CommandError::Invalid(
                header_unsupported(&input.manifest.language_profile),
            )));
        }
        utiny_backend::abi_header::emit_abi_header_for_modules(&modules)
            .map_err(|diagnostic| DiagnosticReport::from(CommandError::Invalid(diagnostic)))
    }
}

fn header_unsupported(profile: &str) -> Box<Diagnostic> {
    Diagnostic::project_config(
        "E-ABI-HEADER-UNSUPPORTED",
        format!(
            "language profile {profile:?} compiles as one whole program and carries no per-module export list; utiny_abi.h is generated from verified modules"
        ),
        "use a modular profile such as c, c11/0.3, or c23/0.4",
    )
}

//! The "utiny abi header" entry point: one deterministic header for a modular
//! v2 project (SPEC-ABI-001 section 4.6, ABI-LAYOUT-08).

use utiny_core::diagnostic::Diagnostic;
use utiny_core::project::ProjectInput;

use crate::artifact_io::{CommandError, DiagnosticReport};
use crate::compile::analyze_any_with_session;
use crate::session::Session;

impl Session {
    /// Renders the deterministic utiny_abi.h header for a modular v2 project.
    ///
    /// Whole-project profiles carry no per-module export list, so they fail with
    /// E-ABI-HEADER-UNSUPPORTED instead of guessing an export set.
    pub fn abi_header(&self, input: &ProjectInput) -> Result<String, DiagnosticReport> {
        let mut cache = self.cache_access(input);
        let (_snapshot_id, _analyzed, _warnings, _sources, modules) =
            analyze_any_with_session(self, input, false, &mut cache)
                .map_err(DiagnosticReport::from)?;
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
        "use a modular v2 profile such as c11/0.3, c23/0.4 or minilang/0.1",
    )
}

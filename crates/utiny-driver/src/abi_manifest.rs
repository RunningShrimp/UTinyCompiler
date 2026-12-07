//! The "utiny abi dump" entry point: the deterministic utiny.abi.v1 manifest
//! of a modular v2 project (SPEC-ABI-001 ABI-SYM-09).

use utiny_core::diagnostic::Diagnostic;
use utiny_core::project::ProjectInput;

use crate::artifact_io::{CommandError, DiagnosticReport};
use crate::compile::analyze_any_with_session;
use crate::session::Session;

impl Session {
    /// Renders the deterministic ABI manifest for a modular v2 project.
    ///
    /// Whole-project profiles carry no per-module export list, so they fail with
    /// E-ABI-MANIFEST-UNSUPPORTED instead of guessing an export set.
    pub fn abi_manifest(&self, input: &ProjectInput) -> Result<String, DiagnosticReport> {
        let mut cache = self.cache_access(input);
        let (_snapshot_id, _analyzed, _warnings, _sources, modules) =
            analyze_any_with_session(self, input, false, &mut cache)
                .map_err(DiagnosticReport::from)?;
        if modules.is_empty() {
            return Err(DiagnosticReport::from(CommandError::Invalid(
                manifest_unsupported(&input.manifest.language_profile),
            )));
        }
        utiny_backend::abi_manifest::emit_abi_manifest(&modules)
            .map_err(|diagnostic| DiagnosticReport::from(CommandError::Invalid(diagnostic)))
    }
}

fn manifest_unsupported(profile: &str) -> Box<Diagnostic> {
    Diagnostic::project_config(
        "E-ABI-MANIFEST-UNSUPPORTED",
        format!(
            "language profile {profile:?} compiles as one whole program and carries no per-module export list; the ABI manifest is generated from verified modules"
        ),
        "use a modular v2 profile such as c11/0.3, c23/0.4 or minilang/0.1",
    )
}

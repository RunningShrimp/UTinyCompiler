//! `Session::graph` — first-class dependency graph assembly (`utiny.graph.v1`),
//! split out of `session.rs` to stay under the layout ratchet.

use crate::workspace::ProjectInput;
use utiny_base::diagnostic::Diagnostic;

use crate::analyze::workspace_utf8_map;
use crate::artifact_io::{CommandError, DiagnosticReport};
use crate::diagnostics;
use crate::graph::{self, DependencyGraph};
use crate::session::Session;

impl Session {
    /// Builds the first-class dependency graph (`utiny.graph.v1`) for a project.
    pub fn graph(&self, input: &ProjectInput) -> Result<DependencyGraph, DiagnosticReport> {
        let ws = input
            .capture_workspace_with_registry(self.registry())
            .map_err(|d| DiagnosticReport::from(CommandError::Invalid(d)))?;
        let sources = workspace_utf8_map(&ws);
        let profile = input.manifest.language_profile.as_str();
        match graph::build_dependency_graph_with_registry(self.registry(), profile, &ws) {
            Ok(g) => {
                if !g.cycles.is_empty() {
                    let mut d = *Diagnostic::project_config(
                        "E-DEP-CYCLE",
                        format!("dependency graph contains cycles: {:?}", g.cycles),
                        "break the circular import between the listed modules",
                    );
                    d.stage = "import".to_owned();
                    d.anchor = Some(format!("cycle:{:?}", g.cycles));
                    if let Some(frontend) = self.registry().get(profile) {
                        diagnostics::enrich_diagnostics_for_profile(
                            std::slice::from_mut(&mut d),
                            &ws.snapshot,
                            Some(profile),
                            |diag, s| frontend.build_suggestion(diag, s),
                        );
                    }
                    return Err(DiagnosticReport {
                        exit_code: 1,
                        diagnostics: vec![d],
                        sources,
                        suppressed_cascade_count: 0,
                        truncated_total: None,
                    });
                }
                Ok(g)
            }
            Err(bag) => {
                let mut finalized = bag.finalize_with_options(&sources, self.deny_warnings());
                if let Some(frontend) = self.registry().get(profile) {
                    diagnostics::enrich_diagnostics_for_profile(
                        &mut finalized.diagnostics,
                        &ws.snapshot,
                        Some(profile),
                        |d, s| frontend.build_suggestion(d, s),
                    );
                }
                Err(DiagnosticReport {
                    exit_code: 1,
                    diagnostics: finalized.diagnostics,
                    sources,
                    suppressed_cascade_count: finalized.suppressed_cascade_count,
                    truncated_total: finalized
                        .truncation
                        .truncated
                        .then_some(finalized.truncation.total_count),
                })
            }
        }
    }
}

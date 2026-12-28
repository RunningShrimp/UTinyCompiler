//! The "utiny abi header" entry point: one deterministic header for a modular
//! v2 or SSA IR v3 project (SPEC-ABI-001 section 4.6, ABI-LAYOUT-08).

use crate::workspace::ProjectInput;
use utiny_abi::{
    ABI_ID, ABI_VERSION, AbiHeaderFunc, AbiHeaderManifest, AbiHeaderParam, emit_c_header,
};
use utiny_base::diagnostic::Diagnostic;
use utiny_frontends::spi::BridgeAbiSurface;
use utiny_ir::ssa::link_ssa_modules;

use crate::artifact_io::{CommandError, DiagnosticReport};
use crate::compile::analyze_any_with_session_full;
use crate::session::Session;

impl Session {
    /// Renders the deterministic utiny_abi.h header for a modular v2/v3 or NativeBridge project.
    ///
    /// Whole-project profiles carry no per-module export list, so they fail with
    /// E-ABI-HEADER-UNSUPPORTED instead of guessing an export set.
    pub fn abi_header(&self, input: &ProjectInput) -> Result<String, DiagnosticReport> {
        if self
            .registry()
            .lookup_descriptor(&input.manifest.language_profile)
            .is_some_and(|d| !d.supports_workspace_manifest)
        {
            return Err(DiagnosticReport::from(CommandError::Invalid(
                header_unsupported(&input.manifest.language_profile),
            )));
        }
        let mut cache = self.cache_access(input);
        let full = analyze_any_with_session_full(self, input, false, &mut cache)
            .map_err(DiagnosticReport::from)?;
        let bridge_funcs = collect_bridge_header_funcs(&full.abi_surfaces);
        if !full.ssa_modules.is_empty() {
            let linked = if full.ssa_modules.len() == 1 {
                full.ssa_modules.into_iter().next().expect("single module")
            } else {
                link_ssa_modules(&input.manifest.language_profile, &full.ssa_modules).map_err(
                    |bag| DiagnosticReport {
                        exit_code: 1,
                        diagnostics: bag.items().to_vec(),
                        sources: full.sources.clone(),
                        suppressed_cascade_count: 0,
                        truncated_total: None,
                    },
                )?
            };
            let mut manifest = utiny_backend_llvm::emit_ssa_c_header_manifest(&linked)
                .map_err(|diagnostic| DiagnosticReport::from(CommandError::Invalid(diagnostic)))?;
            if !bridge_funcs.is_empty() {
                manifest.functions.extend(bridge_funcs);
                manifest.functions.sort_by(|a, b| a.symbol.cmp(&b.symbol));
            }
            let ssa_hdr = emit_c_header(&manifest);
            if full.modules.is_empty() {
                return Ok(ssa_hdr);
            }
            let v2_hdr = utiny_backend::abi_header::emit_abi_header_for_modules(&full.modules)
                .map_err(|diagnostic| DiagnosticReport::from(CommandError::Invalid(diagnostic)))?;
            return Ok(format!("{ssa_hdr}\n{v2_hdr}"));
        }
        if !full.abi_surfaces.is_empty() && full.modules.is_empty() {
            let target_triple = input
                .workspace
                .as_ref()
                .and_then(|w| w.target_triple.clone())
                .unwrap_or_else(|| crate::parallel::host_default_triple().to_owned());
            let manifest = AbiHeaderManifest {
                include_guard: "UTINY_ABI_H".to_owned(),
                abi_id: ABI_ID.to_owned(),
                abi_version: ABI_VERSION.to_owned(),
                target_triple,
                types: Vec::new(),
                functions: bridge_funcs,
            };
            return Ok(emit_c_header(&manifest));
        }
        if full.modules.is_empty() {
            return Err(DiagnosticReport::from(CommandError::Invalid(
                header_unsupported(&input.manifest.language_profile),
            )));
        }
        utiny_backend::abi_header::emit_abi_header_for_modules(&full.modules)
            .map_err(|diagnostic| DiagnosticReport::from(CommandError::Invalid(diagnostic)))
    }
}

fn collect_bridge_header_funcs(surfaces: &[BridgeAbiSurface]) -> Vec<AbiHeaderFunc> {
    let mut funcs = Vec::new();
    for surface in surfaces {
        for exp in &surface.exports {
            if !exp.is_exported || exp.is_hidden {
                continue;
            }
            let return_type = exp
                .ret
                .as_ref()
                .map(|r| r.c_spelling.clone())
                .unwrap_or_else(|| "void".to_owned());
            let params = exp
                .params
                .iter()
                .enumerate()
                .map(|(idx, p)| AbiHeaderParam {
                    name: format!("arg{idx}"),
                    c_type: p.c_spelling.clone(),
                })
                .collect();
            funcs.push(AbiHeaderFunc {
                symbol: exp.symbol.clone(),
                return_type,
                params,
            });
        }
    }
    funcs.sort_by(|a, b| a.symbol.cmp(&b.symbol));
    funcs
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

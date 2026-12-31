//! ABI export entry points: `utiny abi header` (`utiny_abi.h`, SPEC-ABI-001 §4.6 /
//! ABI-LAYOUT-08) and `utiny abi dump` (`utiny.abi.v1` manifest, ABI-SYM-09).

use utiny_abi::{
    ABI_ID, ABI_VERSION, AbiHeaderFunc, AbiHeaderManifest, AbiHeaderParam, emit_c_header,
};
use utiny_base::diagnostic::Diagnostic;
use utiny_base::source::digest_bytes;
use utiny_frontends::spi::BridgeAbiSurface;
use utiny_ir::ssa::{
    FloatKind, Linkage, SsaModule, SsaType, SsaTypeTable, TypeId, Verified, link_ssa_modules,
};

use crate::artifact_io::{CommandError, DiagnosticReport};
use crate::compile::analyze_any_with_session_full;
use crate::session::Session;
use crate::workspace::ProjectInput;

impl Session {
    /// Renders the deterministic utiny_abi.h header for a modular SSA IR v3 or NativeBridge project.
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
        let full = analyze_any_with_session_full(self, input, &mut cache)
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
            return Ok(emit_c_header(&manifest));
        }
        if !full.abi_surfaces.is_empty() {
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
        Err(DiagnosticReport::from(CommandError::Invalid(
            header_unsupported(&input.manifest.language_profile),
        )))
    }

    /// Renders the deterministic ABI manifest for a modular SSA IR v3 or NativeBridge project.
    pub fn abi_manifest(&self, input: &ProjectInput) -> Result<String, DiagnosticReport> {
        if self
            .registry()
            .lookup_descriptor(&input.manifest.language_profile)
            .is_some_and(|d| !d.supports_workspace_manifest)
        {
            return Err(DiagnosticReport::from(CommandError::Invalid(
                manifest_unsupported(&input.manifest.language_profile),
            )));
        }
        let mut cache = self.cache_access(input);
        let full = analyze_any_with_session_full(self, input, &mut cache)
            .map_err(DiagnosticReport::from)?;
        if !full.ssa_modules.is_empty() || !full.abi_surfaces.is_empty() {
            return Ok(emit_ssa_and_bridge_abi_manifest(
                &full.ssa_modules,
                &full.abi_surfaces,
            ));
        }
        Err(DiagnosticReport::from(CommandError::Invalid(
            manifest_unsupported(&input.manifest.language_profile),
        )))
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

struct ManifestEntry {
    symbol: String,
    params: Vec<String>,
    results: Vec<String>,
    layout_digest: String,
}

pub(crate) fn ssa_type_key(tt: &SsaTypeTable, ty: TypeId) -> String {
    match tt.get(ty) {
        Some(SsaType::Void) => "void".to_owned(),
        Some(SsaType::Int { bits }) => format!("i{bits}"),
        Some(SsaType::Float(FloatKind::F32)) => "f32".to_owned(),
        Some(SsaType::Float(FloatKind::F64)) => "f64".to_owned(),
        Some(SsaType::Float(FloatKind::F80)) => "f80".to_owned(),
        Some(SsaType::Ptr) => "ptr".to_owned(),
        Some(SsaType::Array { elem, len }) => format!("[{};{len}]", ssa_type_key(tt, *elem)),
        Some(SsaType::Struct { fields, packed, .. }) => {
            let inner: Vec<String> = fields.iter().map(|&f| ssa_type_key(tt, f)).collect();
            let p = if *packed { "packed:" } else { "" };
            format!("{p}struct{{{}}}", inner.join(","))
        }
        Some(SsaType::Func {
            params,
            ret,
            variadic,
        }) => {
            let ps: Vec<String> = params.iter().map(|&p| ssa_type_key(tt, p)).collect();
            let v = if *variadic { ",..." } else { "" };
            format!("fn({}{v})->{}", ps.join(","), ssa_type_key(tt, *ret))
        }
        None => format!("t{}", ty.0),
    }
}

fn emit_ssa_and_bridge_abi_manifest(
    modules: &[SsaModule<Verified>],
    abi_surfaces: &[BridgeAbiSurface],
) -> String {
    let mut entries = Vec::new();
    for module in modules {
        let tt = module.types();
        for (_, func) in module.functions().iter() {
            if func.is_declaration || !matches!(func.linkage, Linkage::External | Linkage::Weak) {
                continue;
            }
            let params: Vec<String> = func.params.iter().map(|p| ssa_type_key(tt, p.ty)).collect();
            let results = if matches!(tt.get(func.ret_ty), Some(SsaType::Void)) {
                Vec::new()
            } else {
                vec![ssa_type_key(tt, func.ret_ty)]
            };
            let preimage = format!("utiny.abi.v1|{}|{}", params.join(","), results.join(","));
            entries.push(ManifestEntry {
                symbol: func.name.clone(),
                params,
                results,
                layout_digest: digest_bytes(preimage.as_bytes()),
            });
        }
        for (_, global) in module.globals().iter() {
            if !matches!(global.linkage, Linkage::External | Linkage::Weak)
                || matches!(global.init, utiny_ir::ssa::GlobalInit::Extern)
            {
                continue;
            }
            let ty_key = ssa_type_key(tt, global.ty);
            let preimage = format!("utiny.abi.v1|global|{ty_key}");
            entries.push(ManifestEntry {
                symbol: global.name.clone(),
                params: Vec::new(),
                results: vec![ty_key],
                layout_digest: digest_bytes(preimage.as_bytes()),
            });
        }
    }
    for surface in abi_surfaces {
        for exp in &surface.exports {
            if !exp.is_exported || exp.is_hidden {
                continue;
            }
            let params: Vec<String> = exp.params.iter().map(|p| p.key.trim().to_owned()).collect();
            let results = match exp.ret.as_ref().map(|r| r.key.trim()) {
                None | Some("") | Some("void") => Vec::new(),
                Some(key) => vec![key.to_owned()],
            };
            let preimage = format!("utiny.abi.v1|{}|{}", params.join(","), results.join(","));
            entries.push(ManifestEntry {
                symbol: exp.symbol.clone(),
                params,
                results,
                layout_digest: digest_bytes(preimage.as_bytes()),
            });
        }
    }
    entries.sort_by(|a, b| a.symbol.cmp(&b.symbol));
    let mut out = String::from(
        "{\n  \"abi\": \"utiny.abi.v1\",\n  \"abi_version\": \"1.0\",\n  \"symbols\": [\n",
    );
    for (idx, entry) in entries.iter().enumerate() {
        let params_json = entry
            .params
            .iter()
            .map(|p| serde_json::to_string(p).expect("string JSON serialization"))
            .collect::<Vec<_>>()
            .join(", ");
        let results_json = entry
            .results
            .iter()
            .map(|r| serde_json::to_string(r).expect("string JSON serialization"))
            .collect::<Vec<_>>()
            .join(", ");
        let symbol_json = serde_json::to_string(&entry.symbol).expect("symbol JSON serialization");
        let digest_json =
            serde_json::to_string(&entry.layout_digest).expect("digest JSON serialization");
        out.push_str("    {\n");
        out.push_str(&format!("      \"symbol\": {symbol_json},\n"));
        out.push_str(&format!("      \"params\": [{params_json}],\n"));
        out.push_str(&format!("      \"results\": [{results_json}],\n"));
        out.push_str(&format!("      \"layout_digest\": {digest_json}\n"));
        out.push_str(if idx + 1 == entries.len() {
            "    }\n"
        } else {
            "    },\n"
        });
    }
    out.push_str("  ]\n}\n");
    out
}

fn manifest_unsupported(profile: &str) -> Box<Diagnostic> {
    Diagnostic::project_config(
        "E-ABI-MANIFEST-UNSUPPORTED",
        format!(
            "language profile {profile:?} compiles as one whole program and carries no per-module export list; the ABI manifest is generated from verified modules"
        ),
        "use a modular profile such as c, c11/0.3, or c23/0.4",
    )
}

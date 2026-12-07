use utiny_core::abi::{is_valid_c_symbol, reserved_export_prefix};

use super::*;

#[derive(Debug, Clone)]
pub struct VerifiedModuleIrV2 {
    module: ModuleIrV2,
}

impl VerifiedModuleIrV2 {
    pub fn module(&self) -> &ModuleIrV2 {
        &self.module
    }
}

pub fn verify_module_ir_v2(module: ModuleIrV2) -> DiagnosticResult<VerifiedModuleIrV2> {
    if module.target != TARGET_VM64_V2 {
        return Err(mod_err(
            "E-IR-TARGET",
            "module target must be utiny-vm64-v2",
        ));
    }
    if !lookup_profile(&module.language_profile).is_some_and(|d| d.ir_version == IrVersion::V2) {
        return Err(mod_err(
            "E-MOD-FORMAT",
            "unsupported module language profile",
        ));
    }
    if module.data_model_version != DATA_MODEL_VERSION
        || module.type_rules_version != TYPE_RULES_VERSION
        || module.numeric_semantics_version != NUMERIC_SEMANTICS_VERSION
    {
        return Err(mod_err("E-IR-DIGEST", "module semantics version mismatch"));
    }
    module.local_type_table.validate()?;
    if module.interface_digest != module.compute_interface_digest() {
        return Err(mod_err(
            "E-MOD-DIGEST",
            "module interface_digest does not match exported signatures",
        ));
    }
    for exp in &module.exports {
        if exp.is_public && !exp.is_hidden {
            if let Some(prefix) = reserved_export_prefix(&exp.symbol) {
                return Err(abi_mod_err(
                    "E-ABI-SYMBOL-RESERVED",
                    &format!(
                        "public export symbol {:?} uses the reserved prefix {prefix:?} (ABI-SYM-02)",
                        exp.symbol
                    ),
                    "rename the export; utiny_, utiny_rt_ and llvm. are reserved for compiler and runtime helpers",
                ));
            }
            if !is_valid_c_symbol(&exp.symbol) {
                return Err(abi_mod_err(
                    "E-ABI-SYMBOL-INVALID",
                    &format!(
                        "public export symbol {:?} is not a valid C identifier (ABI-SYM-01)",
                        exp.symbol
                    ),
                    "rename the export to match [A-Za-z_][A-Za-z0-9_]{0,254}",
                ));
            }
            for (index, &param) in exp.params.iter().enumerate() {
                if let Some((align, size)) = module.local_type_table.over_aligned_by_value(param) {
                    return Err(abi_mod_err(
                        "E-ABI-TYPE-UNSUPPORTED",
                        &format!(
                            "public export {:?} parameter {index} passes a {size}-byte aggregate by value with align {align} > 8 (ABI-LAYOUT-05)",
                            exp.symbol
                        ),
                        "pass the over-aligned aggregate by pointer",
                    ));
                }
            }
            for (index, &result) in exp.results.iter().enumerate() {
                if let Some((align, size)) = module.local_type_table.over_aligned_by_value(result) {
                    return Err(abi_mod_err(
                        "E-ABI-TYPE-UNSUPPORTED",
                        &format!(
                            "public export {:?} result {index} is a {size}-byte aggregate by value with align {align} > 8 (ABI-LAYOUT-05)",
                            exp.symbol
                        ),
                        "return a pointer to the over-aligned aggregate",
                    ));
                }
            }
        }
        let Some(f) = module.functions.get(exp.local_fn_idx) else {
            return Err(mod_err("E-MOD-FORMAT", "export local_fn_idx out of bounds"));
        };
        if f.params != exp.params || f.results != exp.results {
            return Err(mod_err(
                "E-MOD-FORMAT",
                "export signature does not match local function",
            ));
        }
    }
    let import_sigs: Vec<(Vec<TypeId>, Vec<TypeId>)> = module
        .imports
        .iter()
        .map(|i| (i.params.clone(), i.results.clone()))
        .collect();
    for (ps, rs) in &import_sigs {
        for &t in ps.iter().chain(rs) {
            if module.local_type_table.get(t).is_none() {
                return Err(mod_err("E-IR-TYPE-ID", "import TypeId out of bounds"));
            }
        }
    }
    for &init_idx in &module.init_functions {
        let Some(f) = module.functions.get(init_idx) else {
            return Err(mod_err(
                "E-MOD-FORMAT",
                "init_functions index out of bounds",
            ));
        };
        if !f.params.is_empty() || !f.results.is_empty() {
            return Err(mod_err(
                "E-MOD-FORMAT",
                "init function must have no parameters or return values",
            ));
        }
    }
    verify_functions_with_imports(
        &module.local_type_table,
        &module.functions,
        &module.itables,
        Some(&import_sigs),
    )?;
    Ok(VerifiedModuleIrV2 { module })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ModuleEnvelope {
    format: String,
    payload_digest: String,
    module: ModuleIrV2,
}

#[derive(Debug, Clone)]
pub struct ModuleArtifact {
    envelope: ModuleEnvelope,
}

impl ModuleArtifact {
    pub fn from_verified(verified: &VerifiedModuleIrV2) -> Self {
        let payload = serde_json::to_vec(&verified.module).expect("ModuleIrV2 serializable");
        Self {
            envelope: ModuleEnvelope {
                format: MODULE_FORMAT_V1.to_owned(),
                payload_digest: digest_bytes(&payload),
                module: verified.module.clone(),
            },
        }
    }

    pub fn encode(&self) -> DiagnosticResult<Vec<u8>> {
        let bytes = serde_json::to_vec(&self.envelope)
            .map_err(|e| mod_err("E-MOD-DECODE", &format!("encode failed: {e}")))?;
        if bytes.len() > MAX_ARTIFACT_BYTES {
            return Err(mod_err(
                "E-ARTIFACT-SIZE",
                "module artifact exceeds size limit",
            ));
        }
        Ok(bytes)
    }

    pub fn decode_and_verify(bytes: &[u8]) -> DiagnosticResult<VerifiedModuleIrV2> {
        if bytes.len() > MAX_ARTIFACT_BYTES {
            return Err(mod_err(
                "E-ARTIFACT-SIZE",
                "module artifact exceeds size limit",
            ));
        }
        let env: ModuleEnvelope = serde_json::from_slice(bytes)
            .map_err(|e| mod_err("E-MOD-DECODE", &format!("invalid .utmod JSON: {e}")))?;
        if env.format != MODULE_FORMAT_V1 {
            return Err(mod_err(
                "E-MOD-FORMAT",
                "artifact format is not utiny.mod.v1",
            ));
        }
        let payload = serde_json::to_vec(&env.module).expect("ModuleIrV2 serializable");
        if digest_bytes(&payload) != env.payload_digest {
            return Err(mod_err(
                "E-MOD-DIGEST",
                ".utmod payload digest does not match contents",
            ));
        }
        verify_module_ir_v2(env.module)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct LibraryEnvelope {
    format: String,
    name: String,
    version: String,
    archive_digest: String,
    modules: Vec<ModuleIrV2>,
}

#[derive(Debug, Clone)]
pub struct LibraryArchive {
    envelope: LibraryEnvelope,
}

#[derive(Debug, Clone)]
pub struct VerifiedLibraryArchive {
    pub name: String,
    pub version: String,
    pub archive_digest: String,
    pub modules: Vec<VerifiedModuleIrV2>,
}

impl LibraryArchive {
    pub fn from_modules(
        name: impl Into<String>,
        version: impl Into<String>,
        mut modules: Vec<VerifiedModuleIrV2>,
    ) -> DiagnosticResult<Self> {
        modules.sort_by(|a, b| a.module().module_id.cmp(&b.module().module_id));
        let raw_mods: Vec<ModuleIrV2> = modules.into_iter().map(|m| m.module).collect();
        let payload = serde_json::to_vec(&raw_mods).expect("modules serializable");
        let archive_digest = digest_bytes(&payload);
        Ok(Self {
            envelope: LibraryEnvelope {
                format: LIBRARY_FORMAT_V1.to_owned(),
                name: name.into(),
                version: version.into(),
                archive_digest,
                modules: raw_mods,
            },
        })
    }

    pub fn encode(&self) -> DiagnosticResult<Vec<u8>> {
        let bytes = serde_json::to_vec(&self.envelope)
            .map_err(|e| mod_err("E-MOD-DECODE", &format!("encode .utlib failed: {e}")))?;
        if bytes.len() > MAX_ARTIFACT_BYTES {
            return Err(mod_err(
                "E-ARTIFACT-SIZE",
                ".utlib archive exceeds size limit",
            ));
        }
        Ok(bytes)
    }

    pub fn decode_and_verify(bytes: &[u8]) -> DiagnosticResult<VerifiedLibraryArchive> {
        if bytes.len() > MAX_ARTIFACT_BYTES {
            return Err(mod_err(
                "E-ARTIFACT-SIZE",
                ".utlib archive exceeds size limit",
            ));
        }
        let env: LibraryEnvelope = serde_json::from_slice(bytes)
            .map_err(|e| mod_err("E-MOD-DECODE", &format!("invalid .utlib JSON: {e}")))?;
        if env.format != LIBRARY_FORMAT_V1 {
            return Err(mod_err(
                "E-MOD-FORMAT",
                "archive format is not utiny.lib.v1",
            ));
        }
        let payload = serde_json::to_vec(&env.modules).expect("modules serializable");
        if digest_bytes(&payload) != env.archive_digest {
            return Err(mod_err(
                "E-MOD-DIGEST",
                ".utlib archive digest does not match contents",
            ));
        }
        let mut verified = Vec::with_capacity(env.modules.len());
        for m in env.modules {
            verified.push(verify_module_ir_v2(m)?);
        }
        Ok(VerifiedLibraryArchive {
            name: env.name,
            version: env.version,
            archive_digest: env.archive_digest,
            modules: verified,
        })
    }
}

/// An ABI boundary error raised while verifying a module: same stage as the
/// linker boundary checker so diagnostics group under "link".
fn abi_mod_err(code: &str, message: &str, help: &str) -> Box<Diagnostic> {
    let mut diagnostic = Diagnostic::project_config(code, message, help);
    diagnostic.stage = "link".to_owned();
    diagnostic
}

pub(super) fn mod_err(code: &str, message: &str) -> Box<Diagnostic> {
    Diagnostic::project_config(
        code,
        message,
        "rebuild module with a matching compiler version",
    )
}

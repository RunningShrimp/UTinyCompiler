//! ABI-VER-02/04/05: module artifacts carry the ABI identity they are built
//! against.
//!
//! The v1 envelope used to be a bare format/payload_digest/module JSON object,
//! so a module built by an older toolchain (or with a different aggregate
//! layout) could be linked without any identity check. The envelope now records
//! abi_id, abi_version and abi_digest. Decoding recomputes the digest and
//! rejects a mismatch (ABI-VER-02); artifacts without the record are treated as
//! utiny.abi.v0 and rejected instead of being trusted (ABI-VER-04).

use super::module_format_v1::{MODULE_FORMAT_V1, ModuleIrV2};
use super::verified_module_ir_v2::{VerifiedModuleIrV2, verify_module_ir_v2};
use crate::artifact::MAX_ARTIFACT_BYTES;
use serde::{Deserialize, Serialize};
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_core::source::digest_bytes;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ModuleEnvelope {
    format: String,
    /// ABI-VER-04/05: identity record of the toolchain that produced the
    /// artifact. Old artifacts without these fields decode with empty strings
    /// and are rejected as utiny.abi.v0 instead of being trusted.
    #[serde(default)]
    abi_id: String,
    #[serde(default)]
    abi_version: String,
    #[serde(default)]
    abi_digest: String,
    payload_digest: String,
    module: ModuleIrV2,
}

#[derive(Debug, Clone)]
pub struct ModuleArtifact {
    envelope: ModuleEnvelope,
}

impl ModuleArtifact {
    pub fn from_verified(verified: &VerifiedModuleIrV2) -> Self {
        let module = verified.module();
        let payload = serde_json::to_vec(module).expect("ModuleIrV2 serializable");
        Self {
            envelope: ModuleEnvelope {
                format: MODULE_FORMAT_V1.to_owned(),
                abi_id: utiny_core::abi::ABI_ID.to_owned(),
                abi_version: utiny_core::abi::ABI_VERSION.to_owned(),
                abi_digest: module.compute_abi_digest(),
                payload_digest: digest_bytes(&payload),
                module: module.clone(),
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
        check_abi_record(
            &env.abi_id,
            &env.abi_version,
            &env.abi_digest,
            &env.module.compute_abi_digest(),
            ".utmod module",
        )?;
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

/// ABI-VER-02/04: validate the ABI identity record carried by an artifact.
pub(super) fn check_abi_record(
    abi_id: &str,
    abi_version: &str,
    abi_digest: &str,
    expected_digest: &str,
    what: &str,
) -> DiagnosticResult<()> {
    if abi_id.is_empty() || abi_version.is_empty() || abi_digest.is_empty() {
        return Err(mod_err_stage(
            "E-ABI-VERSION-MISSING",
            format!(
                "{what} has no ABI identity record (ABI-VER-04): artifacts built before utiny.abi.v1 are treated as utiny.abi.v0"
            ),
            "module_load",
        ));
    }
    if abi_id != utiny_core::abi::ABI_ID {
        return Err(mod_err_stage(
            "E-ABI-IDENT-MISMATCH",
            format!(
                "{what} records ABI id {abi_id:?} but this compiler implements {:?}",
                utiny_core::abi::ABI_ID
            ),
            "module_load",
        ));
    }
    if abi_version != utiny_core::abi::ABI_VERSION {
        return Err(mod_err_stage(
            "E-ABI-VERSION-MISMATCH",
            format!(
                "{what} records ABI version {abi_version:?} but this compiler implements {:?} (ABI-VER-01)",
                utiny_core::abi::ABI_VERSION
            ),
            "module_load",
        ));
    }
    if abi_digest != expected_digest {
        return Err(mod_err_stage(
            "E-ABI-VERSION-MISMATCH",
            format!(
                "{what} declares ABI digest {abi_digest:?} but its contents hash to {expected_digest:?} (ABI-VER-02)"
            ),
            "module_load",
        ));
    }
    Ok(())
}

/// ABI-VER-05: the archive digest binds every member module ABI digest, so a
/// library cannot mix modules built against different ABI surfaces.
pub(super) fn library_abi_digest(modules: &[ModuleIrV2]) -> String {
    let mut repr = String::new();
    repr.push_str(utiny_core::abi::ABI_ID);
    repr.push('|');
    repr.push_str(utiny_core::abi::ABI_VERSION);
    for module in modules {
        repr.push('|');
        repr.push_str(&module.module_id);
        repr.push(':');
        repr.push_str(&module.compute_abi_digest());
    }
    digest_bytes(repr.as_bytes())
}

pub(super) fn mod_err(code: &str, message: &str) -> Box<Diagnostic> {
    Diagnostic::project_config(
        code,
        message,
        "rebuild module with a matching compiler version",
    )
}

fn mod_err_stage(code: &str, message: impl Into<String>, stage: &str) -> Box<Diagnostic> {
    let mut diagnostic = Diagnostic::project_config(
        code,
        message,
        "rebuild the artifact with a matching compiler version",
    );
    diagnostic.stage = stage.to_owned();
    diagnostic
}

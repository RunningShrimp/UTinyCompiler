//! ABI-VER-05: library archives record the ABI identity shared by every member
//! module, so a .utlib built against a different ABI surface is rejected at
//! load time instead of failing later in the linker.

use super::module_artifact::{check_abi_record, library_abi_digest, mod_err};
use super::module_format_v1::{LIBRARY_FORMAT_V1, ModuleIrV2};
use super::verified_module_ir_v2::{VerifiedModuleIrV2, verify_module_ir_v2};
use crate::artifact::MAX_ARTIFACT_BYTES;
use serde::{Deserialize, Serialize};
use utiny_core::diagnostic::DiagnosticResult;
use utiny_core::source::digest_bytes;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct LibraryEnvelope {
    format: String,
    /// ABI-VER-04/05: the same identity record as a module envelope, bound to
    /// every member module the archive carries.
    #[serde(default)]
    abi_id: String,
    #[serde(default)]
    abi_version: String,
    #[serde(default)]
    abi_digest: String,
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
        let raw_mods: Vec<ModuleIrV2> = modules.into_iter().map(|m| m.into_module()).collect();
        let payload = serde_json::to_vec(&raw_mods).expect("modules serializable");
        let archive_digest = digest_bytes(&payload);
        let abi_digest = library_abi_digest(&raw_mods);
        Ok(Self {
            envelope: LibraryEnvelope {
                format: LIBRARY_FORMAT_V1.to_owned(),
                abi_id: utiny_core::abi::ABI_ID.to_owned(),
                abi_version: utiny_core::abi::ABI_VERSION.to_owned(),
                abi_digest,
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
        check_abi_record(
            &env.abi_id,
            &env.abi_version,
            &env.abi_digest,
            &library_abi_digest(&env.modules),
            ".utlib archive",
        )?;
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

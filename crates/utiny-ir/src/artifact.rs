use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{Instruction, ProgramIr, ValueType, VerifiedIr, verify_ir, verify_ir_go0};
use utiny_core::diagnostic::Diagnostic;
use utiny_core::project::{C0_PROFILE, GO0_PROFILE};

const FORMAT: &str = "utiny.ir.v1";

fn validate_v1_profile(profile: &str) -> Result<(), ()> {
    if matches!(profile, C0_PROFILE | GO0_PROFILE) {
        Ok(())
    } else {
        Err(())
    }
}
pub const MAX_ARTIFACT_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ArtifactEnvelope {
    format: String,
    language_profile: String,
    target: String,
    snapshot_id: String,
    payload_digest: String,
    program: ProgramIr,
    #[serde(default)]
    compiler_build_id: Option<String>,
    #[serde(default)]
    manifest_digest: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Artifact {
    envelope: ArtifactEnvelope,
}

impl Artifact {
    pub fn from_verified(
        language_profile: impl Into<String>,
        verified: &VerifiedIr,
    ) -> Result<Self, Box<Diagnostic>> {
        Self::from_build(language_profile, verified, "", "")
    }

    pub fn from_build(
        language_profile: impl Into<String>,
        verified: &VerifiedIr,
        compiler_build_id: &str,
        manifest_digest: &str,
    ) -> Result<Self, Box<Diagnostic>> {
        let language_profile = language_profile.into();
        validate_v1_profile(&language_profile).map_err(|_| {
            Diagnostic::project_config(
                "E-ARTIFACT-PROFILE",
                format!("unsupported artifact language profile: {language_profile}"),
                "use c0-safe/0.1 or go0/0.1",
            )
        })?;
        if !manifest_digest.is_empty() && !is_sha256_digest(manifest_digest) {
            return Err(invalid_manifest_digest());
        }
        let program = verified.program().clone();
        validate_profile_return(&language_profile, &program)?;
        validate_arithmetic_sources(&program)?;
        let payload = payload_bytes(&program)?;
        Ok(Self {
            envelope: ArtifactEnvelope {
                format: FORMAT.to_owned(),
                language_profile,
                target: program.target.clone(),
                snapshot_id: program.snapshot_id.clone(),
                payload_digest: digest(&payload),
                program,
                compiler_build_id: (!compiler_build_id.is_empty())
                    .then(|| compiler_build_id.to_owned()),
                manifest_digest: (!manifest_digest.is_empty()).then(|| manifest_digest.to_owned()),
            },
        })
    }

    pub fn encode(&self) -> Result<Vec<u8>, Box<Diagnostic>> {
        let bytes = serde_json::to_vec_pretty(&self.envelope).map_err(|error| {
            Diagnostic::project_config(
                "E-ARTIFACT-ENCODE",
                format!("artifact encoding failed: {error}"),
                "retry the build after checking the generated IR",
            )
        })?;
        if bytes.len() > MAX_ARTIFACT_BYTES {
            return Err(Diagnostic::project_config(
                "E-ARTIFACT-SIZE",
                "encoded artifact exceeds the maximum supported size",
                "reduce the generated IR payload before publishing the artifact",
            ));
        }
        Ok(bytes)
    }

    pub fn decode_and_verify(bytes: &[u8]) -> Result<VerifiedArtifact, Box<Diagnostic>> {
        Self::decode_and_verify_inner(bytes, None)
    }

    pub fn decode_and_verify_for_profile(
        bytes: &[u8],
        expected_profile: &str,
    ) -> Result<VerifiedArtifact, Box<Diagnostic>> {
        Self::decode_and_verify_inner(bytes, Some(expected_profile))
    }

    fn decode_and_verify_inner(
        bytes: &[u8],
        expected_profile: Option<&str>,
    ) -> Result<VerifiedArtifact, Box<Diagnostic>> {
        if bytes.len() > MAX_ARTIFACT_BYTES {
            return Err(Diagnostic::project_config(
                "E-ARTIFACT-SIZE",
                "artifact exceeds the maximum supported size",
                "rebuild the program with a smaller generated IR payload",
            ));
        }
        let envelope: ArtifactEnvelope = serde_json::from_slice(bytes).map_err(|error| {
            Diagnostic::project_config(
                "E-ARTIFACT-DECODE",
                format!("artifact is not valid JSON: {error}"),
                "rebuild the artifact with the matching compiler version",
            )
        })?;
        if envelope.format != FORMAT {
            return Err(Diagnostic::project_config(
                "E-ARTIFACT-FORMAT",
                "artifact format is unsupported",
                "rebuild with artifact format utiny.ir.v1",
            ));
        }
        validate_v1_profile(&envelope.language_profile).map_err(|_| {
            Diagnostic::project_config(
                "E-ARTIFACT-PROFILE",
                format!(
                    "unsupported artifact language profile: {}",
                    envelope.language_profile
                ),
                "use c0-safe/0.1 or go0/0.1",
            )
        })?;
        if let Some(expected_profile) = expected_profile {
            validate_v1_profile(expected_profile).map_err(|_| {
                Diagnostic::project_config(
                    "E-ARTIFACT-PROFILE",
                    format!("unsupported expected language profile: {expected_profile}"),
                    "use c0-safe/0.1 or go0/0.1",
                )
            })?;
            if envelope.language_profile != expected_profile {
                return Err(Diagnostic::project_config(
                    "E-ARTIFACT-PROFILE",
                    "artifact language profile does not match the run request",
                    "run the artifact with its recorded language profile",
                ));
            }
        }
        if envelope.target != envelope.program.target
            || envelope.snapshot_id != envelope.program.snapshot_id
        {
            return Err(Diagnostic::project_config(
                "E-ARTIFACT-CONTEXT",
                "artifact context does not match its IR payload",
                "rebuild the artifact from the current project snapshot",
            ));
        }
        if envelope
            .manifest_digest
            .as_deref()
            .is_some_and(|digest| !is_sha256_digest(digest))
        {
            return Err(invalid_manifest_digest());
        }
        let payload = payload_bytes(&envelope.program)?;
        if digest(&payload) != envelope.payload_digest {
            return Err(Diagnostic::project_config(
                "E-ARTIFACT-DIGEST",
                "artifact payload digest does not match its contents",
                "discard the modified artifact and rebuild it",
            ));
        }
        validate_profile_return(&envelope.language_profile, &envelope.program)?;
        validate_arithmetic_sources(&envelope.program)?;
        let verified = match envelope.language_profile.as_str() {
            C0_PROFILE => verify_ir(envelope.program.clone()),
            GO0_PROFILE => verify_ir_go0(envelope.program.clone()),
            _ => unreachable!("profile validated above"),
        }?;
        Ok(VerifiedArtifact { envelope, verified })
    }
}

#[derive(Debug)]
pub struct VerifiedArtifact {
    envelope: ArtifactEnvelope,
    verified: VerifiedIr,
}

impl VerifiedArtifact {
    pub fn verified(&self) -> &VerifiedIr {
        &self.verified
    }

    pub fn target(&self) -> &str {
        &self.envelope.target
    }

    pub fn snapshot_id(&self) -> &str {
        &self.envelope.snapshot_id
    }

    pub fn language_profile(&self) -> &str {
        &self.envelope.language_profile
    }

    pub fn compiler_build_id(&self) -> Option<&str> {
        self.envelope.compiler_build_id.as_deref()
    }

    pub fn manifest_digest(&self) -> Option<&str> {
        self.envelope.manifest_digest.as_deref()
    }
}

fn invalid_manifest_digest() -> Box<Diagnostic> {
    Diagnostic::project_config(
        "E-ARTIFACT-PROVENANCE",
        "manifest digest must use sha256 followed by 64 lowercase hexadecimal characters",
        "provide the canonical manifest digest from the captured project snapshot",
    )
}

fn validate_profile_return(profile: &str, program: &ProgramIr) -> Result<(), Box<Diagnostic>> {
    let Some(function) = program.functions.first() else {
        return Ok(());
    };
    let compatible = match profile {
        C0_PROFILE => function.return_type == ValueType::I32,
        GO0_PROFILE => function.return_type == ValueType::Unit,
        _ => false,
    };
    if !compatible {
        return Err(Diagnostic::project_config(
            "E-ARTIFACT-PROFILE",
            "artifact profile does not match the entry return type",
            "rebuild the artifact with the matching C0 or Go0 profile",
        ));
    }
    Ok(())
}

fn validate_arithmetic_sources(program: &ProgramIr) -> Result<(), Box<Diagnostic>> {
    let missing_source = program
        .functions
        .iter()
        .flat_map(|function| &function.blocks)
        .flat_map(|block| &block.instructions)
        .any(|instruction| matches!(instruction, Instruction::I32Op { .. }));
    if missing_source {
        return Err(Diagnostic::project_config(
            "E-IR-SOURCE-SPAN",
            "artifact arithmetic instructions require source spans",
            "rebuild the program from its source snapshot",
        ));
    }
    Ok(())
}

fn payload_bytes(program: &ProgramIr) -> Result<Vec<u8>, Box<Diagnostic>> {
    serde_json::to_vec(program).map_err(|error| {
        Diagnostic::project_config(
            "E-ARTIFACT-ENCODE",
            format!("IR payload encoding failed: {error}"),
            "retry the build after checking the generated IR",
        )
    })
}

fn digest(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("sha256:{:x}", hasher.finalize())
}

fn is_sha256_digest(value: &str) -> bool {
    let Some(hex) = value.strip_prefix("sha256:") else {
        return false;
    };
    hex.len() == 64
        && hex
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

use serde::{Deserialize, Serialize};
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_core::project::{IrVersion, lookup_profile};
use utiny_core::source::digest_bytes;

use crate::artifact::{Artifact, MAX_ARTIFACT_BYTES, VerifiedArtifact};

use super::inst::{ProgramIrV2, VerifiedIrV2};
use super::verify::verify_ir_v2;

pub const ARTIFACT_FORMAT_V2: &str = "utiny.ir.v2";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ArtifactEnvelopeV2 {
    format: String,
    language_profile: String,
    target: String,
    snapshot_id: String,
    data_model_version: String,
    type_rules_version: String,
    numeric_semantics_version: String,
    type_table_digest: String,
    aggregate_layout_digest: String,
    payload_digest: String,
    program: ProgramIrV2,
    #[serde(default)]
    compiler_build_id: Option<String>,
    #[serde(default)]
    manifest_digest: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ArtifactV2 {
    envelope: ArtifactEnvelopeV2,
}

impl ArtifactV2 {
    pub fn from_verified(
        language_profile: impl Into<String>,
        verified: &VerifiedIrV2,
    ) -> DiagnosticResult<Self> {
        Self::from_build(language_profile, verified, "", "")
    }

    pub fn from_build(
        language_profile: impl Into<String>,
        verified: &VerifiedIrV2,
        compiler_build_id: &str,
        manifest_digest: &str,
    ) -> DiagnosticResult<Self> {
        let language_profile = language_profile.into();
        if !lookup_profile(&language_profile).is_some_and(|d| d.ir_version == IrVersion::V2) {
            return Err(Diagnostic::project_config(
                "E-ARTIFACT-PROFILE",
                format!("unsupported IR v2 artifact profile: {language_profile}"),
                "use a registered IR v2 language profile",
            ));
        }
        if !manifest_digest.is_empty() && !is_sha256_digest(manifest_digest) {
            return Err(invalid_manifest_digest());
        }
        let program = verified.program().clone();
        let payload = payload_bytes(&program)?;
        Ok(Self {
            envelope: ArtifactEnvelopeV2 {
                format: ARTIFACT_FORMAT_V2.to_owned(),
                language_profile,
                target: program.target.clone(),
                snapshot_id: program.snapshot_id.clone(),
                data_model_version: program.data_model_version.clone(),
                type_rules_version: program.type_rules_version.clone(),
                numeric_semantics_version: program.numeric_semantics_version.clone(),
                type_table_digest: program.type_table_digest.clone(),
                aggregate_layout_digest: program.aggregate_layout_digest.clone(),
                payload_digest: digest_bytes(&payload),
                program,
                compiler_build_id: (!compiler_build_id.is_empty())
                    .then(|| compiler_build_id.to_owned()),
                manifest_digest: (!manifest_digest.is_empty()).then(|| manifest_digest.to_owned()),
            },
        })
    }

    pub fn encode(&self) -> DiagnosticResult<Vec<u8>> {
        let bytes = serde_json::to_vec_pretty(&self.envelope).map_err(|error| {
            Diagnostic::project_config(
                "E-ARTIFACT-ENCODE",
                format!("IR v2 artifact encoding failed: {error}"),
                "retry the build after checking the generated IR",
            )
        })?;
        if bytes.len() > MAX_ARTIFACT_BYTES {
            return Err(Diagnostic::project_config(
                "E-ARTIFACT-SIZE",
                "encoded IR v2 artifact exceeds the 16 MiB maximum size",
                "reduce the generated IR payload",
            ));
        }
        Ok(bytes)
    }

    pub fn decode_and_verify(bytes: &[u8]) -> DiagnosticResult<VerifiedArtifactV2> {
        Self::decode_and_verify_inner(bytes, None)
    }

    pub fn decode_and_verify_for_profile(
        bytes: &[u8],
        expected_profile: &str,
    ) -> DiagnosticResult<VerifiedArtifactV2> {
        Self::decode_and_verify_inner(bytes, Some(expected_profile))
    }

    fn decode_and_verify_inner(
        bytes: &[u8],
        expected_profile: Option<&str>,
    ) -> DiagnosticResult<VerifiedArtifactV2> {
        if bytes.len() > MAX_ARTIFACT_BYTES {
            return Err(Diagnostic::project_config(
                "E-ARTIFACT-SIZE",
                "artifact exceeds the maximum supported size",
                "rebuild the program with a smaller generated IR payload",
            ));
        }
        let envelope: ArtifactEnvelopeV2 = serde_json::from_slice(bytes).map_err(|error| {
            Diagnostic::project_config(
                "E-ARTIFACT-DECODE",
                format!("IR v2 artifact is not valid JSON: {error}"),
                "rebuild the artifact with the matching compiler version",
            )
        })?;
        if envelope.format != ARTIFACT_FORMAT_V2 {
            return Err(Diagnostic::project_config(
                "E-ARTIFACT-FORMAT",
                "artifact format is not utiny.ir.v2",
                "rebuild with artifact format utiny.ir.v2",
            ));
        }
        if !lookup_profile(&envelope.language_profile)
            .is_some_and(|d| d.ir_version == IrVersion::V2)
        {
            return Err(Diagnostic::project_config(
                "E-ARTIFACT-PROFILE",
                format!(
                    "unsupported IR v2 artifact profile: {}",
                    envelope.language_profile
                ),
                "use a registered IR v2 language profile",
            ));
        }
        if let Some(expected) = expected_profile {
            if envelope.language_profile != expected {
                return Err(Diagnostic::project_config(
                    "E-ARTIFACT-PROFILE",
                    "artifact language profile does not match the request",
                    "run the artifact with its recorded language profile",
                ));
            }
        }
        if envelope.target != envelope.program.target
            || envelope.snapshot_id != envelope.program.snapshot_id
            || envelope.data_model_version != envelope.program.data_model_version
            || envelope.type_rules_version != envelope.program.type_rules_version
            || envelope.numeric_semantics_version != envelope.program.numeric_semantics_version
            || envelope.type_table_digest != envelope.program.type_table_digest
            || envelope.aggregate_layout_digest != envelope.program.aggregate_layout_digest
        {
            return Err(Diagnostic::project_config(
                "E-ARTIFACT-CONTEXT",
                "artifact context does not match its IR v2 payload",
                "rebuild the artifact from the current project snapshot",
            ));
        }
        if envelope
            .manifest_digest
            .as_deref()
            .is_some_and(|d| !is_sha256_digest(d))
        {
            return Err(invalid_manifest_digest());
        }
        let payload = payload_bytes(&envelope.program)?;
        if digest_bytes(&payload) != envelope.payload_digest {
            return Err(Diagnostic::project_config(
                "E-ARTIFACT-DIGEST",
                "IR v2 artifact payload digest does not match its contents",
                "discard the modified artifact and rebuild it",
            ));
        }
        let verified = verify_ir_v2(envelope.program.clone(), &envelope.language_profile)?;
        Ok(VerifiedArtifactV2 { envelope, verified })
    }
}

#[derive(Debug)]
pub struct VerifiedArtifactV2 {
    envelope: ArtifactEnvelopeV2,
    verified: VerifiedIrV2,
}

impl VerifiedArtifactV2 {
    pub fn verified(&self) -> &VerifiedIrV2 {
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

    pub fn type_table_digest(&self) -> &str {
        &self.envelope.type_table_digest
    }

    pub fn compiler_build_id(&self) -> Option<&str> {
        self.envelope.compiler_build_id.as_deref()
    }

    pub fn manifest_digest(&self) -> Option<&str> {
        self.envelope.manifest_digest.as_deref()
    }
}

#[derive(Debug)]
pub enum AnyVerifiedArtifact {
    V1(Box<VerifiedArtifact>),
    V2(Box<VerifiedArtifactV2>),
}

impl AnyVerifiedArtifact {
    pub fn decode_and_verify(bytes: &[u8]) -> DiagnosticResult<Self> {
        if bytes.len() > MAX_ARTIFACT_BYTES {
            return Err(Diagnostic::project_config(
                "E-ARTIFACT-SIZE",
                "artifact exceeds the maximum supported size",
                "rebuild the program with a smaller generated IR payload",
            ));
        }
        #[derive(Deserialize)]
        struct FormatPeek {
            format: String,
        }
        let peek: FormatPeek = serde_json::from_slice(bytes).map_err(|error| {
            Diagnostic::project_config(
                "E-ARTIFACT-DECODE",
                format!("artifact is not valid JSON: {error}"),
                "rebuild the artifact with the matching compiler version",
            )
        })?;
        match peek.format.as_str() {
            "utiny.ir.v1" => Artifact::decode_and_verify(bytes).map(|a| Self::V1(Box::new(a))),
            ARTIFACT_FORMAT_V2 => {
                ArtifactV2::decode_and_verify(bytes).map(|a| Self::V2(Box::new(a)))
            }
            _ => Err(Diagnostic::project_config(
                "E-ARTIFACT-FORMAT",
                format!("artifact format is unsupported: {}", peek.format),
                "rebuild with utiny.ir.v1 or utiny.ir.v2",
            )),
        }
    }

    pub fn target(&self) -> &str {
        match self {
            Self::V1(a) => a.target(),
            Self::V2(a) => a.target(),
        }
    }

    pub fn snapshot_id(&self) -> &str {
        match self {
            Self::V1(a) => a.snapshot_id(),
            Self::V2(a) => a.snapshot_id(),
        }
    }

    pub fn language_profile(&self) -> &str {
        match self {
            Self::V1(a) => a.language_profile(),
            Self::V2(a) => a.language_profile(),
        }
    }
}

fn payload_bytes(program: &ProgramIrV2) -> DiagnosticResult<Vec<u8>> {
    serde_json::to_vec(program).map_err(|error| {
        Diagnostic::project_config(
            "E-ARTIFACT-ENCODE",
            format!("IR v2 payload encoding failed: {error}"),
            "retry the build after checking the generated IR",
        )
    })
}

fn invalid_manifest_digest() -> Box<Diagnostic> {
    Diagnostic::project_config(
        "E-ARTIFACT-PROVENANCE",
        "manifest digest must use sha256 followed by 64 lowercase hexadecimal characters",
        "provide the canonical manifest digest from the captured project snapshot",
    )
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

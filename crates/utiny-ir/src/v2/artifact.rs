use super::inst::{ProgramIrV2, VerifiedIrV2};
use super::verify::verify_ir_v2;
use crate::artifact::{Artifact, MAX_ARTIFACT_BYTES, VerifiedArtifact};
use serde::{Deserialize, Serialize};
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_core::project::{IrVersion, lookup_profile};
use utiny_core::source::digest_bytes;

mod artifact_format_v2;
mod payload_bytes_fn;

pub use artifact_format_v2::{
    ARTIFACT_FORMAT_V2, AnyVerifiedArtifact, ArtifactV2, VerifiedArtifactV2,
};
use payload_bytes_fn::{invalid_manifest_digest, is_sha256_digest, payload_bytes};

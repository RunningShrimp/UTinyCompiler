//! Preprocess-only assembly carrier for `asm-cpp/0.1` (FEAT-F-04, user
//! ruling 2026-12-16): the frontend hands the verified preprocessed `.S`
//! text downstream as an opaque unit. The mid end never sees it (assembly
//! cannot be lowered to IR) and the VM refuses to execute it (`E-VM-ASM`).

use serde::{Deserialize, Serialize};

use utiny_core::source::digest_bytes;

/// One preprocessed `.S` translation unit. `text` is the exact preprocessor
/// output handed to the downstream assembler; `text_digest` binds whole
/// verification to those bytes (`E-IR-DIGEST` on mismatch), so the audited
/// `--emit asm` text and the assembled object come from the same stage-1
/// output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AsmUnitV2 {
    /// Logical (workspace-relative) path of the source `.S` file.
    pub source: String,
    /// The preprocessed assembly text, verbatim.
    pub text: String,
    /// `digest_bytes(text)`; recomputed and checked by verification.
    pub text_digest: String,
}

impl AsmUnitV2 {
    pub fn new(source: impl Into<String>, text: impl Into<String>) -> Self {
        let text = text.into();
        let text_digest = digest_bytes(text.as_bytes());
        Self {
            source: source.into(),
            text,
            text_digest,
        }
    }
}

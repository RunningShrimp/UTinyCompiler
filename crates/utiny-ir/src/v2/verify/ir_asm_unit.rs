//! Whole-program verification for preprocess-only assembly (`asm-cpp/0.1`,
//! FEAT-F-04, user ruling 2026-12-16): the program is a bag of opaque
//! preprocessed `.S` units. There is nothing to execute and nothing to lower —
//! the mid end never participates, and the audit text is pinned to the
//! assembled object through per-unit digests.

use utiny_core::diagnostic::DiagnosticResult;
use utiny_core::source::digest_bytes;

use super::helpers::invalid;
use crate::v2::ProgramIrV2;
use crate::v2::inst::VerifiedIrV2;

pub(crate) fn verify_asm_unit_program(
    program: ProgramIrV2,
    language_profile: &str,
) -> DiagnosticResult<VerifiedIrV2> {
    if !program.functions.is_empty() {
        return Err(invalid(
            "E-IR-ASM-UNIT",
            "an asm-cpp program must not carry functions: the mid end never participates in the asm-cpp pipeline",
        ));
    }
    if program.asm_units.is_empty() {
        return Err(invalid(
            "E-IR-ASM-UNIT",
            "an asm-cpp program must carry at least one preprocessed assembly unit",
        ));
    }
    for unit in &program.asm_units {
        if digest_bytes(unit.text.as_bytes()) != unit.text_digest {
            return Err(invalid(
                "E-IR-DIGEST",
                "asm unit text digest mismatch: the preprocessed text is not the verified stage-1 output",
            ));
        }
    }
    Ok(VerifiedIrV2 {
        program,
        local_counts: Vec::new(),
        language_profile: language_profile.to_owned(),
    })
}

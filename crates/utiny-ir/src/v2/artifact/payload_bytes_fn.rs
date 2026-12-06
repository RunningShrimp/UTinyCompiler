use super::*;

pub(super) fn payload_bytes(program: &ProgramIrV2) -> DiagnosticResult<Vec<u8>> {
    serde_json::to_vec(program).map_err(|error| {
        Diagnostic::project_config(
            "E-ARTIFACT-ENCODE",
            format!("IR v2 payload encoding failed: {error}"),
            "retry the build after checking the generated IR",
        )
    })
}

pub(super) fn invalid_manifest_digest() -> Box<Diagnostic> {
    Diagnostic::project_config(
        "E-ARTIFACT-PROVENANCE",
        "manifest digest must use sha256 followed by 64 lowercase hexadecimal characters",
        "provide the canonical manifest digest from the captured project snapshot",
    )
}

pub(super) fn is_sha256_digest(value: &str) -> bool {
    let Some(hex) = value.strip_prefix("sha256:") else {
        return false;
    };
    hex.len() == 64
        && hex
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

use super::publish_build_fn::file_error;
use super::*;

/// RA-2 side-table split: encode a V2 artifact whose `lazy_functions` map
/// ships in a companion `<output>.lazy` file instead of inside the artifact
/// (the lazy map dwarfs the resident main table: py3 prelude ≈15 MB vs
/// ≈1.6 MB). Returns the encoded main artifact after writing the side file.
pub(super) fn encode_split_v2(
    profile: &str,
    verified: &utiny_ir::v2::VerifiedIrV2,
    manifest_digest: &str,
    output: &Path,
) -> Result<Vec<u8>, CommandError> {
    let program = verified.program().clone();
    let side_table = program.lazy_functions.clone();
    let mut split = program;
    split.lazy_functions.clear();
    let artifact = ArtifactV2::from_build(
        profile,
        &verified.with_program(split),
        BUILD_ID,
        manifest_digest,
    )
    .map_err(CommandError::Invalid)?;
    let bytes = artifact.encode().map_err(CommandError::Invalid)?;
    if !side_table.is_empty() {
        let side_bytes = serde_json::to_vec(&side_table).map_err(|error| {
            CommandError::Invalid(Diagnostic::project_config(
                "E-ARTIFACT-ENCODE",
                format!("lazy side table encoding failed: {error}"),
                "retry the build after checking the generated IR",
            ))
        })?;
        let side_path = side_table_path(output);
        publish(&side_path, &side_bytes).map_err(|error| {
            CommandError::Invalid(file_error("E-ARTIFACT-WRITE", "publish", &side_path, error))
        })?;
    }
    Ok(bytes)
}

/// Companion path carrying the `lazy_functions` map beside the main
/// artifact (`prog.utir` → `prog.utir.lazy`).
pub(super) fn side_table_path(artifact_path: &Path) -> std::path::PathBuf {
    let mut name = artifact_path
        .file_name()
        .map(std::ffi::OsStr::to_owned)
        .unwrap_or_default();
    name.push(".lazy");
    artifact_path.with_file_name(name)
}

/// Re-attach a published side table after `decode_and_verify`. Returns the
/// artifact unchanged when the program carries no stubs or still embeds its
/// lazy map (legacy eager layout); errors with
/// `E-ARTIFACT-LAZY-SIDE-MISSING` when stubs exist but the companion is gone.
pub(super) fn attach_side_table(
    artifact: AnyVerifiedArtifact,
    artifact_path: &Path,
) -> Result<AnyVerifiedArtifact, CommandError> {
    let AnyVerifiedArtifact::V2(verified) = &artifact else {
        return Ok(artifact);
    };
    let program = verified.verified().program();
    let has_stubs = program
        .functions
        .iter()
        .any(|f| f.name.starts_with("__lazy:"));
    if !has_stubs || !program.lazy_functions.is_empty() {
        return Ok(artifact);
    }
    let side_path = side_table_path(artifact_path);
    let side_bytes = fs::read(&side_path).map_err(|_error| {
        CommandError::Invalid(Diagnostic::project_config(
            "E-ARTIFACT-LAZY-SIDE-MISSING",
            format!(
                "artifact keeps lazy stubs but its side table is missing: {}",
                side_path.display()
            ),
            "keep the `<artifact>.lazy` companion file next to the artifact or rebuild",
        ))
    })?;
    let side_table: std::collections::BTreeMap<String, utiny_ir::v2::FunctionIrV2> =
        serde_json::from_slice(&side_bytes).map_err(|error| {
            CommandError::Invalid(Diagnostic::project_config(
                "E-ARTIFACT-LAZY-SIDE-MISSING",
                format!("lazy side table is not valid JSON: {error}"),
                "rebuild the artifact to regenerate its side table",
            ))
        })?;
    let mut program = program.clone();
    program.lazy_functions = side_table;
    let rebuilt = verified.verified().clone().with_program(program);
    Ok(AnyVerifiedArtifact::V2(Box::new(
        (*verified).clone().with_verified_ir(rebuilt),
    )))
}

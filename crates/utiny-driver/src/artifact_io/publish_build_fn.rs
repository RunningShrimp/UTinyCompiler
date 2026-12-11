use super::side_table_fn::{attach_side_table, encode_split_v2};
use super::*;

pub(super) fn publish_build(
    input: &mut ProjectInput,
    compiled: &CompiledProgram,
    output: &Path,
) -> Result<ArtifactIdentity, CommandError> {
    input.manifest.files.sort_unstable();
    let manifest_bytes = serde_json::to_vec(&input.manifest).map_err(|error| {
        CommandError::Invalid(Diagnostic::project_config(
            "E-MANIFEST-ENCODE",
            format!("manifest could not be encoded: {error}"),
            "check the project manifest",
        ))
    })?;
    let manifest_digest = digest_bytes(&manifest_bytes);
    let bytes = match compiled {
        CompiledProgram::V1(verified) => {
            let artifact = Artifact::from_build(
                &input.manifest.language_profile,
                verified,
                BUILD_ID,
                &manifest_digest,
            )
            .map_err(CommandError::Invalid)?;
            artifact.encode().map_err(CommandError::Invalid)?
        }
        CompiledProgram::V2(verified) => {
            // RA-2 side-table split (see side_table_fn.rs): the lazy map
            // ships in `<output>.lazy`; the main artifact keeps stubs.
            encode_split_v2(
                &input.manifest.language_profile,
                verified,
                &manifest_digest,
                output,
            )?
        }
    };
    publish(output, &bytes).map_err(|error| {
        CommandError::Invalid(file_error("E-ARTIFACT-WRITE", "publish", output, error))
    })?;
    Ok(ArtifactIdentity {
        snapshot_id: compiled.snapshot_id().to_owned(),
        artifact_digest: digest_bytes(&bytes),
        target: compiled.target().to_owned(),
        format: compiled.artifact_format().to_owned(),
    })
}

pub fn run(
    path: &Path,
    expected_snapshot: Option<&str>,
    expected_digest: Option<&str>,
    limits: RunLimits,
) -> Result<(ArtifactIdentity, RunOutcome), CommandError> {
    run_with_frame_limit(
        path,
        expected_snapshot,
        expected_digest,
        limits,
        DEFAULT_MAX_FRAMES,
    )
}

pub fn run_with_frame_limit(
    path: &Path,
    expected_snapshot: Option<&str>,
    expected_digest: Option<&str>,
    limits: RunLimits,
    max_frames: usize,
) -> Result<(ArtifactIdentity, RunOutcome), CommandError> {
    let (identity, artifact) = load_artifact(path, expected_snapshot, expected_digest)?;
    match artifact {
        AnyVerifiedArtifact::V1(v1) => {
            let outcome = execute_with_frame_limit(v1.verified(), limits, max_frames)
                .map_err(CommandError::Failed)?;
            Ok((identity, outcome))
        }
        AnyVerifiedArtifact::V2(_) => Err(CommandError::Invalid(Diagnostic::project_config(
            "E-ARTIFACT-FORMAT",
            "IR v2 artifacts require run_any_with_frame_limit",
            "use run_any_with_frame_limit or the utiny CLI run command",
        ))),
    }
}

pub fn run_any_with_frame_limit(
    path: &Path,
    expected_snapshot: Option<&str>,
    expected_digest: Option<&str>,
    limits: RunLimits,
    max_frames: usize,
) -> Result<(ArtifactIdentity, RunOutput), CommandError> {
    let (identity, artifact) = load_artifact(path, expected_snapshot, expected_digest)?;
    let output = match artifact {
        AnyVerifiedArtifact::V1(v1) => RunOutput::V1(
            execute_with_frame_limit(v1.verified(), limits, max_frames)
                .map_err(CommandError::Failed)?,
        ),
        AnyVerifiedArtifact::V2(v2) => {
            let limits_v2 = RunLimitsV2 {
                max_steps: limits.max_steps,
                max_frames,
                ..RunLimitsV2::default()
            };
            RunOutput::V2(
                execute_v2_with_output(&materialized_v2(&v2)?, limits_v2)
                    .map_err(CommandError::Failed)?,
            )
        }
    };
    Ok((identity, output))
}

pub(super) fn load_artifact(
    path: &Path,
    expected_snapshot: Option<&str>,
    expected_digest: Option<&str>,
) -> Result<(ArtifactIdentity, AnyVerifiedArtifact), CommandError> {
    ensure_builtin_registered();
    let bytes = read_artifact(path).map_err(CommandError::Invalid)?;
    let artifact_digest = digest_bytes(&bytes);
    check_expectation("digest", expected_digest, &artifact_digest)?;
    let artifact = AnyVerifiedArtifact::decode_and_verify(&bytes).map_err(CommandError::Invalid)?;
    let artifact = attach_side_table(artifact, path)?;
    check_expectation("snapshot", expected_snapshot, artifact.snapshot_id())?;
    let format = match &artifact {
        AnyVerifiedArtifact::V1(_) => "utiny.ir.v1",
        AnyVerifiedArtifact::V2(_) => "utiny.ir.v2",
    };
    Ok((
        ArtifactIdentity {
            snapshot_id: artifact.snapshot_id().to_owned(),
            artifact_digest,
            target: artifact.target().to_owned(),
            format: format.to_owned(),
        },
        artifact,
    ))
}

pub fn read_project(path: &Path) -> DiagnosticResult<ProjectInput> {
    ensure_builtin_registered();
    let bytes =
        fs::read(path).map_err(|error| file_error("E-MANIFEST-READ", "read", path, error))?;
    if let Ok(val) = serde_json::from_slice::<Value>(&bytes) {
        if val
            .get("language_profile")
            .and_then(Value::as_str)
            .is_some_and(utiny_core::project::is_v3_profile)
        {
            return ProjectInput::from_manifest_file(path);
        }
    }
    if let Ok(manifest) = serde_json::from_slice::<Manifest>(&bytes) {
        return Ok(ProjectInput::from_manifest(
            parent_directory(path).to_owned(),
            manifest,
        ));
    }
    let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|error| {
        Diagnostic::project_config(
            "E-MANIFEST-DECODE",
            format!("invalid manifest {}: {error}", path.display()),
            "provide a JSON manifest with language_profile, target and files fields",
        )
    })?;
    Ok(ProjectInput::from_manifest(
        parent_directory(path).to_owned(),
        manifest,
    ))
}

pub(super) fn read_artifact(path: &Path) -> DiagnosticResult<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| {
            file.take(MAX_ARTIFACT_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
        })
        .map_err(|error| file_error("E-ARTIFACT-READ", "read", path, error))?;
    if bytes.len() > MAX_ARTIFACT_BYTES {
        return Err(Diagnostic::project_config(
            "E-ARTIFACT-SIZE",
            "artifact exceeds the 16 MiB limit",
            "rebuild a smaller project",
        ));
    }
    Ok(bytes)
}

pub(super) fn check_expectation(
    field: &str,
    expected: Option<&str>,
    actual: &str,
) -> Result<(), CommandError> {
    if let Some(expected) = expected {
        if expected != actual {
            return Err(CommandError::Invalid(Diagnostic::project_config(
                "E-ARTIFACT-IDENTITY",
                format!("artifact {field} mismatch: expected {expected}, found {actual}"),
                "use the identity reported by the corresponding successful build",
            )));
        }
    }
    Ok(())
}

pub(crate) fn publish(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let (temp_path, mut file) = loop {
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let temp_path =
            parent_directory(path).join(format!(".utiny-{}-{sequence}.tmp", std::process::id()));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
        {
            Ok(file) => break (temp_path, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| fs::rename(&temp_path, path));
    if result.is_err() {
        let _ = fs::remove_file(temp_path);
    }
    result
}

pub(super) fn parent_directory(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

pub(super) fn file_error(
    code: &str,
    operation: &str,
    path: &Path,
    error: io::Error,
) -> Box<Diagnostic> {
    Diagnostic::project_config(
        code,
        format!("cannot {operation} {}: {error}", path.display()),
        "check the path and file permissions",
    )
}

/// Route C (design 2026-12-11): swap lazy side-table bodies into the main
/// table and re-verify before handing the program to the VM.
fn materialized_v2(
    v2: &utiny_ir::v2::artifact::VerifiedArtifactV2,
) -> Result<utiny_ir::v2::VerifiedIrV2, CommandError> {
    utiny_ir::v2::materialize_lazy_functions(v2.verified().clone()).map_err(CommandError::Failed)
}

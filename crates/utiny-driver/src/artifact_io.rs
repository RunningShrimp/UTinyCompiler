use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_core::project::{Manifest, ProjectInput};
use utiny_core::source::digest_bytes;
use utiny_ir::artifact::{Artifact, MAX_ARTIFACT_BYTES};
use utiny_ir::v2::artifact::{AnyVerifiedArtifact, ArtifactV2};
use utiny_ir::v2::{RunLimitsV2, VmValue, execute_v2};
use utiny_ir::vm::execute_with_frame_limit;
pub use utiny_ir::vm::{
    DEFAULT_MAX_FRAMES, MAX_FRAME_BUDGET, MAX_STEP_BUDGET, RunLimits, RunOutcome,
};

use crate::{
    BUILD_ID, CompileFailure, CompiledProgram, Response, Session, Status, analyze_any, compile_any,
    v2_outcome_to_json,
};

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub enum CommandError {
    Failed(Box<Diagnostic>),
    Invalid(Box<Diagnostic>),
}

impl From<CompileFailure> for CommandError {
    fn from(failure: CompileFailure) -> Self {
        if failure.snapshot_id.is_some() {
            Self::Failed(failure.diagnostic)
        } else {
            Self::Invalid(failure.diagnostic)
        }
    }
}

#[derive(Debug)]
pub struct ArtifactIdentity {
    pub snapshot_id: String,
    pub artifact_digest: String,
    pub target: String,
    pub format: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunOutput {
    V1(RunOutcome),
    V2(Vec<VmValue>),
}

pub fn check(manifest_path: &Path) -> Result<String, CommandError> {
    Session::new().check_manifest(manifest_path)
}

pub fn build(manifest_path: &Path, output: &Path) -> Result<ArtifactIdentity, CommandError> {
    Session::new().build_manifest(manifest_path, output)
}

impl Session {
    pub fn check_manifest(&self, manifest_path: &Path) -> Result<String, CommandError> {
        let input = read_project(manifest_path).map_err(CommandError::Invalid)?;
        let (snapshot_id, _) = analyze_any(&input, false, &mut self.cache_access(&input))?;
        Ok(snapshot_id)
    }

    pub fn build_manifest(
        &self,
        manifest_path: &Path,
        output: &Path,
    ) -> Result<ArtifactIdentity, CommandError> {
        self.build_with_context(manifest_path, output)
            .map_err(|(error, _)| error)
    }

    fn build_with_context(
        &self,
        manifest_path: &Path,
        output: &Path,
    ) -> Result<ArtifactIdentity, (CommandError, Option<String>)> {
        let mut input = read_project(manifest_path)
            .map_err(|diagnostic| (CommandError::Invalid(diagnostic), None))?;
        let compiled = compile_any(&input, &mut self.cache_access(&input)).map_err(|failure| {
            let snapshot_id = failure.snapshot_id.clone();
            (failure.into(), snapshot_id)
        })?;
        let snapshot_id = compiled.snapshot_id().to_owned();
        publish_build(&mut input, &compiled, output).map_err(|error| (error, Some(snapshot_id)))
    }
}

fn publish_build(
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
            let artifact = ArtifactV2::from_build(
                &input.manifest.language_profile,
                verified,
                BUILD_ID,
                &manifest_digest,
            )
            .map_err(CommandError::Invalid)?;
            artifact.encode().map_err(CommandError::Invalid)?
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
            RunOutput::V2(execute_v2(v2.verified(), limits_v2).map_err(CommandError::Failed)?)
        }
    };
    Ok((identity, output))
}

fn load_artifact(
    path: &Path,
    expected_snapshot: Option<&str>,
    expected_digest: Option<&str>,
) -> Result<(ArtifactIdentity, AnyVerifiedArtifact), CommandError> {
    let bytes = read_artifact(path).map_err(CommandError::Invalid)?;
    let artifact_digest = digest_bytes(&bytes);
    check_expectation("digest", expected_digest, &artifact_digest)?;
    let artifact = AnyVerifiedArtifact::decode_and_verify(&bytes).map_err(CommandError::Invalid)?;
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

impl Session {
    pub fn build_artifact(&self, manifest: &Path, output: &Path) -> Response {
        match self.build_with_context(manifest, output) {
            Ok(identity) => self.response(
                "build",
                Status::Ok,
                Some(identity.snapshot_id),
                Vec::new(),
                json!({
                    "artifact_format": identity.format,
                    "artifact_digest": identity.artifact_digest,
                    "target": identity.target,
                }),
            ),
            Err((error, snapshot_id)) => self.command_error("build", snapshot_id, error),
        }
    }

    pub fn run_artifact(
        &self,
        path: &Path,
        expected_snapshot: Option<&str>,
        expected_digest: Option<&str>,
        limits: RunLimits,
        max_frames: usize,
    ) -> Response {
        let (identity, artifact) = match load_artifact(path, expected_snapshot, expected_digest) {
            Ok(artifact) => artifact,
            Err(error) => return self.command_error("run", None, error),
        };
        let mut result = json!({
            "target": identity.target,
            "artifact_digest": identity.artifact_digest,
            "max_steps": limits.max_steps,
            "max_frames": max_frames,
        });
        let execution = match artifact {
            AnyVerifiedArtifact::V1(v1) => {
                execute_with_frame_limit(v1.verified(), limits, max_frames).map(|outcome| {
                    match outcome {
                        RunOutcome::I32(value) => json!(value),
                        RunOutcome::Unit => json!("unit"),
                    }
                })
            }
            AnyVerifiedArtifact::V2(v2) => {
                let limits_v2 = RunLimitsV2 {
                    max_steps: limits.max_steps,
                    max_frames,
                    ..RunLimitsV2::default()
                };
                execute_v2(v2.verified(), limits_v2).map(|values| {
                    if values.is_empty() {
                        json!("unit")
                    } else {
                        v2_outcome_to_json(&values)
                    }
                })
            }
        };
        match execution {
            Ok(language_result) => {
                result["language_result"] = language_result;
                self.response(
                    "run",
                    Status::Ok,
                    Some(identity.snapshot_id),
                    Vec::new(),
                    result,
                )
            }
            Err(diagnostic) => self.response(
                "run",
                Status::Failed,
                Some(identity.snapshot_id),
                vec![*diagnostic],
                result,
            ),
        }
    }

    pub fn invalid_request(&self, operation: &str, message: String) -> Response {
        self.command_error(
            operation,
            None,
            CommandError::Invalid(Diagnostic::project_config(
                "E-CLI-USAGE",
                message,
                "use utiny --help to see the accepted arguments",
            )),
        )
    }

    pub fn command_error(
        &self,
        operation: &str,
        snapshot_id: Option<String>,
        error: CommandError,
    ) -> Response {
        let (status, diagnostic) = match error {
            CommandError::Failed(diagnostic) => (Status::Failed, diagnostic),
            CommandError::Invalid(diagnostic) => (Status::Error, diagnostic),
        };
        self.response(
            operation,
            status,
            snapshot_id,
            vec![*diagnostic],
            Value::Null,
        )
    }
}

pub fn read_project(path: &Path) -> DiagnosticResult<ProjectInput> {
    let bytes =
        fs::read(path).map_err(|error| file_error("E-MANIFEST-READ", "read", path, error))?;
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

fn read_artifact(path: &Path) -> DiagnosticResult<Vec<u8>> {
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

fn check_expectation(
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

fn parent_directory(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn file_error(code: &str, operation: &str, path: &Path, error: io::Error) -> Box<Diagnostic> {
    Diagnostic::project_config(
        code,
        format!("cannot {operation} {}: {error}", path.display()),
        "check the path and file permissions",
    )
}

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_core::project::{Manifest, ProjectInput};
use utiny_core::source::digest_bytes;
use utiny_frontends::registry::ensure_builtin_registered;
use utiny_ir::artifact::{Artifact, MAX_ARTIFACT_BYTES};
use utiny_ir::v2::artifact::{AnyVerifiedArtifact, ArtifactV2};
use utiny_ir::v2::{RunLimitsV2, VmExecResult, execute_v2_with_output};
use utiny_ir::vm::execute_with_frame_limit;
pub use utiny_ir::vm::{
    DEFAULT_MAX_FRAMES, MAX_FRAME_BUDGET, MAX_STEP_BUDGET, RunLimits, RunOutcome,
};

use crate::cache::Reuse;
use crate::{
    BUILD_ID, CompileFailure, CompiledProgram, Session, analyze_any_with_session,
    compile_any_with_session, compile_any_with_session_extern,
};

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub enum CommandError {
    Failed(Box<Diagnostic>),
    Invalid(Box<Diagnostic>),
}

/// Pure-compiler diagnostic report returned on failed CLI/library commands.
#[derive(Debug, Clone)]
pub struct DiagnosticReport {
    pub exit_code: u8,
    pub diagnostics: Vec<Diagnostic>,
    pub sources: BTreeMap<String, String>,
    pub suppressed_cascade_count: usize,
    pub truncated_total: Option<usize>,
}

impl From<CommandError> for DiagnosticReport {
    fn from(error: CommandError) -> Self {
        let (exit_code, diag) = match error {
            CommandError::Failed(d) => (1, *d),
            CommandError::Invalid(d) => (2, *d),
        };
        Self {
            exit_code,
            diagnostics: vec![diag],
            sources: BTreeMap::new(),
            suppressed_cascade_count: 0,
            truncated_total: None,
        }
    }
}

impl From<Box<CompileFailure>> for CommandError {
    fn from(failure: Box<CompileFailure>) -> Self {
        Self::from(*failure)
    }
}

impl From<Box<CompileFailure>> for DiagnosticReport {
    fn from(failure: Box<CompileFailure>) -> Self {
        Self::from(*failure)
    }
}

impl From<CompileFailure> for CommandError {
    fn from(failure: CompileFailure) -> Self {
        let diag = failure.primary_diagnostic();
        if failure.snapshot_id.is_some() {
            Self::Failed(diag)
        } else {
            Self::Invalid(diag)
        }
    }
}

impl From<CompileFailure> for DiagnosticReport {
    fn from(failure: CompileFailure) -> Self {
        let exit_code = if failure.snapshot_id.is_some() { 1 } else { 2 };
        let truncated_total = failure
            .truncation
            .as_ref()
            .filter(|t| t.truncated)
            .map(|t| t.total_count);
        Self {
            exit_code,
            diagnostics: failure.diagnostics,
            sources: failure.sources,
            suppressed_cascade_count: failure.suppressed_cascade_count,
            truncated_total,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ArtifactIdentity {
    pub snapshot_id: String,
    pub artifact_digest: String,
    pub target: String,
    pub format: String,
}

/// Native (`--target native`) build request mirroring the CLI contract
/// (`SPEC-NATIVE-001` §3): emit form, backend, optimization, debug, safety, and
/// toolchain overrides. Defaults: `exe` emit, `llvm-ir` backend, opt 0, safety on.
#[derive(Debug, Clone)]
pub struct NativeBuildRequest {
    /// Downstream `CodegenBackend` id: `llvm-ir` (reads verified IR v2) or
    /// `c11-emit` (reads the SSA LIR).
    pub backend: String,
    pub emit: utiny_backend::spi::EmitKind,
    pub opt_level: u8,
    pub debug: bool,
    pub safety_checks: bool,
    pub cc_override: Option<std::path::PathBuf>,
    pub linker_override: Option<std::path::PathBuf>,
    pub cache_dir: Option<std::path::PathBuf>,
    /// Extra `-L DIR` library search paths (AC-NATIVE-07).
    pub link_dirs: Vec<std::path::PathBuf>,
    /// Extra `-l LIB` library names (AC-NATIVE-07).
    pub link_libs: Vec<String>,
}

impl Default for NativeBuildRequest {
    fn default() -> Self {
        Self {
            backend: utiny_backend::pipeline::DEFAULT_BACKEND.to_owned(),
            emit: utiny_backend::spi::EmitKind::Executable,
            opt_level: 0,
            debug: false,
            safety_checks: true,
            cc_override: None,
            linker_override: None,
            cache_dir: None,
            link_dirs: Vec::new(),
            link_libs: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct BuildArtifactResult {
    pub identity: ArtifactIdentity,
    pub warnings: Vec<Diagnostic>,
    pub sources: BTreeMap<String, String>,
    pub reuse: Reuse,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunOutput {
    V1(RunOutcome),
    V2(VmExecResult),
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
        let (snapshot_id, _, _, _) =
            analyze_any_with_session(self, &input, false, &mut self.cache_access(&input))?;
        Ok(snapshot_id)
    }

    pub fn build_manifest(
        &self,
        manifest_path: &Path,
        output: &Path,
    ) -> Result<ArtifactIdentity, CommandError> {
        let mut input = read_project(manifest_path).map_err(CommandError::Invalid)?;
        let mut cache = self.cache_access(&input);
        let (compiled, _, _) = compile_any_with_session(self, &input, &mut cache)?;
        publish_build(&mut input, &compiled, output)
    }

    pub fn build_project_artifact(
        &self,
        input: &ProjectInput,
        output: &Path,
    ) -> Result<BuildArtifactResult, DiagnosticReport> {
        let mut input = input.clone();
        let mut cache = self.cache_access(&input);
        let (compiled, warnings, sources) =
            compile_any_with_session(self, &input, &mut cache).map_err(DiagnosticReport::from)?;
        let reuse = cache.reuse;
        let identity =
            publish_build(&mut input, &compiled, output).map_err(DiagnosticReport::from)?;
        Ok(BuildArtifactResult {
            identity,
            warnings,
            sources,
            reuse,
        })
    }

    /// Builds the project into a standalone native artifact (`--target native`,
    /// `SPEC-NATIVE-001` AC-NATIVE-02/05/08). Compiles the whole program via the
    /// normal frontend/verify pipeline, then lowers it through the requested
    /// `utiny-backend` backend into the requested `EmitKind` instead of the
    /// default `.utir` envelope. An unknown backend id is a usage error.
    pub fn build_native_artifact(
        &self,
        input: &ProjectInput,
        output: &Path,
        request: &NativeBuildRequest,
    ) -> Result<BuildArtifactResult, DiagnosticReport> {
        // Native builds permit native-external imports (`-L DIR -l LIB` library
        // symbols survive whole-program linking as `extern_imports`, AC-NATIVE-07).
        let mut cache = self.cache_access(input);
        let (compiled, mut warnings, sources) =
            compile_any_with_session_extern(self, input, &mut cache, true)
                .map_err(DiagnosticReport::from)?;
        let reuse = cache.reuse;
        let CompiledProgram::V2(verified) = &compiled else {
            return Err(DiagnosticReport::from(CommandError::Invalid(
                Diagnostic::project_config(
                    "E-NATIVE-TARGET-MISMATCH",
                    "--target native requires a v2 IR language profile",
                    "use a c11/go1/c23/go1.27/py3/cpp20/rust2024 v2 profile for native builds",
                ),
            )));
        };
        let opts = utiny_backend::pipeline::NativeBuildOptions {
            cache_dir: request
                .cache_dir
                .clone()
                .unwrap_or_else(|| Path::new(".utiny/cache").to_path_buf()),
            debug: request.debug,
            opt_level: request.opt_level,
            safety_checks: request.safety_checks,
            sources: sources.clone(),
            cc_override: request.cc_override.clone(),
            link_dirs: request.link_dirs.clone(),
            link_libs: request.link_libs.clone(),
        };
        let backend = utiny_backend::registry::BackendRegistry::builtin()
            .get(&request.backend)
            .map_err(|d| DiagnosticReport::from(CommandError::Invalid(d)))?;
        let info = utiny_backend::pipeline::build_native_artifact_with_backend(
            verified,
            output,
            request.emit,
            &opts,
            backend.as_ref(),
        )
        .map_err(|d| DiagnosticReport::from(CommandError::Failed(d)))?;
        // AC-NATIVE-07: emit the suppressible W-NATIVE-SAFETY-DISABLED warning when
        // the user explicitly disables deterministic safety traps.
        if !request.safety_checks {
            let mut w = Diagnostic::project_config(
                "W-NATIVE-SAFETY-DISABLED",
                "deterministic runtime safety checks are disabled for this native build",
                "div-by-zero / overflow / bounds / null / shift / cast traps are suppressed; re-enable with `--safety-checks on` (default) to reproduce the VM's deterministic trap behavior",
            );
            w.severity = "warning".to_owned();
            warnings.push(*w);
        }
        let artifact_bytes = std::fs::read(&info.artifact_path).unwrap_or_default();
        Ok(BuildArtifactResult {
            identity: ArtifactIdentity {
                snapshot_id: compiled.snapshot_id().to_owned(),
                artifact_digest: digest_bytes(&artifact_bytes),
                target: "native".to_owned(),
                format: request.emit.as_str().to_owned(),
            },
            warnings,
            sources,
            reuse,
        })
    }

    pub fn build_manifest_report(
        &self,
        manifest_path: &Path,
        output: &Path,
    ) -> Result<BuildArtifactResult, DiagnosticReport> {
        let input = read_project(manifest_path)
            .map_err(|d| DiagnosticReport::from(CommandError::Invalid(d)))?;
        self.build_project_artifact(&input, output)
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
            RunOutput::V2(
                execute_v2_with_output(v2.verified(), limits_v2).map_err(CommandError::Failed)?,
            )
        }
    };
    Ok((identity, output))
}

fn load_artifact(
    path: &Path,
    expected_snapshot: Option<&str>,
    expected_digest: Option<&str>,
) -> Result<(ArtifactIdentity, AnyVerifiedArtifact), CommandError> {
    ensure_builtin_registered();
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

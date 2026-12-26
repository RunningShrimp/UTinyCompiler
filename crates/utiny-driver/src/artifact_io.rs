use crate::cache::Reuse;
use crate::workspace::ProjectInput;
use crate::{
    CompileFailure, CompiledProgram, Session, analyze_any_with_session,
    compile_any_with_session_extern,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use utiny_base::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_base::source::digest_bytes;
use utiny_base::workspace_model::Manifest;
use utiny_frontends::registry::ensure_builtin_registered;

// --- publish_build_fn ---
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub fn read_project(path: &Path) -> DiagnosticResult<ProjectInput> {
    ensure_builtin_registered();
    let bytes =
        fs::read(path).map_err(|error| file_error("E-MANIFEST-READ", "read", path, error))?;
    if let Ok(val) = serde_json::from_slice::<Value>(&bytes) {
        if val
            .get("language_profile")
            .and_then(Value::as_str)
            .is_some_and(utiny_frontends::profiles::is_v3_profile)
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

// --- temp_sequence ---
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
pub struct NativeArtifactIdentity {
    pub snapshot_id: String,
    pub artifact_digest: String,
    pub target: String,
    pub format: String,
}

/// Native build request mirroring the CLI contract (`SPEC-NATIVE-001` §3):
/// emit form, backend, optimization, debug, safety, sanitizers, and toolchain
/// overrides. Defaults: `exe` emit, `llvm-ir` backend, opt 0, safety on.
#[derive(Debug, Clone)]
pub struct NativeBuildRequest {
    /// Downstream `CodegenBackend` id: `llvm-ir` (reads verified IR v2).
    pub backend: String,
    pub emit: utiny_backend::spi::EmitKind,
    pub opt_level: u8,
    pub debug: bool,
    pub safety_checks: bool,
    pub cc_override: Option<std::path::PathBuf>,
    pub linker_override: Option<std::path::PathBuf>,
    /// Optional explicit toolchain `--sysroot=<path>` forwarded to clang/cc.
    pub sysroot: Option<std::path::PathBuf>,
    pub cache_dir: Option<std::path::PathBuf>,
    /// Extra `-L DIR` library search paths (AC-NATIVE-07).
    pub link_dirs: Vec<std::path::PathBuf>,
    /// Extra `-l LIB` library names (AC-NATIVE-07).
    pub link_libs: Vec<String>,
    /// Explicit utiny.abi.v1 target triple (ABI-IDENT-06); None = host.
    pub target_triple: Option<String>,
    /// LLVM sanitizers forwarded as `-fsanitize=<csv> -fno-omit-frame-pointer`.
    pub sanitizers: Vec<String>,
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
            sysroot: None,
            cache_dir: None,
            link_dirs: Vec::new(),
            link_libs: Vec::new(),
            target_triple: None,
            sanitizers: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct NativeBuildResult {
    pub identity: NativeArtifactIdentity,
    pub warnings: Vec<Diagnostic>,
    pub sources: BTreeMap<String, String>,
    pub reuse: Reuse,
}

impl Session {
    pub fn check_manifest(&self, manifest_path: &Path) -> Result<String, CommandError> {
        let input = read_project(manifest_path).map_err(CommandError::Invalid)?;
        let (snapshot_id, _, _, _, _) =
            analyze_any_with_session(self, &input, false, &mut self.cache_access(&input))?;
        Ok(snapshot_id)
    }

    /// Builds the project into a standalone native artifact (`--target native`,
    /// `SPEC-NATIVE-001` AC-NATIVE-02/05/08). Compiles the whole program via the
    /// normal frontend/verify pipeline, then lowers it through the requested
    /// `utiny-backend` backend into the requested `EmitKind`.
    pub fn build_native_artifact(
        &self,
        input: &ProjectInput,
        output: &Path,
        request: &NativeBuildRequest,
    ) -> Result<NativeBuildResult, DiagnosticReport> {
        // Native builds permit native-external imports (`-L DIR -l LIB` library
        // symbols survive whole-program linking as `extern_imports`, AC-NATIVE-07).
        let mut cache = self.cache_access(input);
        let (compiled, mut warnings, sources) =
            compile_any_with_session_extern(self, input, &mut cache, true)
                .map_err(DiagnosticReport::from)?;
        let reuse = cache.reuse;
        let CompiledProgram::V2(verified) = &compiled;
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
            linker_override: request.linker_override.clone(),
            sysroot: request.sysroot.clone(),
            link_dirs: request.link_dirs.clone(),
            link_libs: request.link_libs.clone(),
            target_triple: request.target_triple.clone(),
            sanitizers: request.sanitizers.clone(),
        };
        let backend = utiny_backend::registry::BackendRegistry::builtin()
            .get(&request.backend)
            .map_err(|d| DiagnosticReport::from(CommandError::Invalid(d)))?;
        // AC-NATIVE-07: emit the suppressible W-NATIVE-SAFETY-DISABLED warning when
        // the user explicitly disables deterministic safety traps. Under
        // --deny-warnings, upgrade to an error and abort before building/publishing
        // any native artifact (TEST-V2-DENY-WARN-01).
        if !request.safety_checks {
            let mut w = Diagnostic::project_config(
                "W-NATIVE-SAFETY-DISABLED",
                "deterministic runtime safety checks are disabled for this native build",
                "div-by-zero / overflow / bounds / null / shift / cast traps are suppressed; re-enable with `--safety-checks on` (default) for deterministic trap behavior",
            );
            if self.deny_warnings {
                w.severity = "error".to_owned();
                let mut diagnostics = warnings;
                diagnostics.push(*w);
                return Err(DiagnosticReport {
                    exit_code: 1,
                    diagnostics,
                    sources,
                    suppressed_cascade_count: 0,
                    truncated_total: None,
                });
            }
            w.severity = "warning".to_owned();
            warnings.push(*w);
        }
        let info = utiny_backend::pipeline::build_native_artifact_with_backend(
            verified,
            output,
            request.emit,
            &opts,
            backend.as_ref(),
        )
        .map_err(|d| DiagnosticReport::from(CommandError::Failed(d)))?;
        let artifact_bytes = std::fs::read(&info.artifact_path).unwrap_or_default();
        Ok(NativeBuildResult {
            identity: NativeArtifactIdentity {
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
}

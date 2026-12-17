use super::*;

pub(super) static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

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
    /// Explicit utiny.abi.v1 target triple (ABI-IDENT-06); None = host.
    pub target_triple: Option<String>,
    /// Caller-supplied downstream compiler flags (`--cc-arg`, FEAT-F-02),
    /// appended verbatim in command line order to every compile command the
    /// build spawns (whole-program objects, per-module `.o` and on-demand
    /// runtime archives) and folded into the toolchain fingerprint; never
    /// passed to a link command.
    pub cc_args: Vec<String>,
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
            target_triple: None,
            cc_args: Vec::new(),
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
        let (snapshot_id, _, _, _, _) =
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
    /// `SPEC-NATIVE-001` AC-NATIVE-02/05/08/12). The body lives in
    /// `native_build_fn.rs` (300-line layout rule): entry-less programs with a
    /// non-linked emit form (`obj`/`llvm-ir`/`c11`) emit their verified modules
    /// without linking (N-01), every other form keeps the whole-program path.
    pub fn build_native_artifact(
        &self,
        input: &ProjectInput,
        output: &Path,
        request: &NativeBuildRequest,
    ) -> Result<BuildArtifactResult, DiagnosticReport> {
        super::native_build_fn::build_native_artifact_with_request(self, input, output, request)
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

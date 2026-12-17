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
            linker_override: request.linker_override.clone(),
            link_dirs: request.link_dirs.clone(),
            link_libs: request.link_libs.clone(),
            target_triple: request.target_triple.clone(),
            cc_args: request.cc_args.clone(),
        };
        let backend = utiny_backend::registry::BackendRegistry::builtin()
            .get(&request.backend)
            .map_err(|d| DiagnosticReport::from(CommandError::Invalid(d)))?;
        // Route C (design 2026-12-11 §3.2): native lowering consumes real
        // bodies — materialize lazy side-table stubs before codegen.
        let verified = &utiny_ir::v2::materialize_lazy_functions(verified.clone())
            .map_err(|d| DiagnosticReport::from(CommandError::Failed(d)))?;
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
        // asm-cpp/0.1 (FEAT-F-04): audit note distinguishing the two stages —
        // stage 1 is utiny's preprocessor (the `--emit asm` text), stage 2 is
        // the downstream assembler invoked through the toolchain driver.
        if request.backend == "asm-emit" {
            let mut w = Diagnostic::project_config(
                "W-ASM-STAGES",
                "asm-cpp pipeline stages: utiny preprocesses, the downstream toolchain assembles",
                "the --emit asm text is utiny's stage-1 preprocessor output; the .o bytes are produced downstream by the assembler via the toolchain driver",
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

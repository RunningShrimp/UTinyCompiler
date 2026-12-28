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
    /// Enable cross-language LLVM 18 IR link-time optimization (`llvm-link` + `opt`).
    pub lto: bool,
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
            lto: false,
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
        let (snapshot_id, _, _, _, _, _) =
            analyze_any_with_session(self, &input, false, &mut self.cache_access(&input))?;
        Ok(snapshot_id)
    }

    /// Builds the project into a standalone native artifact (`--target native`,
    /// `SPEC-NATIVE-001` AC-NATIVE-02/05/08). Compiles the whole program via the
    /// normal frontend/verify pipeline, then lowers it through `utiny-backend`
    /// (IR v2) or `utiny-backend-llvm` (SSA IR v3) into the requested `EmitKind`.
    pub fn build_native_artifact(
        &self,
        input: &ProjectInput,
        output: &Path,
        request: &NativeBuildRequest,
    ) -> Result<NativeBuildResult, DiagnosticReport> {
        let ws_cfg = input.workspace.as_ref();
        let codegen_flags = match ws_cfg {
            Some(ws) => utiny_base::workspace_model::validate_codegen_flags(&ws.codegen_flags)
                .map_err(|d| DiagnosticReport::from(CommandError::Failed(d)))?,
            None => Vec::new(),
        };
        let llvm_emit = map_emit_kind(request.emit);
        let ssa_cfg = crate::parallel::SsaBuildConfig {
            target_triple: request
                .target_triple
                .clone()
                .or_else(|| ws_cfg.and_then(|w| w.target_triple.clone()))
                .unwrap_or_else(|| crate::parallel::host_default_triple().to_owned()),
            sysroot: request
                .sysroot
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
            freestanding: ws_cfg.is_some_and(|w| w.freestanding),
            unsigned_char: ws_cfg.is_some_and(|w| w.unsigned_char),
            short_wchar: ws_cfg.is_some_and(|w| w.short_wchar),
            undefs: ws_cfg.map(|w| w.undefs.clone()).unwrap_or_default(),
            codegen_flags,
            opt_level: request.opt_level,
            debug: request.debug,
            pic: llvm_emit == utiny_backend_llvm::EmitKind::SharedLib,
            lto: request.lto,
            bridge_build_kind: map_bridge_build_kind(request.emit),
            link_dirs: request
                .link_dirs
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect(),
            link_libs: request.link_libs.clone(),
            safety_checks: request.safety_checks,
            sanitizers: request.sanitizers.clone(),
            toolchain_fp: request
                .cc_override
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
        };
        let mut cache = self.cache_access(input);
        let (compiled, mut warnings, sources) =
            compile_any_with_session_extern(self, input, &mut cache, true, &ssa_cfg)
                .map_err(DiagnosticReport::from)?;
        let reuse = cache.reuse;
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

        let cache_dir = request
            .cache_dir
            .clone()
            .unwrap_or_else(|| Path::new(".utiny/cache").to_path_buf());
        match &compiled {
            CompiledProgram::V2(verified) => {
                let opts = utiny_backend::pipeline::NativeBuildOptions {
                    cache_dir,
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
            CompiledProgram::V3 { module, .. } => {
                let _backend = utiny_backend::registry::BackendRegistry::builtin()
                    .get(&request.backend)
                    .map_err(|d| DiagnosticReport::from(CommandError::Invalid(d)))?;
                let llvm_emit = map_emit_kind(request.emit);
                let emit_opts = utiny_backend_llvm::EmitOpts {
                    debug: request.debug,
                    opt_level: request.opt_level,
                    pic: llvm_emit == utiny_backend_llvm::EmitKind::SharedLib,
                    target_triple: request
                        .target_triple
                        .clone()
                        .or_else(|| Some(module.target_triple().to_owned())),
                    sanitizers: request.sanitizers.clone(),
                    codegen_flags: ssa_cfg.codegen_flags.clone(),
                };
                if llvm_emit == utiny_backend_llvm::EmitKind::LlvmIr {
                    let unit =
                        utiny_backend_llvm::emit_ssa_module(module, &emit_opts).map_err(|bag| {
                            DiagnosticReport {
                                exit_code: 1,
                                diagnostics: bag.items().to_vec(),
                                sources: sources.clone(),
                                suppressed_cascade_count: 0,
                                truncated_total: None,
                            }
                        })?;
                    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
                        fs::create_dir_all(parent).map_err(|e| {
                            DiagnosticReport::from(CommandError::Failed(file_error(
                                "E-NATIVE-WRITE",
                                "create dir for",
                                parent,
                                e,
                            )))
                        })?;
                    }
                    publish(output, unit.llvm_ir.as_bytes()).map_err(|e| {
                        DiagnosticReport::from(CommandError::Failed(file_error(
                            "E-NATIVE-WRITE",
                            "write",
                            output,
                            e,
                        )))
                    })?;
                    warnings.extend(unit.warnings);
                } else {
                    let toolchain = utiny_backend_llvm::HostToolchain::discover(
                        utiny_backend_llvm::ToolchainConfig {
                            cc_override: request.cc_override.clone(),
                            linker_override: request.linker_override.clone(),
                            sysroot: request.sysroot.clone(),
                            target_triple: emit_opts.target_triple.clone(),
                            llvm_link_override: None,
                            opt_override: None,
                        },
                        std::sync::Arc::new(utiny_backend_llvm::ProcessToolchainPort),
                    )
                    .map_err(|d| DiagnosticReport::from(CommandError::Failed(d)))?;
                    let link_opts = utiny_backend_llvm::LinkOpts {
                        debug: request.debug,
                        nostdlib: false,
                        link_dirs: request.link_dirs.clone(),
                        link_libs: request.link_libs.clone(),
                        sanitizers: request.sanitizers.clone(),
                        extra_args: Vec::new(),
                    };
                    let unit = toolchain
                        .build_module(
                            &utiny_backend_llvm::LlvmSsaEmitter,
                            module,
                            llvm_emit,
                            output,
                            &emit_opts,
                            &link_opts,
                        )
                        .map_err(|bag| DiagnosticReport {
                            exit_code: 1,
                            diagnostics: bag.items().to_vec(),
                            sources: sources.clone(),
                            suppressed_cascade_count: 0,
                            truncated_total: None,
                        })?;
                    warnings.extend(unit.warnings);
                }
                let artifact_bytes = std::fs::read(output).unwrap_or_default();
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
            CompiledProgram::Mixed { v2, v3 } => {
                let backend = utiny_backend::registry::BackendRegistry::builtin()
                    .get(&request.backend)
                    .map_err(|d| DiagnosticReport::from(CommandError::Invalid(d)))?;
                let cg_opts = utiny_backend::spi::CodegenOptions {
                    debug: request.debug,
                    safety_checks: request.safety_checks,
                    opt_level: request.opt_level,
                    sources: sources.clone(),
                    target_triple: request.target_triple.clone(),
                    sanitizers: request.sanitizers.clone(),
                };
                let v2_ll = backend
                    .compile_program_ir(v2, utiny_backend::spi::EmitKind::LlvmIr, &cg_opts)
                    .map_err(|d| DiagnosticReport::from(CommandError::Failed(d)))?
                    .text;
                let llvm_emit = map_emit_kind(request.emit);
                let emit_opts = utiny_backend_llvm::EmitOpts {
                    debug: request.debug,
                    opt_level: request.opt_level,
                    pic: llvm_emit == utiny_backend_llvm::EmitKind::SharedLib,
                    target_triple: request
                        .target_triple
                        .clone()
                        .or_else(|| Some(v3.target_triple().to_owned())),
                    sanitizers: request.sanitizers.clone(),
                    codegen_flags: ssa_cfg.codegen_flags.clone(),
                };
                let v3_unit =
                    utiny_backend_llvm::emit_ssa_module(v3, &emit_opts).map_err(|bag| {
                        DiagnosticReport {
                            exit_code: 1,
                            diagnostics: bag.items().to_vec(),
                            sources: sources.clone(),
                            suppressed_cascade_count: 0,
                            truncated_total: None,
                        }
                    })?;
                warnings.extend(v3_unit.warnings);
                if llvm_emit == utiny_backend_llvm::EmitKind::LlvmIr {
                    let combined = format!(
                        "; === utiny.ir.v2 ===\n{v2_ll}\n; === utiny.ir.v3 ===\n{}\n",
                        v3_unit.llvm_ir
                    );
                    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
                        fs::create_dir_all(parent).map_err(|e| {
                            DiagnosticReport::from(CommandError::Failed(file_error(
                                "E-NATIVE-WRITE",
                                "create dir for",
                                parent,
                                e,
                            )))
                        })?;
                    }
                    publish(output, combined.as_bytes()).map_err(|e| {
                        DiagnosticReport::from(CommandError::Failed(file_error(
                            "E-NATIVE-WRITE",
                            "write",
                            output,
                            e,
                        )))
                    })?;
                } else if llvm_emit == utiny_backend_llvm::EmitKind::Object {
                    return Err(DiagnosticReport::from(CommandError::Invalid(
                        Diagnostic::project_config(
                            "E-NATIVE-EMIT-UNSUPPORTED",
                            "cannot emit a single relocatable object file for a mixed v2+v3 workspace",
                            "use --emit exe, cdylib, or staticlib for mixed workspaces",
                        ),
                    )));
                } else {
                    let v2_driver = utiny_backend::driver::ToolchainDriver::discover(
                        utiny_backend::driver::ToolchainOptions {
                            cc_override: request.cc_override.clone(),
                            linker_override: request.linker_override.clone(),
                            sysroot: request.sysroot.clone(),
                            target_triple_override: request.target_triple.clone(),
                        },
                    )
                    .map_err(|d| DiagnosticReport::from(CommandError::Failed(d)))?;
                    let is_pic = llvm_emit == utiny_backend_llvm::EmitKind::SharedLib;
                    let v2_obj = v2_driver
                        .compile_ll_text_to_object_with_pic(
                            &v2_ll,
                            request.opt_level,
                            request.debug,
                            is_pic,
                            &request.sanitizers,
                        )
                        .map_err(|d| DiagnosticReport::from(CommandError::Failed(d)))?;
                    let v3_toolchain = utiny_backend_llvm::HostToolchain::discover(
                        utiny_backend_llvm::ToolchainConfig {
                            cc_override: request.cc_override.clone(),
                            linker_override: request.linker_override.clone(),
                            sysroot: request.sysroot.clone(),
                            target_triple: emit_opts.target_triple.clone(),
                            llvm_link_override: None,
                            opt_override: None,
                        },
                        std::sync::Arc::new(utiny_backend_llvm::ProcessToolchainPort),
                    )
                    .map_err(|d| DiagnosticReport::from(CommandError::Failed(d)))?;
                    let v3_obj = v3_toolchain
                        .compile_ir_to_object(
                            &v3_unit.llvm_ir,
                            &utiny_backend_llvm::CompileObjectOpts {
                                opt_level: request.opt_level,
                                debug: request.debug,
                                pic: is_pic,
                                sanitizers: request.sanitizers.clone(),
                                codegen_flags: ssa_cfg.codegen_flags.clone(),
                            },
                        )
                        .map_err(|d| DiagnosticReport::from(CommandError::Failed(d)))?;
                    let comps = utiny_backend::runtime::required_components(
                        v2.program(),
                        request.safety_checks,
                    );
                    let mut runtime_objs = Vec::new();
                    for comp in &comps {
                        let p = v2_driver
                            .ensure_runtime_object(
                                *comp,
                                &cache_dir,
                                request.opt_level,
                                request.safety_checks,
                                &request.sanitizers,
                            )
                            .map_err(|d| DiagnosticReport::from(CommandError::Failed(d)))?;
                        runtime_objs.push(p);
                    }
                    let objs = vec![v2_obj, v3_obj];
                    match llvm_emit {
                        utiny_backend_llvm::EmitKind::StaticLib => {
                            let mut rt_bytes = Vec::new();
                            for p in &runtime_objs {
                                rt_bytes.push((
                                    p.file_name()
                                        .and_then(|n| n.to_str())
                                        .unwrap_or("rt.o")
                                        .to_owned(),
                                    fs::read(p).unwrap_or_default(),
                                ));
                            }
                            let mut members = vec![
                                utiny_backend_llvm::ArchiveMemberInput {
                                    name: "utiny_v2.o",
                                    bytes: &objs[0],
                                },
                                utiny_backend_llvm::ArchiveMemberInput {
                                    name: "utiny_v3.o",
                                    bytes: &objs[1],
                                },
                            ];
                            for (name, bytes) in &rt_bytes {
                                members.push(utiny_backend_llvm::ArchiveMemberInput {
                                    name: name.as_str(),
                                    bytes: bytes.as_slice(),
                                });
                            }
                            v3_toolchain
                                .build_staticlib(&members, output)
                                .map_err(|d| DiagnosticReport::from(CommandError::Failed(d)))?;
                        }
                        utiny_backend_llvm::EmitKind::SharedLib => {
                            v2_driver
                                .link_shared(
                                    &objs,
                                    &runtime_objs,
                                    output,
                                    &cache_dir,
                                    request.debug,
                                    &request.link_dirs,
                                    &request.link_libs,
                                    &request.sanitizers,
                                )
                                .map_err(|d| DiagnosticReport::from(CommandError::Failed(d)))?;
                        }
                        utiny_backend_llvm::EmitKind::Executable => {
                            v2_driver
                                .link_executable(
                                    &objs,
                                    &runtime_objs,
                                    output,
                                    &cache_dir,
                                    request.debug,
                                    &request.link_dirs,
                                    &request.link_libs,
                                    &request.sanitizers,
                                )
                                .map_err(|d| DiagnosticReport::from(CommandError::Failed(d)))?;
                        }
                        _ => {}
                    }
                }
                let artifact_bytes = std::fs::read(output).unwrap_or_default();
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
            CompiledProgram::Bridge { ssa, bridges, .. } => {
                publish_bridge_artifact(
                    compiled.snapshot_id(),
                    ssa.as_ref(),
                    bridges,
                    output,
                    request,
                    &ssa_cfg.target_triple,
                    &ssa_cfg.codegen_flags,
                    &mut warnings,
                    &sources,
                )?;
                let artifact_bytes = fs::read(output).map_err(|e| {
                    DiagnosticReport::from(CommandError::Failed(file_error(
                        "E-NATIVE-WRITE",
                        "read",
                        output,
                        e,
                    )))
                })?;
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
    }
}

fn publish_with_mode(path: &Path, bytes: &[u8], executable: bool) -> Result<(), DiagnosticReport> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| {
            DiagnosticReport::from(CommandError::Failed(file_error(
                "E-NATIVE-WRITE",
                "create dir for",
                parent,
                e,
            )))
        })?;
    }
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
            Err(error) => {
                return Err(DiagnosticReport::from(CommandError::Failed(file_error(
                    "E-NATIVE-WRITE",
                    "create temp for",
                    path,
                    error,
                ))));
            }
        }
    };
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    #[cfg(unix)]
    if executable && written.is_ok() {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::metadata(&temp_path) {
            let mut perms = meta.permissions();
            perms.set_mode(0o755);
            let _ = fs::set_permissions(&temp_path, perms);
        }
    }
    #[cfg(not(unix))]
    let _ = executable;
    let res = written.and_then(|()| fs::rename(&temp_path, path));
    if let Err(error) = res {
        let _ = fs::remove_file(&temp_path);
        return Err(DiagnosticReport::from(CommandError::Failed(file_error(
            "E-NATIVE-WRITE",
            "write",
            path,
            error,
        ))));
    }
    Ok(())
}

fn collect_bridge_link_flags(
    request_libs: &[String],
    bridges: &[utiny_frontends::spi::BridgeCompileOutput],
) -> (Vec<String>, Vec<String>) {
    let mut link_libs = request_libs.to_vec();
    let mut extra_args = Vec::new();
    for br in bridges {
        link_libs.extend(br.extra_link_libs.iter().cloned());
        extra_args.extend(br.extra_link_args.iter().cloned());
    }
    (link_libs, extra_args)
}

fn bag_report(
    bag: utiny_base::DiagnosticBag,
    sources: &BTreeMap<String, String>,
) -> DiagnosticReport {
    DiagnosticReport {
        exit_code: 1,
        diagnostics: bag.items().to_vec(),
        sources: sources.clone(),
        suppressed_cascade_count: 0,
        truncated_total: None,
    }
}

fn emit_unsupported(msg: &str, help: &str) -> DiagnosticReport {
    DiagnosticReport::from(CommandError::Invalid(Diagnostic::project_config(
        "E-NATIVE-EMIT-UNSUPPORTED",
        msg,
        help,
    )))
}

#[allow(clippy::too_many_arguments)]
fn publish_bridge_artifact(
    _snapshot_id: &str,
    ssa: Option<&utiny_ir::ssa::SsaModule<utiny_ir::ssa::Verified>>,
    bridges: &[utiny_frontends::spi::BridgeCompileOutput],
    output: &Path,
    request: &NativeBuildRequest,
    default_target_triple: &str,
    codegen_flags: &[String],
    warnings: &mut Vec<Diagnostic>,
    sources: &BTreeMap<String, String>,
) -> Result<(), DiagnosticReport> {
    use utiny_backend_llvm::{
        ArchiveMemberInput, CompileObjectOpts, EmitKind, EmitOpts, HostToolchain, LinkInput,
        LinkOpts, ProcessToolchainPort, ToolchainConfig,
    };
    use utiny_frontends::spi::BridgeArtifact;

    let llvm_emit = map_emit_kind(request.emit);
    let (link_libs, extra_args) = collect_bridge_link_flags(&request.link_libs, bridges);
    let mut artifacts: Vec<&BridgeArtifact> = Vec::new();
    for br in bridges {
        artifacts.extend(br.artifacts.iter());
    }
    let eff_target = request
        .target_triple
        .clone()
        .or_else(|| ssa.map(|m| m.target_triple().to_owned()))
        .or_else(|| (!default_target_triple.is_empty()).then(|| default_target_triple.to_owned()));
    if let (Some(m), Some(req_triple)) = (ssa, eff_target.as_deref()) {
        if m.target_triple() != req_triple {
            return Err(DiagnosticReport::from(CommandError::Failed(
                Diagnostic::project_config(
                    "E-ABI-TARGET-UNSUPPORTED",
                    format!(
                        "SSA module target triple `{}` does not match requested target `{req_triple}`",
                        m.target_triple()
                    ),
                    "configure the project manifest and --target-triple with the same target triple",
                ),
            )));
        }
    }
    let emit_opts = EmitOpts {
        debug: request.debug,
        opt_level: request.opt_level,
        pic: llvm_emit == EmitKind::SharedLib,
        target_triple: eff_target.clone(),
        sanitizers: request.sanitizers.clone(),
        codegen_flags: codegen_flags.to_vec(),
    };
    let discover_tc = || -> Result<HostToolchain, DiagnosticReport> {
        HostToolchain::discover(
            ToolchainConfig {
                cc_override: request.cc_override.clone(),
                linker_override: request.linker_override.clone(),
                sysroot: request.sysroot.clone(),
                target_triple: eff_target.clone(),
                llvm_link_override: None,
                opt_override: None,
            },
            std::sync::Arc::new(ProcessToolchainPort),
        )
        .map_err(|d| DiagnosticReport::from(CommandError::Failed(d)))
    };

    let foreign_llvm_major = artifacts.iter().find_map(|a| match a {
        BridgeArtifact::ForeignLlvmIr { llvm_major, .. } => Some(*llvm_major),
        _ => None,
    });
    let toolchain_skew_err = |major: u32, reason: &str| -> DiagnosticReport {
        DiagnosticReport::from(CommandError::Failed(Diagnostic::project_config(
            "E-NATIVE-TOOLCHAIN-FAILED",
            format!("foreign LLVM {major} IR {reason}"),
            "build without --lto and use --emit llvm-ir to inspect foreign IR, or emit ObjectFile/StaticArchive for native linking",
        )))
    };

    // Case 1: --emit llvm-ir
    if llvm_emit == EmitKind::LlvmIr {
        if artifacts.iter().any(|a| {
            !matches!(
                a,
                BridgeArtifact::Llvm18Ir { .. } | BridgeArtifact::ForeignLlvmIr { .. }
            )
        }) {
            return Err(emit_unsupported(
                "cannot emit llvm-ir when a bridge module produced non-IR binary artifacts",
                "emit exe, cdylib, or staticlib, or configure the bridge to emit LLVM IR",
            ));
        }
        if let Some(major) = foreign_llvm_major {
            if request.lto {
                return Err(toolchain_skew_err(
                    major,
                    "cannot participate in LLVM-18 LTO",
                ));
            }
            let mut verbatim = Vec::new();
            if let Some(m) = ssa {
                let unit = utiny_backend_llvm::emit_ssa_module(m, &emit_opts)
                    .map_err(|bag| bag_report(bag, sources))?;
                warnings.extend(unit.warnings);
                verbatim.push(unit.llvm_ir);
            }
            for art in &artifacts {
                match art {
                    BridgeArtifact::Llvm18Ir { ir_text, .. }
                    | BridgeArtifact::ForeignLlvmIr { ir_text, .. } => {
                        verbatim.push(ir_text.clone());
                    }
                    _ => {}
                }
            }
            let text = if verbatim.len() == 1 {
                verbatim.into_iter().next().expect("single IR module")
            } else {
                verbatim.join("\n; === utiny bridge module ===\n")
            };
            return publish_with_mode(output, text.as_bytes(), false);
        }
        let mut ir_modules = Vec::new();
        if let Some(m) = ssa {
            let unit = utiny_backend_llvm::emit_ssa_module(m, &emit_opts)
                .map_err(|bag| bag_report(bag, sources))?;
            warnings.extend(unit.warnings);
            ir_modules.push(unit.llvm_ir);
        }
        for art in &artifacts {
            if let BridgeArtifact::Llvm18Ir { ir_text, .. } = art {
                ir_modules.push(ir_text.clone());
            }
        }
        if ir_modules.is_empty() {
            return Err(emit_unsupported(
                "no LLVM 18 IR modules were produced for --emit llvm-ir",
                "ensure the bridge emits BridgeArtifact::Llvm18Ir or includes an SSA v3 module",
            ));
        }
        let text = if request.lto {
            let tc = discover_tc()?;
            let refs: Vec<&str> = ir_modules.iter().map(String::as_str).collect();
            let eff_opt = if request.opt_level == 0 {
                2
            } else {
                request.opt_level
            };
            tc.link_and_optimize_llvm_ir(&refs, eff_opt)
                .map_err(|d| DiagnosticReport::from(CommandError::Failed(d)))?
        } else if ir_modules.len() == 1 {
            ir_modules.into_iter().next().expect("single IR module")
        } else {
            ir_modules.join("\n; === utiny bridge module ===\n")
        };
        return publish_with_mode(output, text.as_bytes(), false);
    }

    if let Some(major) = foreign_llvm_major {
        return Err(toolchain_skew_err(
            major,
            "cannot be lowered or linked by the LLVM-18 backend",
        ));
    }

    // Case 2: single pre-linked binary from a pure bridge module.
    if ssa.is_none() && artifacts.len() == 1 {
        if let BridgeArtifact::LinkedBinary { bytes } = artifacts[0] {
            if !matches!(
                llvm_emit,
                EmitKind::Executable | EmitKind::SharedLib | EmitKind::StaticLib
            ) {
                return Err(emit_unsupported(
                    "BridgeArtifact::LinkedBinary cannot be published for --emit llvm-ir or --emit obj",
                    "use --emit exe, cdylib, or staticlib for pre-linked bridge outputs",
                ));
            }
            return publish_with_mode(output, bytes, llvm_emit == EmitKind::Executable);
        }
    }
    if artifacts
        .iter()
        .any(|a| matches!(a, BridgeArtifact::LinkedBinary { .. }))
    {
        return Err(emit_unsupported(
            "BridgeArtifact::LinkedBinary cannot be combined with other artifacts or SSA modules",
            "emit ObjectFile, StaticArchive, or Llvm18Ir for multi-unit linking",
        ));
    }

    let link_opts = LinkOpts {
        debug: request.debug,
        nostdlib: false,
        link_dirs: request.link_dirs.clone(),
        link_libs,
        sanitizers: request.sanitizers.clone(),
        extra_args,
    };

    // Case 3: cross-language LLVM 18 LTO when every bridge artifact is LLVM IR.
    let all_ir = artifacts
        .iter()
        .all(|a| matches!(a, BridgeArtifact::Llvm18Ir { .. }));
    if request.lto && all_ir && (ssa.is_some() || !artifacts.is_empty()) {
        let mut ir_modules = Vec::new();
        if let Some(m) = ssa {
            let unit = utiny_backend_llvm::emit_ssa_module(m, &emit_opts)
                .map_err(|bag| bag_report(bag, sources))?;
            warnings.extend(unit.warnings);
            ir_modules.push(unit.llvm_ir);
        }
        for art in &artifacts {
            if let BridgeArtifact::Llvm18Ir { ir_text, .. } = art {
                ir_modules.push(ir_text.clone());
            }
        }
        let tc = discover_tc()?;
        let refs: Vec<&str> = ir_modules.iter().map(String::as_str).collect();
        let eff_opt = if request.opt_level == 0 {
            2
        } else {
            request.opt_level
        };
        let merged_ir = tc
            .link_and_optimize_llvm_ir(&refs, eff_opt)
            .map_err(|d| DiagnosticReport::from(CommandError::Failed(d)))?;
        let obj_bytes = tc
            .compile_ir_to_object(
                &merged_ir,
                &CompileObjectOpts {
                    opt_level: eff_opt,
                    debug: request.debug,
                    pic: llvm_emit == EmitKind::SharedLib,
                    sanitizers: request.sanitizers.clone(),
                    codegen_flags: codegen_flags.to_vec(),
                },
            )
            .map_err(|d| DiagnosticReport::from(CommandError::Failed(d)))?;
        return match llvm_emit {
            EmitKind::LlvmIr => Ok(()),
            EmitKind::Object => publish_with_mode(output, &obj_bytes, false),
            EmitKind::StaticLib => tc
                .build_staticlib(
                    &[ArchiveMemberInput {
                        name: "utiny_lto.o",
                        bytes: &obj_bytes,
                    }],
                    output,
                )
                .map_err(|d| DiagnosticReport::from(CommandError::Failed(d))),
            EmitKind::SharedLib => tc
                .link_shared_inputs(
                    &[LinkInput::Object {
                        name: "utiny_lto.o".to_owned(),
                        bytes: obj_bytes,
                    }],
                    output,
                    &link_opts,
                )
                .map_err(|d| DiagnosticReport::from(CommandError::Failed(d))),
            EmitKind::Executable => tc
                .link_executable_inputs(
                    &[LinkInput::Object {
                        name: "utiny_lto.o".to_owned(),
                        bytes: obj_bytes,
                    }],
                    output,
                    &link_opts,
                )
                .map_err(|d| DiagnosticReport::from(CommandError::Failed(d))),
        };
    }

    // Case 4: standard narrow-waist multi-unit compile & link.
    let tc = discover_tc()?;
    let obj_opts = CompileObjectOpts {
        opt_level: request.opt_level,
        debug: request.debug,
        pic: llvm_emit == EmitKind::SharedLib,
        sanitizers: request.sanitizers.clone(),
        codegen_flags: codegen_flags.to_vec(),
    };
    let mut inputs: Vec<LinkInput> = Vec::new();
    if let Some(m) = ssa {
        let unit = utiny_backend_llvm::emit_ssa_module(m, &emit_opts)
            .map_err(|bag| bag_report(bag, sources))?;
        warnings.extend(unit.warnings);
        let bytes = tc
            .compile_ir_to_object(&unit.llvm_ir, &obj_opts)
            .map_err(|d| DiagnosticReport::from(CommandError::Failed(d)))?;
        inputs.push(LinkInput::Object {
            name: "ssa_linked.o".to_owned(),
            bytes,
        });
    }
    for art in artifacts {
        match art {
            BridgeArtifact::Llvm18Ir { module_id, ir_text } => {
                let bytes = tc
                    .compile_ir_to_object(ir_text, &obj_opts)
                    .map_err(|d| DiagnosticReport::from(CommandError::Failed(d)))?;
                inputs.push(LinkInput::Object {
                    name: format!("{module_id}.o"),
                    bytes,
                });
            }
            BridgeArtifact::ObjectFile { name, bytes } => {
                inputs.push(LinkInput::Object {
                    name: name.clone(),
                    bytes: bytes.clone(),
                });
            }
            BridgeArtifact::StaticArchive { name, bytes } => {
                inputs.push(LinkInput::Archive {
                    name: name.clone(),
                    bytes: bytes.clone(),
                });
            }
            BridgeArtifact::ForeignLlvmIr { llvm_major, .. } => {
                return Err(toolchain_skew_err(
                    *llvm_major,
                    "cannot be lowered or linked by the LLVM-18 backend",
                ));
            }
            BridgeArtifact::LinkedBinary { .. } => {
                return Err(emit_unsupported(
                    "BridgeArtifact::LinkedBinary cannot be linked alongside other units",
                    "emit ObjectFile, StaticArchive, or Llvm18Ir",
                ));
            }
        }
    }
    if inputs.is_empty() {
        return Err(emit_unsupported(
            "no linkable artifacts were produced by bridge modules",
            "ensure each bridge module emits at least one object, archive, or LLVM IR artifact",
        ));
    }

    match llvm_emit {
        EmitKind::LlvmIr => Ok(()),
        EmitKind::Object => {
            if inputs.len() == 1 {
                if let LinkInput::Object { bytes, .. } = &inputs[0] {
                    return publish_with_mode(output, bytes, false);
                }
            }
            Err(emit_unsupported(
                "cannot emit a single object file from multiple inputs or static archives",
                "use --emit exe, cdylib, staticlib, or --lto with IR-only modules",
            ))
        }
        EmitKind::StaticLib => {
            let arch_count = inputs
                .iter()
                .filter(|i| matches!(i, LinkInput::Archive { .. }))
                .count();
            if arch_count == 1 && inputs.len() == 1 {
                if let LinkInput::Archive { bytes, .. } = &inputs[0] {
                    return publish_with_mode(output, bytes, false);
                }
            }
            if arch_count > 0 {
                return Err(emit_unsupported(
                    "cannot bundle static archives directly into --emit staticlib",
                    "emit ObjectFile or Llvm18Ir inputs when targeting staticlib",
                ));
            }
            let members: Vec<ArchiveMemberInput<'_>> = inputs
                .iter()
                .filter_map(|i| match i {
                    LinkInput::Object { name, bytes } => Some(ArchiveMemberInput {
                        name: name.as_str(),
                        bytes: bytes.as_slice(),
                    }),
                    LinkInput::Archive { .. } => None,
                })
                .collect();
            tc.build_staticlib(&members, output)
                .map_err(|d| DiagnosticReport::from(CommandError::Failed(d)))
        }
        EmitKind::SharedLib => tc
            .link_shared_inputs(&inputs, output, &link_opts)
            .map_err(|d| DiagnosticReport::from(CommandError::Failed(d))),
        EmitKind::Executable => tc
            .link_executable_inputs(&inputs, output, &link_opts)
            .map_err(|d| DiagnosticReport::from(CommandError::Failed(d))),
    }
}

fn map_emit_kind(emit: utiny_backend::spi::EmitKind) -> utiny_backend_llvm::EmitKind {
    match emit {
        utiny_backend::spi::EmitKind::LlvmIr => utiny_backend_llvm::EmitKind::LlvmIr,
        utiny_backend::spi::EmitKind::Object => utiny_backend_llvm::EmitKind::Object,
        utiny_backend::spi::EmitKind::StaticLib => utiny_backend_llvm::EmitKind::StaticLib,
        utiny_backend::spi::EmitKind::SharedLib => utiny_backend_llvm::EmitKind::SharedLib,
        utiny_backend::spi::EmitKind::Executable => utiny_backend_llvm::EmitKind::Executable,
    }
}

fn map_bridge_build_kind(
    emit: utiny_backend::spi::EmitKind,
) -> utiny_frontends::spi::BridgeBuildKind {
    match emit {
        utiny_backend::spi::EmitKind::LlvmIr => utiny_frontends::spi::BridgeBuildKind::LlvmIr,
        utiny_backend::spi::EmitKind::Object => utiny_frontends::spi::BridgeBuildKind::Object,
        utiny_backend::spi::EmitKind::StaticLib => utiny_frontends::spi::BridgeBuildKind::StaticLib,
        utiny_backend::spi::EmitKind::SharedLib => utiny_frontends::spi::BridgeBuildKind::SharedLib,
        utiny_backend::spi::EmitKind::Executable => {
            utiny_frontends::spi::BridgeBuildKind::Executable
        }
    }
}

#[cfg(test)]
mod tests {
    use utiny_base::DiagnosticBag;
    use utiny_frontends::spi::{BridgeAbiSurface, BridgeCompileOutput};

    use crate::artifact_io::collect_bridge_link_flags;

    fn empty_bridge(module_id: &str, libs: &[&str], args: &[&str]) -> BridgeCompileOutput {
        BridgeCompileOutput {
            module_id: module_id.to_owned(),
            source_digest: String::new(),
            interface_digest: String::new(),
            ssa_modules: Vec::new(),
            artifacts: Vec::new(),
            abi_surface: BridgeAbiSurface::default(),
            extra_link_libs: libs.iter().map(|s| (*s).to_owned()).collect(),
            extra_link_args: args.iter().map(|s| (*s).to_owned()).collect(),
            diagnostics: DiagnosticBag::default(),
        }
    }

    #[test]
    fn test_v2_bridge_collect_link_flags_preserves_order_and_repeats() {
        let req_libs = vec!["req1".to_owned(), "req2".to_owned()];
        let bridges = vec![
            empty_bridge(
                "m1",
                &["foo", "bar"],
                &["-Wl,--whole-archive", "a.a", "-Wl,--no-whole-archive"],
            ),
            empty_bridge(
                "m2",
                &["foo", "req1"],
                &["-Wl,--whole-archive", "b.a", "-Wl,--no-whole-archive"],
            ),
        ];
        let (libs, args) = collect_bridge_link_flags(&req_libs, &bridges);
        assert_eq!(libs, vec!["req1", "req2", "foo", "bar", "foo", "req1"]);
        assert_eq!(
            args,
            vec![
                "-Wl,--whole-archive",
                "a.a",
                "-Wl,--no-whole-archive",
                "-Wl,--whole-archive",
                "b.a",
                "-Wl,--no-whole-archive",
            ]
        );
    }

    #[test]
    fn test_v2_bridge_foreign_llvm_ir_contract() {
        use std::collections::BTreeMap;
        use utiny_backend::spi::EmitKind;
        use utiny_frontends::spi::BridgeArtifact;

        use crate::artifact_io::{NativeBuildRequest, publish_bridge_artifact};

        struct TempDirGuard(std::path::PathBuf);
        impl Drop for TempDirGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = TempDirGuard(
            std::env::temp_dir().join(format!("utiny-foreign-ir-test-{}", std::process::id())),
        );
        let _ = std::fs::remove_dir_all(&dir.0);
        std::fs::create_dir_all(&dir.0).unwrap();
        let mut br = empty_bridge("rs", &[], &[]);
        br.artifacts.push(BridgeArtifact::ForeignLlvmIr {
            module_id: "rs".to_owned(),
            llvm_major: 23,
            ir_text: "; foreign LLVM 23 IR\ndefine void @f() { ret void }\n".to_owned(),
        });
        let bridges = vec![br];
        let sources = BTreeMap::new();
        let mut warnings = Vec::new();

        // Verbatim publish succeeds for --emit llvm-ir without --lto.
        let ll_out = dir.0.join("out.ll");
        let req_ll = NativeBuildRequest {
            emit: EmitKind::LlvmIr,
            lto: false,
            ..NativeBuildRequest::default()
        };
        publish_bridge_artifact(
            "s",
            None,
            &bridges,
            &ll_out,
            &req_ll,
            "",
            &[],
            &mut warnings,
            &sources,
        )
        .expect("ForeignLlvmIr must publish verbatim for --emit llvm-ir");
        assert!(
            std::fs::read_to_string(&ll_out)
                .unwrap()
                .contains("; foreign LLVM 23 IR")
        );

        // Reject Object, Executable, and LlvmIr+LTO with E-NATIVE-TOOLCHAIN-FAILED.
        for (emit, lto, name) in [
            (EmitKind::LlvmIr, true, "lto.ll"),
            (EmitKind::Object, false, "out.o"),
            (EmitKind::Executable, false, "out.bin"),
        ] {
            let target = dir.0.join(name);
            let req = NativeBuildRequest {
                emit,
                lto,
                ..NativeBuildRequest::default()
            };
            let err = publish_bridge_artifact(
                "s",
                None,
                &bridges,
                &target,
                &req,
                "",
                &[],
                &mut warnings,
                &sources,
            )
            .expect_err("ForeignLlvmIr must be rejected");
            assert!(
                err.diagnostics
                    .iter()
                    .any(|d| d.code == "E-NATIVE-TOOLCHAIN-FAILED"),
                "expected E-NATIVE-TOOLCHAIN-FAILED for {name}, got: {:#?}",
                err.diagnostics
            );
            assert!(!target.exists(), "must not publish {name}");
        }
    }
}

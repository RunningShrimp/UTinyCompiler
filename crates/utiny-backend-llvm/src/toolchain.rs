//! Explicit `ToolchainPort` DI driver for `clang`/`cc` (direct spawn, zero host leaks).

use std::collections::BTreeMap;
use std::env;
use std::ffi::OsString;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use utiny_abi::TargetSpec;
use utiny_base::diagnostic::{DiagnosticLimits, DiagnosticResult};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::hash::blake3_hex;
use utiny_ir::ssa::module::{SsaModule, Verified};

use crate::archive::{ArchiveMemberInput, build_static_archive};
use crate::spi::{
    EmitKind, EmitOpts, EmittedUnit, NativeEmitter, backend_codegen_error, backend_config_error,
    validate_sanitizers,
};

const MAX_OPT_LEVEL: u8 = 3;
const STDERR_CLIP_CHARS: usize = 512;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Concrete subprocess command passed to a [`ToolchainPort`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolchainCmd {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub stdin: Option<Vec<u8>>,
    pub env: BTreeMap<String, String>,
}

/// Subprocess output returned by a [`ToolchainPort`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolchainOutput {
    pub exit_code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Dependency-injected execution port for host compiler/linker invocations.
pub trait ToolchainPort: Send + Sync {
    fn run(&self, cmd: &ToolchainCmd) -> DiagnosticResult<ToolchainOutput>;

    /// Returns `true` only when this port executes real host binaries whose
    /// `--version` and `-dumpmachine` outputs may be memoized by file identity.
    fn supports_probe_cache(&self) -> bool {
        false
    }
}

/// Real process-backed [`ToolchainPort`] executing `cmd.program` directly (no env wrapper).
#[derive(Debug, Clone, Copy, Default)]
pub struct ProcessToolchainPort;

impl ToolchainPort for ProcessToolchainPort {
    fn supports_probe_cache(&self) -> bool {
        true
    }

    fn run(&self, cmd: &ToolchainCmd) -> DiagnosticResult<ToolchainOutput> {
        ensure_executable(&cmd.program)?;
        let path_var = env::var_os("PATH")
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| OsString::from("/usr/local/bin:/usr/bin:/bin"));
        let mut command = Command::new(&cmd.program);
        command
            .args(&cmd.args)
            .env_clear()
            .env("PATH", path_var)
            .env("LC_ALL", "C")
            .env("TZ", "UTC")
            .env("SOURCE_DATE_EPOCH", "0")
            .stdin(if cmd.stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in &cmd.env {
            command.env(k, v);
        }
        let mut child = command.spawn().map_err(|e| {
            backend_config_error(
                "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                format!("failed to spawn `{}`: {e}", cmd.program.display()),
                "verify the compiler/linker path exists and is executable",
            )
        })?;
        let output_res = if let Some(input) = cmd.stdin.as_deref() {
            let stdin = child.stdin.take();
            std::thread::scope(|scope| {
                let writer = scope.spawn(move || {
                    if let Some(mut pipe) = stdin {
                        let _ = pipe.write_all(input);
                    }
                });
                let wait_res = child.wait_with_output();
                let _ = writer.join();
                wait_res
            })
        } else {
            child.wait_with_output()
        };
        let output = output_res.map_err(|e| {
            backend_codegen_error(
                "E-NATIVE-TOOLCHAIN-FAILED",
                format!("failed waiting for `{}`: {e}", cmd.program.display()),
                "check host process stability",
            )
        })?;
        Ok(ToolchainOutput {
            exit_code: output.status.code().unwrap_or(-1),
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }
}

/// Discovery options for [`HostToolchain::discover`].
#[derive(Debug, Clone, Default)]
pub struct ToolchainConfig {
    pub cc_override: Option<PathBuf>,
    pub linker_override: Option<PathBuf>,
    pub sysroot: Option<PathBuf>,
    pub target_triple: Option<String>,
    pub llvm_link_override: Option<PathBuf>,
    pub opt_override: Option<PathBuf>,
}

/// Relocatable object or static archive fed into the native linker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkInput {
    Object { name: String, bytes: Vec<u8> },
    Archive { name: String, bytes: Vec<u8> },
}

/// Options for compiling textual LLVM IR into a relocatable object.
#[derive(Debug, Clone, Default)]
pub struct CompileObjectOpts {
    pub opt_level: u8,
    pub debug: bool,
    pub pic: bool,
    pub sanitizers: Vec<String>,
    pub codegen_flags: Vec<String>,
}

/// Options for linking objects into a shared library or executable.
#[derive(Debug, Clone, Default)]
pub struct LinkOpts {
    pub debug: bool,
    pub nostdlib: bool,
    pub link_dirs: Vec<PathBuf>,
    pub link_libs: Vec<String>,
    pub sanitizers: Vec<String>,
    pub extra_args: Vec<String>,
}

/// Configured native compiler/linker driver driven strictly by `TargetSpec`.
pub struct HostToolchain {
    cc_path: PathBuf,
    linker_path: PathBuf,
    llvm_link_override: Option<PathBuf>,
    opt_override: Option<PathBuf>,
    cc_is_clang: bool,
    linker_is_clang: bool,
    cc_version: String,
    target: TargetSpec,
    sysroot: Option<PathBuf>,
    fingerprint: String,
    port: Arc<dyn ToolchainPort>,
}

impl HostToolchain {
    /// Constructs a toolchain explicitly (supports mock [`ToolchainPort`] injection).
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cc_path: PathBuf,
        linker_path: PathBuf,
        cc_is_clang: bool,
        linker_is_clang: bool,
        cc_version: String,
        target: TargetSpec,
        sysroot: Option<PathBuf>,
        port: Arc<dyn ToolchainPort>,
    ) -> Self {
        let mut fp_input = Vec::new();
        fp_input.extend_from_slice(cc_path.to_string_lossy().as_bytes());
        fp_input.push(0);
        fp_input.extend_from_slice(linker_path.to_string_lossy().as_bytes());
        fp_input.push(0);
        fp_input.push(u8::from(cc_is_clang));
        fp_input.push(u8::from(linker_is_clang));
        fp_input.push(0);
        fp_input.extend_from_slice(cc_version.as_bytes());
        fp_input.push(0);
        fp_input.extend_from_slice(target.triple.as_bytes());
        fp_input.push(0);
        if let Some(sr) = &sysroot {
            fp_input.extend_from_slice(sr.to_string_lossy().as_bytes());
        }
        let fingerprint = blake3_hex(&fp_input);
        Self {
            cc_path,
            linker_path,
            llvm_link_override: None,
            opt_override: None,
            cc_is_clang,
            linker_is_clang,
            cc_version,
            target,
            sysroot,
            fingerprint,
            port,
        }
    }

    /// Configures optional explicit `llvm-link` and `opt` paths for cross-language LTO.
    pub fn with_lto_tools(
        mut self,
        llvm_link_override: Option<PathBuf>,
        opt_override: Option<PathBuf>,
    ) -> Self {
        self.llvm_link_override = llvm_link_override;
        self.opt_override = opt_override;
        self
    }

    /// Discovers host `clang`/`cc` (or overrides) and probes version & target triple.
    pub fn discover(
        config: ToolchainConfig,
        port: Arc<dyn ToolchainPort>,
    ) -> DiagnosticResult<Self> {
        let cc_path = resolve_cc(&config)?;
        let linker_path = match &config.linker_override {
            Some(explicit) => resolve_explicit(explicit, "linker")?,
            None => cc_path.clone(),
        };
        let cache_enabled = port.supports_probe_cache()
            && env::var("UTINY_NO_TOOLCHAIN_CACHE").as_deref() != Ok("1");
        let (cc_version, cached_triple) = probe_toolchain_cached(
            port.as_ref(),
            &cc_path,
            config.target_triple.is_none(),
            cache_enabled,
        )?;
        let cc_is_clang = cc_version.to_ascii_lowercase().contains("clang");
        let linker_is_clang = if linker_path == cc_path {
            cc_is_clang
        } else {
            probe_toolchain_cached(port.as_ref(), &linker_path, false, cache_enabled)
                .map(|(v, _)| v.to_ascii_lowercase().contains("clang"))
                .unwrap_or(false)
        };
        let triple = match config.target_triple {
            Some(t) => t,
            None => cached_triple.expect("triple probed when target_triple is None"),
        };
        let normalized = normalize_triple(&triple);
        let target = TargetSpec::from_triple(normalized).ok_or_else(|| {
            backend_config_error(
                "E-ABI-TARGET-UNSUPPORTED",
                format!("unsupported target triple `{triple}`"),
                "use one of: x86_64-unknown-linux-gnu, aarch64-unknown-linux-gnu, aarch64-apple-darwin, wasm32-unknown-unknown",
            )
        })?;
        Ok(Self::new(
            cc_path,
            linker_path,
            cc_is_clang,
            linker_is_clang,
            cc_version,
            target,
            config.sysroot,
            port,
        )
        .with_lto_tools(config.llvm_link_override, config.opt_override))
    }

    pub fn target(&self) -> TargetSpec {
        self.target
    }

    pub fn cc_version(&self) -> &str {
        &self.cc_version
    }

    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// Compiles textual LLVM IR into a native relocatable object file (`.o`).
    pub fn compile_ir_to_object(
        &self,
        ll_text: &str,
        opts: &CompileObjectOpts,
    ) -> DiagnosticResult<Vec<u8>> {
        let sanitizers = validate_sanitizers(&opts.sanitizers)?;
        let codegen_flags =
            utiny_base::workspace_model::validate_codegen_flags(&opts.codegen_flags)?;
        let no_pic = utiny_base::workspace_model::codegen_flags_disable_pic(&codegen_flags);
        let eff_opt = if self.target.is_wasm() {
            opts.opt_level.max(1)
        } else {
            opts.opt_level
        };
        let mut args = Vec::new();
        self.push_target_and_sysroot(&mut args, self.cc_is_clang);
        args.push(OsString::from("-x"));
        args.push(OsString::from("ir"));
        args.push(OsString::from("-c"));
        args.push(OsString::from(format!("-O{}", eff_opt.min(MAX_OPT_LEVEL))));
        if opts.pic && !self.target.is_wasm() && !no_pic {
            args.push(OsString::from("-fPIC"));
        }
        if opts.debug {
            args.push(OsString::from("-g"));
        }
        if !sanitizers.is_empty() {
            args.push(OsString::from(format!(
                "-fsanitize={}",
                sanitizers.join(",")
            )));
            args.push(OsString::from("-fno-omit-frame-pointer"));
        }
        for flag in &codegen_flags {
            args.push(OsString::from(flag));
        }
        args.push(OsString::from("-o"));
        args.push(OsString::from("-"));
        args.push(OsString::from("-"));

        let cmd = ToolchainCmd {
            program: self.cc_path.clone(),
            args,
            stdin: Some(ll_text.as_bytes().to_vec()),
            env: BTreeMap::new(),
        };
        let out = self.port.run(&cmd)?;
        if out.exit_code != 0 {
            return Err(backend_codegen_error(
                "E-NATIVE-TOOLCHAIN-FAILED",
                format!(
                    "native compiler `{}` exited with {}: {}",
                    self.cc_path.display(),
                    out.exit_code,
                    clip_stderr(&out.stderr)
                ),
                "inspect the emitted LLVM IR or compiler diagnostics",
            ));
        }
        if out.stdout.is_empty() {
            return Err(backend_codegen_error(
                "E-NATIVE-TOOLCHAIN-FAILED",
                format!(
                    "native compiler `{}` exited 0 with empty object output",
                    self.cc_path.display()
                ),
                "verify the compiler supports `-o -` output for LLVM IR inputs",
            ));
        }
        Ok(out.stdout)
    }

    /// Writes a deterministic static archive (`.a`) with a symbol table atomically.
    pub fn build_staticlib(
        &self,
        members: &[ArchiveMemberInput<'_>],
        out_path: &Path,
    ) -> DiagnosticResult<()> {
        let bytes = build_static_archive(members, Some(self.target))?;
        atomic_write_file(out_path, &bytes, false)
    }

    /// Links textual LLVM 18 IR modules via `llvm-link` and optionally optimizes with `opt`.
    pub fn link_and_optimize_llvm_ir(
        &self,
        ir_modules: &[&str],
        opt_level: u8,
    ) -> DiagnosticResult<String> {
        if ir_modules.is_empty() {
            return Err(backend_config_error(
                "E-NATIVE-TOOLCHAIN-FAILED",
                "no LLVM IR modules supplied for cross-language LTO",
                "emit at least one LLVM IR module before invoking LTO",
            ));
        }
        if ir_modules.len() == 1 && opt_level == 0 {
            return Ok(ir_modules[0].to_owned());
        }
        let linked_ir = if ir_modules.len() == 1 {
            ir_modules[0].to_owned()
        } else {
            let llvm_link = resolve_lto_tool(
                &self.llvm_link_override,
                &self.cc_path,
                &self.cc_version,
                "llvm-link",
            )?;
            let files: Vec<(String, &[u8])> = ir_modules
                .iter()
                .enumerate()
                .map(|(i, text)| (format!("mod_{i}.ll"), text.as_bytes()))
                .collect();
            let staged = StageDir::stage_named_files(&files)?;
            let mut args = Vec::with_capacity(staged.paths.len() + 3);
            args.push(OsString::from("-S"));
            for path in &staged.paths {
                args.push(path.as_os_str().to_os_string());
            }
            args.push(OsString::from("-o"));
            args.push(OsString::from("-"));
            let out = self.port.run(&ToolchainCmd {
                program: llvm_link.clone(),
                args,
                stdin: None,
                env: BTreeMap::new(),
            })?;
            if out.exit_code != 0 {
                return Err(backend_codegen_error(
                    "E-NATIVE-TOOLCHAIN-FAILED",
                    format!(
                        "native LTO linker `{}` exited with {}: {}",
                        llvm_link.display(),
                        out.exit_code,
                        clip_stderr(&out.stderr)
                    ),
                    "inspect cross-language LLVM IR declarations and target triples",
                ));
            }
            if out.stdout.is_empty() {
                return Err(backend_codegen_error(
                    "E-NATIVE-TOOLCHAIN-FAILED",
                    format!(
                        "native LTO linker `{}` exited 0 with empty stdout",
                        llvm_link.display()
                    ),
                    "verify llvm-link supports `-S ... -o -`",
                ));
            }
            String::from_utf8(out.stdout).map_err(|e| {
                backend_codegen_error(
                    "E-NATIVE-TOOLCHAIN-FAILED",
                    format!(
                        "native LTO linker `{}` produced non-UTF-8 IR: {e}",
                        llvm_link.display()
                    ),
                    "ensure all LLVM IR inputs are valid UTF-8 text",
                )
            })?
        };
        if opt_level == 0 {
            return Ok(linked_ir);
        }
        let opt = resolve_lto_tool(&self.opt_override, &self.cc_path, &self.cc_version, "opt")?;
        let opt_flag = format!("-O{}", opt_level.min(MAX_OPT_LEVEL));
        let out = self.port.run(&ToolchainCmd {
            program: opt.clone(),
            args: vec![
                OsString::from("-S"),
                OsString::from(opt_flag),
                OsString::from("-"),
                OsString::from("-o"),
                OsString::from("-"),
            ],
            stdin: Some(linked_ir.into_bytes()),
            env: BTreeMap::new(),
        })?;
        if out.exit_code != 0 {
            return Err(backend_codegen_error(
                "E-NATIVE-TOOLCHAIN-FAILED",
                format!(
                    "native LTO optimizer `{}` exited with {}: {}",
                    opt.display(),
                    out.exit_code,
                    clip_stderr(&out.stderr)
                ),
                "inspect the linked LLVM IR passed to opt",
            ));
        }
        if out.stdout.is_empty() {
            return Err(backend_codegen_error(
                "E-NATIVE-TOOLCHAIN-FAILED",
                format!(
                    "native LTO optimizer `{}` exited 0 with empty stdout",
                    opt.display()
                ),
                "verify opt supports `-S -O<N> - -o -`",
            ));
        }
        String::from_utf8(out.stdout).map_err(|e| {
            backend_codegen_error(
                "E-NATIVE-TOOLCHAIN-FAILED",
                format!(
                    "native LTO optimizer `{}` produced non-UTF-8 IR: {e}",
                    opt.display()
                ),
                "inspect opt output encoding",
            )
        })
    }

    /// Links object files into a shared library (`.so` / `.dylib`).
    pub fn link_shared(
        &self,
        objects: &[Vec<u8>],
        out_path: &Path,
        opts: &LinkOpts,
    ) -> DiagnosticResult<()> {
        let inputs: Vec<LinkInput> = objects
            .iter()
            .enumerate()
            .map(|(idx, bytes)| LinkInput::Object {
                name: format!("obj_{idx}.o"),
                bytes: bytes.clone(),
            })
            .collect();
        self.link_shared_inputs(&inputs, out_path, opts)
    }

    /// Links mixed object files and static archives into a shared library (`.so` / `.dylib`).
    pub fn link_shared_inputs(
        &self,
        inputs: &[LinkInput],
        out_path: &Path,
        opts: &LinkOpts,
    ) -> DiagnosticResult<()> {
        if self.target.is_wasm() {
            return Err(backend_config_error(
                "E-NATIVE-EMIT-UNSUPPORTED",
                "shared library emission is not supported for wasm32 targets",
                "use EmitKind::Executable or EmitKind::Object for wasm32",
            ));
        }
        let sanitizers = validate_sanitizers(&opts.sanitizers)?;
        ensure_parent_dir(out_path)?;
        let (_staged, obj_paths, arch_paths) = StageDir::stage_inputs(inputs)?;
        let tmp_guard = TempFileGuard::new(temp_sibling_path(out_path));
        let mut args = Vec::new();
        self.push_target_and_sysroot(&mut args, self.linker_is_clang);
        args.push(OsString::from("-shared"));
        let file_name = out_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| {
                if self.target.is_apple() {
                    "libutiny.dylib".to_owned()
                } else {
                    "libutiny.so".to_owned()
                }
            });
        if self.target.is_apple() {
            args.push(OsString::from("-Wl,-no_uuid"));
            args.push(OsString::from(format!(
                "-Wl,-install_name,@rpath/{file_name}"
            )));
        } else if self.target.is_linux() {
            args.push(OsString::from("-Wl,--build-id=none"));
            args.push(OsString::from(format!("-Wl,-soname,{file_name}")));
        }
        let ordered = self.order_link_inputs(&obj_paths, &arch_paths);
        self.push_link_tail(&mut args, &ordered, opts, &sanitizers, &tmp_guard.path);
        let cmd = ToolchainCmd {
            program: self.linker_path.clone(),
            args,
            stdin: None,
            env: BTreeMap::new(),
        };
        let out = self.port.run(&cmd)?;
        if out.exit_code != 0 {
            return Err(backend_codegen_error(
                "E-NATIVE-LINKER-FAILED",
                format!(
                    "native shared link failed with {}: {}",
                    out.exit_code,
                    clip_stderr(&out.stderr)
                ),
                "inspect missing symbols or library search paths",
            ));
        }
        if !tmp_guard.path.is_file() {
            return Err(backend_codegen_error(
                "E-NATIVE-LINKER-FAILED",
                format!(
                    "native shared linker exited 0 without writing `{}`",
                    tmp_guard.path.display()
                ),
                "verify the linker wrote its requested `-o` output file",
            ));
        }
        std::fs::rename(&tmp_guard.path, out_path).map_err(|e| {
            backend_codegen_error(
                "E-NATIVE-LINKER-FAILED",
                format!(
                    "failed to publish shared library `{}`: {e}",
                    out_path.display()
                ),
                "check output directory permissions",
            )
        })?;
        tmp_guard.disarm();
        Ok(())
    }

    /// Links object files into an executable (or freestanding wasm module).
    pub fn link_executable(
        &self,
        objects: &[Vec<u8>],
        out_path: &Path,
        opts: &LinkOpts,
    ) -> DiagnosticResult<()> {
        let inputs: Vec<LinkInput> = objects
            .iter()
            .enumerate()
            .map(|(idx, bytes)| LinkInput::Object {
                name: format!("obj_{idx}.o"),
                bytes: bytes.clone(),
            })
            .collect();
        self.link_executable_inputs(&inputs, out_path, opts)
    }

    /// Links mixed object files and static archives into an executable (or freestanding wasm module).
    pub fn link_executable_inputs(
        &self,
        inputs: &[LinkInput],
        out_path: &Path,
        opts: &LinkOpts,
    ) -> DiagnosticResult<()> {
        let sanitizers = validate_sanitizers(&opts.sanitizers)?;
        ensure_parent_dir(out_path)?;
        let (_staged, obj_paths, arch_paths) = StageDir::stage_inputs(inputs)?;
        let tmp_guard = TempFileGuard::new(temp_sibling_path(out_path));
        let mut args = Vec::new();
        self.push_target_and_sysroot(&mut args, self.linker_is_clang);
        if self.target.is_wasm() {
            args.push(OsString::from("-nostdlib"));
            args.push(OsString::from("-Wl,--no-entry"));
            args.push(OsString::from("-Wl,--export-all"));
            args.push(OsString::from("-Wl,--allow-undefined"));
            args.push(OsString::from("-Wl,--soname,utiny"));
        } else if opts.nostdlib {
            args.push(OsString::from("-nostdlib"));
        }
        let ordered = self.order_link_inputs(&obj_paths, &arch_paths);
        self.push_link_tail(&mut args, &ordered, opts, &sanitizers, &tmp_guard.path);
        let cmd = ToolchainCmd {
            program: self.linker_path.clone(),
            args,
            stdin: None,
            env: BTreeMap::new(),
        };
        let out = self.port.run(&cmd)?;
        if out.exit_code != 0 {
            return Err(backend_codegen_error(
                "E-NATIVE-LINKER-FAILED",
                format!(
                    "native link failed with {}: {}",
                    out.exit_code,
                    clip_stderr(&out.stderr)
                ),
                "inspect missing symbols or library search paths",
            ));
        }
        if !tmp_guard.path.is_file() {
            return Err(backend_codegen_error(
                "E-NATIVE-LINKER-FAILED",
                format!(
                    "native linker exited 0 without writing `{}`",
                    tmp_guard.path.display()
                ),
                "verify the linker wrote its requested `-o` output file",
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(meta) = std::fs::metadata(&tmp_guard.path) {
                let mut perms = meta.permissions();
                perms.set_mode(0o755);
                let _ = std::fs::set_permissions(&tmp_guard.path, perms);
            }
        }
        std::fs::rename(&tmp_guard.path, out_path).map_err(|e| {
            backend_codegen_error(
                "E-NATIVE-LINKER-FAILED",
                format!("failed to publish executable `{}`: {e}", out_path.display()),
                "check output directory permissions",
            )
        })?;
        tmp_guard.disarm();
        Ok(())
    }

    /// Emits and builds a verified SSA module into the requested [`EmitKind`].
    pub fn build_module(
        &self,
        emitter: &dyn NativeEmitter,
        module: &SsaModule<Verified>,
        emit: EmitKind,
        out_path: &Path,
        emit_opts: &EmitOpts,
        link_opts: &LinkOpts,
    ) -> Result<EmittedUnit, DiagnosticBag> {
        if let Some(req_triple) = emit_opts.target_triple.as_deref() {
            if req_triple != self.target.triple {
                return Err(single_bag(backend_config_error(
                    "E-ABI-TARGET-UNSUPPORTED",
                    format!(
                        "emit target triple `{req_triple}` does not match toolchain target `{}`",
                        self.target.triple
                    ),
                    "configure HostToolchain and EmitOpts with the same target triple",
                )));
            }
        }
        if emit != EmitKind::LlvmIr && module.target_triple() != self.target.triple {
            return Err(single_bag(backend_config_error(
                "E-ABI-TARGET-UNSUPPORTED",
                format!(
                    "module target triple `{}` does not match toolchain target `{}`",
                    module.target_triple(),
                    self.target.triple
                ),
                "re-verify the module for the toolchain target triple before compiling/linking",
            )));
        }

        let mut eff_emit = emit_opts.clone();
        if emit == EmitKind::SharedLib {
            if self.target.is_wasm() {
                return Err(single_bag(backend_config_error(
                    "E-NATIVE-EMIT-UNSUPPORTED",
                    format!(
                        "shared library emission is not supported for target `{}`",
                        self.target.triple
                    ),
                    "emit an object file, executable, or LLVM IR for wasm32 targets",
                )));
            }
            eff_emit.pic = true;
        }
        if eff_emit.target_triple.is_none() {
            eff_emit.target_triple = Some(self.target.triple.to_owned());
        }
        let unit = emitter.emit(module, &eff_emit)?;
        if emit == EmitKind::LlvmIr {
            atomic_write_file(out_path, unit.llvm_ir.as_bytes(), false).map_err(single_bag)?;
            return Ok(unit);
        }
        let obj_bytes = self
            .compile_ir_to_object(
                &unit.llvm_ir,
                &CompileObjectOpts {
                    opt_level: eff_emit.opt_level,
                    debug: eff_emit.debug,
                    pic: eff_emit.pic,
                    sanitizers: eff_emit.sanitizers.clone(),
                    codegen_flags: eff_emit.codegen_flags.clone(),
                },
            )
            .map_err(single_bag)?;

        let mut eff_link = link_opts.clone();
        eff_link.debug |= eff_emit.debug;
        let mut combined_san = eff_link.sanitizers;
        combined_san.extend(eff_emit.sanitizers);
        eff_link.sanitizers = validate_sanitizers(&combined_san).map_err(single_bag)?;

        match emit {
            EmitKind::LlvmIr => unreachable!("handled above"),
            EmitKind::Object => {
                atomic_write_file(out_path, &obj_bytes, false).map_err(single_bag)?
            }
            EmitKind::StaticLib => self
                .build_staticlib(
                    &[ArchiveMemberInput {
                        name: "utiny0.o",
                        bytes: &obj_bytes,
                    }],
                    out_path,
                )
                .map_err(single_bag)?,
            EmitKind::SharedLib => self
                .link_shared(&[obj_bytes], out_path, &eff_link)
                .map_err(single_bag)?,
            EmitKind::Executable => self
                .link_executable(&[obj_bytes], out_path, &eff_link)
                .map_err(single_bag)?,
        }
        Ok(unit)
    }

    fn push_target_and_sysroot(&self, args: &mut Vec<OsString>, is_clang: bool) {
        if is_clang {
            args.push(OsString::from("-target"));
            args.push(OsString::from(self.target.triple));
        }
        if let Some(sysroot) = &self.sysroot {
            args.push(OsString::from(format!("--sysroot={}", sysroot.display())));
        }
    }

    fn order_link_inputs(&self, obj_paths: &[PathBuf], arch_paths: &[PathBuf]) -> Vec<OsString> {
        let mut out = Vec::with_capacity(obj_paths.len() + arch_paths.len() + 2);
        for path in obj_paths {
            out.push(path.as_os_str().to_os_string());
        }
        if !arch_paths.is_empty() {
            let wrap_group = self.target.is_linux() && arch_paths.len() > 1;
            if wrap_group {
                out.push(OsString::from("-Wl,--start-group"));
            }
            for path in arch_paths {
                out.push(path.as_os_str().to_os_string());
            }
            if wrap_group {
                out.push(OsString::from("-Wl,--end-group"));
            }
        }
        out
    }

    fn push_link_tail(
        &self,
        args: &mut Vec<OsString>,
        input_args: &[OsString],
        opts: &LinkOpts,
        sanitizers: &[String],
        tmp_out: &Path,
    ) {
        args.extend(input_args.iter().cloned());
        for dir in &opts.link_dirs {
            args.push(OsString::from("-L"));
            args.push(dir.as_os_str().to_os_string());
        }
        for lib in &opts.link_libs {
            args.push(OsString::from(format!("-l{lib}")));
        }
        if !self.target.is_wasm() && !opts.nostdlib {
            args.push(OsString::from("-lm"));
        }
        if opts.debug {
            args.push(OsString::from("-g"));
        }
        if !sanitizers.is_empty() {
            args.push(OsString::from(format!(
                "-fsanitize={}",
                sanitizers.join(",")
            )));
            args.push(OsString::from("-fno-omit-frame-pointer"));
        }
        for extra in &opts.extra_args {
            args.push(OsString::from(extra));
        }
        args.push(OsString::from("-o"));
        args.push(tmp_out.as_os_str().to_os_string());
    }
}

struct TempFileGuard {
    path: PathBuf,
    armed: bool,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

struct StageDir {
    dir: Option<PathBuf>,
    paths: Vec<PathBuf>,
}

impl StageDir {
    fn stage_named_files(files: &[(String, &[u8])]) -> DiagnosticResult<Self> {
        if files.is_empty() {
            return Ok(Self {
                dir: None,
                paths: Vec::new(),
            });
        }
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("utiny-link-{}-{seq}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|e| {
            backend_codegen_error(
                "E-NATIVE-LINKER-FAILED",
                format!("failed to create link staging dir `{}`: {e}", dir.display()),
                "check temporary directory permissions",
            )
        })?;
        // Arm Drop cleanup immediately so any partial write error deletes `dir`.
        let mut staged = Self {
            dir: Some(dir.clone()),
            paths: Vec::with_capacity(files.len()),
        };
        for (name, bytes) in files {
            let p = dir.join(name);
            std::fs::write(&p, bytes).map_err(|e| {
                backend_codegen_error(
                    "E-NATIVE-LINKER-FAILED",
                    format!("failed to stage file `{}`: {e}", p.display()),
                    "check temporary directory permissions",
                )
            })?;
            staged.paths.push(p);
        }
        Ok(staged)
    }

    fn stage_inputs(inputs: &[LinkInput]) -> DiagnosticResult<(Self, Vec<PathBuf>, Vec<PathBuf>)> {
        let mut named: Vec<(String, &[u8])> = Vec::with_capacity(inputs.len());
        let mut is_archive = Vec::with_capacity(inputs.len());
        for (idx, input) in inputs.iter().enumerate() {
            match input {
                LinkInput::Object { name, bytes } => {
                    named.push((sanitize_staged_name(idx, name, ".o"), bytes.as_slice()));
                    is_archive.push(false);
                }
                LinkInput::Archive { name, bytes } => {
                    named.push((sanitize_staged_name(idx, name, ".a"), bytes.as_slice()));
                    is_archive.push(true);
                }
            }
        }
        let staged = Self::stage_named_files(&named)?;
        let mut obj_paths = Vec::new();
        let mut arch_paths = Vec::new();
        for (path, arch) in staged.paths.iter().zip(is_archive) {
            if arch {
                arch_paths.push(path.clone());
            } else {
                obj_paths.push(path.clone());
            }
        }
        Ok((staged, obj_paths, arch_paths))
    }
}

fn sanitize_staged_name(idx: usize, raw: &str, ext: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let mut cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    while cleaned.contains("..") {
        cleaned = cleaned.replace("..", "_");
    }
    let cleaned = cleaned.trim_matches('.').to_owned();
    let stem = if cleaned.is_empty() {
        "input".to_owned()
    } else {
        cleaned
    };
    let final_name = if stem.ends_with(ext) {
        stem
    } else {
        format!("{stem}{ext}")
    };
    format!("{idx}_{final_name}")
}

fn parse_major_version(cc_version: &str) -> Option<String> {
    let lower = cc_version.to_ascii_lowercase();
    let pos = lower.find("version ")?;
    let rest = lower[pos + "version ".len()..].trim_start();
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    (!digits.is_empty()).then_some(digits)
}

fn resolve_lto_tool(
    override_path: &Option<PathBuf>,
    cc_path: &Path,
    cc_version: &str,
    tool: &str,
) -> DiagnosticResult<PathBuf> {
    resolve_lto_tool_with_path(
        override_path,
        cc_path,
        cc_version,
        tool,
        env::var_os("PATH").as_deref(),
    )
}

fn resolve_lto_tool_with_path(
    override_path: &Option<PathBuf>,
    cc_path: &Path,
    cc_version: &str,
    tool: &str,
    path_var: Option<&std::ffi::OsStr>,
) -> DiagnosticResult<PathBuf> {
    if let Some(explicit) = override_path {
        return Ok(explicit.clone());
    }
    let cc_name = cc_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let ver_suffix = cc_name
        .rsplit_once('-')
        .map(|(_, sfx)| sfx)
        .filter(|sfx| !sfx.is_empty() && sfx.chars().all(|c| c.is_ascii_digit() || c == '.'))
        .map(str::to_owned)
        .or_else(|| parse_major_version(cc_version));
    let mut candidate_names = Vec::with_capacity(2);
    if let Some(ver) = ver_suffix {
        candidate_names.push(format!("{tool}-{ver}"));
    }
    candidate_names.push(tool.to_owned());
    let parent = cc_path.parent().filter(|p| !p.as_os_str().is_empty());
    for name in &candidate_names {
        if let Some(dir) = parent {
            let cand = dir.join(name);
            if is_executable_file(&cand) {
                return Ok(cand);
            }
        }
        if let Some(pv) = path_var {
            for dir in env::split_paths(pv) {
                let cand = dir.join(name);
                if is_executable_file(&cand) {
                    return Ok(cand);
                }
            }
        }
    }
    Err(backend_config_error(
        "E-NATIVE-TOOLCHAIN-FAILED",
        format!(
            "required LTO tool `{tool}` not found near `{}` or on PATH",
            cc_path.display()
        ),
        "install LLVM tools (`llvm-link` and `opt`) matching the host clang version",
    ))
}

impl Drop for StageDir {
    fn drop(&mut self) {
        if let Some(dir) = &self.dir {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

fn single_bag(diag: Box<utiny_base::diagnostic::Diagnostic>) -> DiagnosticBag {
    let mut bag = DiagnosticBag::new(DiagnosticLimits::default());
    bag.push(*diag);
    bag
}

fn ensure_parent_dir(out_path: &Path) -> DiagnosticResult<()> {
    if let Some(parent) = out_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| {
            backend_codegen_error(
                "E-NATIVE-TOOLCHAIN-FAILED",
                format!("failed to create output dir `{}`: {e}", parent.display()),
                "check output directory permissions",
            )
        })?;
    }
    Ok(())
}

fn temp_sibling_path(out_path: &Path) -> PathBuf {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = out_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "artifact".to_owned());
    let parent = out_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    parent.join(format!(".{file_name}.{}-{seq}.tmp", std::process::id()))
}

fn atomic_write_file(out_path: &Path, bytes: &[u8], executable: bool) -> DiagnosticResult<()> {
    ensure_parent_dir(out_path)?;
    let guard = TempFileGuard::new(temp_sibling_path(out_path));
    std::fs::write(&guard.path, bytes).map_err(|e| {
        backend_codegen_error(
            "E-NATIVE-TOOLCHAIN-FAILED",
            format!("failed to write `{}`: {e}", guard.path.display()),
            "check output directory permissions",
        )
    })?;
    #[cfg(unix)]
    if executable {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(&guard.path) {
            let mut perms = meta.permissions();
            perms.set_mode(0o755);
            let _ = std::fs::set_permissions(&guard.path, perms);
        }
    }
    #[cfg(not(unix))]
    let _ = executable;
    std::fs::rename(&guard.path, out_path).map_err(|e| {
        backend_codegen_error(
            "E-NATIVE-TOOLCHAIN-FAILED",
            format!("failed to publish `{}`: {e}", out_path.display()),
            "check output directory permissions",
        )
    })?;
    guard.disarm();
    Ok(())
}

fn is_bare_program_name(path: &Path) -> bool {
    !path.is_absolute() && path.components().count() == 1
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn resolve_cc(config: &ToolchainConfig) -> DiagnosticResult<PathBuf> {
    if let Some(explicit) = &config.cc_override {
        return resolve_explicit(explicit, "compiler");
    }
    let mut candidates = Vec::new();
    if let Ok(v) = env::var("UTINY_CC") {
        candidates.push(PathBuf::from(v));
    }
    if let Ok(v) = env::var("CC") {
        candidates.push(PathBuf::from(v));
    }
    candidates.push(PathBuf::from("clang"));
    candidates.push(PathBuf::from("cc"));
    for cand in candidates {
        let resolved = if is_bare_program_name(&cand) {
            which_in_path(&cand)
        } else {
            Some(cand)
        };
        if let Some(path) = resolved {
            if is_executable_file(&path) {
                return Ok(path);
            }
        }
    }
    Err(backend_config_error(
        "E-NATIVE-TOOLCHAIN-NOT-FOUND",
        "no usable native clang or cc found on PATH",
        "install clang/LLVM or pass --cc /path/to/clang",
    ))
}

fn resolve_explicit(explicit: &Path, role: &str) -> DiagnosticResult<PathBuf> {
    let resolved = if is_bare_program_name(explicit) {
        which_in_path(explicit)
    } else {
        Some(explicit.to_path_buf())
    };
    if let Some(path) = resolved {
        if is_executable_file(&path) {
            return Ok(path);
        }
    }
    Err(backend_config_error(
        "E-NATIVE-TOOLCHAIN-NOT-FOUND",
        format!("explicit native {role} not found: {}", explicit.display()),
        "verify the override path points to an executable file",
    ))
}

fn which_in_path(program: &Path) -> Option<PathBuf> {
    let name = program.to_str()?;
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let cand = dir.join(name);
        if is_executable_file(&cand) {
            return Some(cand);
        }
    }
    None
}

fn ensure_executable(path: &Path) -> DiagnosticResult<()> {
    let meta = std::fs::metadata(path).map_err(|e| {
        backend_config_error(
            "E-NATIVE-TOOLCHAIN-NOT-FOUND",
            format!("cannot access toolchain `{}`: {e}", path.display()),
            "ensure the compiler/linker exists and is executable",
        )
    })?;
    if !meta.is_file() {
        return Err(backend_config_error(
            "E-NATIVE-TOOLCHAIN-NOT-FOUND",
            format!("toolchain `{}` is not a regular file", path.display()),
            "point --cc / --linker to an executable binary",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return Err(backend_config_error(
                "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                format!("toolchain `{}` is not executable", path.display()),
                "chmod +x the compiler/linker binary",
            ));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ProbeFileKey {
    canonical_path: String,
    file_size: u64,
    mtime_secs: i64,
    mtime_nanos: u32,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CachedProbeEntry {
    cc_version: String,
    default_triple: Option<String>,
}

static PROBE_CACHE_L1: OnceLock<Mutex<BTreeMap<ProbeFileKey, CachedProbeEntry>>> = OnceLock::new();

fn probe_cache_l1() -> &'static Mutex<BTreeMap<ProbeFileKey, CachedProbeEntry>> {
    PROBE_CACHE_L1.get_or_init(|| Mutex::new(BTreeMap::new()))
}

#[cfg(test)]
fn clear_probe_cache_l1() {
    if let Ok(mut guard) = probe_cache_l1().lock() {
        guard.clear();
    }
}

fn probe_file_key(path: &Path) -> Option<ProbeFileKey> {
    let canonical = std::fs::canonicalize(path).ok()?;
    let meta = std::fs::metadata(&canonical).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(ProbeFileKey {
            canonical_path: canonical.to_string_lossy().into_owned(),
            file_size: meta.size(),
            mtime_secs: meta.mtime(),
            mtime_nanos: meta.mtime_nsec() as u32,
            dev: meta.dev(),
            ino: meta.ino(),
        })
    }
    #[cfg(not(unix))]
    {
        let (mtime_secs, mtime_nanos) =
            match meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH) {
                Ok(d) => (d.as_secs() as i64, d.subsec_nanos()),
                Err(e) => {
                    let d = e.duration();
                    (-(d.as_secs() as i64), d.subsec_nanos())
                }
            };
        Some(ProbeFileKey {
            canonical_path: canonical.to_string_lossy().into_owned(),
            file_size: meta.len(),
            mtime_secs,
            mtime_nanos,
        })
    }
}

fn probe_cache_dir() -> PathBuf {
    if let Some(dir) = env::var_os("UTINY_TOOLCHAIN_CACHE_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    if let Some(xdg) = env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(xdg).join("utiny");
    }
    env::temp_dir().join("utiny-toolchain-probe-v1")
}

fn load_probe_cache_l2(cache_file: &Path) -> BTreeMap<ProbeFileKey, CachedProbeEntry> {
    let Ok(text) = std::fs::read_to_string(cache_file) else {
        return BTreeMap::new();
    };
    parse_probe_cache_json(&text).unwrap_or_default()
}

fn save_probe_cache_l2(
    cache_dir: &Path,
    cache_file: &Path,
    entries: &BTreeMap<ProbeFileKey, CachedProbeEntry>,
) {
    let created = if cache_dir.is_dir() {
        true
    } else {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(cache_dir)
                .is_ok()
        }
        #[cfg(not(unix))]
        {
            std::fs::create_dir_all(cache_dir).is_ok()
        }
    };
    if !created {
        return;
    }
    let payload = encode_probe_cache_json(entries);
    let tmp_guard = TempFileGuard::new(temp_sibling_path(cache_file));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let Ok(mut f) = opts.open(&tmp_guard.path) else {
        return;
    };
    if f.write_all(payload.as_bytes()).is_err() {
        return;
    }
    drop(f);
    if std::fs::rename(&tmp_guard.path, cache_file).is_ok() {
        tmp_guard.disarm();
    }
}

fn probe_toolchain_cached(
    port: &dyn ToolchainPort,
    cc: &Path,
    need_triple: bool,
    cache_enabled: bool,
) -> DiagnosticResult<(String, Option<String>)> {
    if !cache_enabled {
        let ver = probe_version(port, cc)?;
        let triple = if need_triple {
            Some(probe_machine(port, cc)?)
        } else {
            None
        };
        return Ok((ver, triple));
    }
    let Some(key) = probe_file_key(cc) else {
        let ver = probe_version(port, cc)?;
        let triple = if need_triple {
            Some(probe_machine(port, cc)?)
        } else {
            None
        };
        return Ok((ver, triple));
    };

    if let Ok(guard) = probe_cache_l1().lock() {
        if let Some(entry) = guard.get(&key) {
            if !need_triple || entry.default_triple.is_some() {
                return Ok((entry.cc_version.clone(), entry.default_triple.clone()));
            }
        }
    }

    let cache_dir = probe_cache_dir();
    let cache_file = cache_dir.join("probes.json");
    let mut disk = load_probe_cache_l2(&cache_file);
    let mut dirty = false;
    let mut entry = if let Some(hit) = disk.get(&key).cloned() {
        hit
    } else {
        dirty = true;
        CachedProbeEntry {
            cc_version: probe_version(port, cc)?,
            default_triple: None,
        }
    };
    if need_triple && entry.default_triple.is_none() {
        entry.default_triple = Some(probe_machine(port, cc)?);
        dirty = true;
    }
    if let Ok(mut guard) = probe_cache_l1().lock() {
        guard.insert(key.clone(), entry.clone());
    }
    if dirty {
        disk.insert(key, entry.clone());
        save_probe_cache_l2(&cache_dir, &cache_file, &disk);
    }
    Ok((entry.cc_version, entry.default_triple))
}

fn push_json_str(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn encode_probe_cache_json(entries: &BTreeMap<ProbeFileKey, CachedProbeEntry>) -> String {
    let mut out = String::from("{\"version\":1,\"entries\":[");
    for (idx, (k, v)) in entries.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str("{\"path\":");
        push_json_str(&mut out, &k.canonical_path);
        out.push_str(&format!(
            ",\"size\":{},\"mtime_secs\":{},\"mtime_nanos\":{}",
            k.file_size, k.mtime_secs, k.mtime_nanos
        ));
        #[cfg(unix)]
        out.push_str(&format!(",\"dev\":{},\"ino\":{}", k.dev, k.ino));
        out.push_str(",\"cc_version\":");
        push_json_str(&mut out, &v.cc_version);
        out.push_str(",\"default_triple\":");
        match &v.default_triple {
            Some(t) => push_json_str(&mut out, t),
            None => out.push_str("null"),
        }
        out.push('}');
    }
    out.push_str("]}\n");
    out
}

struct JsonCursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonCursor<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len()
            && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\r' | b'\n')
        {
            self.pos += 1;
        }
    }

    fn eat(&mut self, expected: u8) -> Option<()> {
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&expected) {
            self.pos += 1;
            Some(())
        } else {
            None
        }
    }

    fn parse_str(&mut self) -> Option<String> {
        self.eat(b'"')?;
        let mut s = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            match b {
                b'"' => return Some(s),
                b'\\' => {
                    let esc = *self.bytes.get(self.pos)?;
                    self.pos += 1;
                    match esc {
                        b'"' => s.push('"'),
                        b'\\' => s.push('\\'),
                        b'/' => s.push('/'),
                        b'n' => s.push('\n'),
                        b'r' => s.push('\r'),
                        b't' => s.push('\t'),
                        b'b' => s.push('\x08'),
                        b'f' => s.push('\x0c'),
                        b'u' => {
                            let hex = std::str::from_utf8(self.bytes.get(self.pos..self.pos + 4)?)
                                .ok()?;
                            let code = u32::from_str_radix(hex, 16).ok()?;
                            self.pos += 4;
                            s.push(char::from_u32(code)?);
                        }
                        _ => return None,
                    }
                }
                _ => {
                    let rest = std::str::from_utf8(&self.bytes[self.pos - 1..]).ok()?;
                    let ch = rest.chars().next()?;
                    self.pos += ch.len_utf8() - 1;
                    s.push(ch);
                }
            }
        }
        None
    }

    fn parse_i64(&mut self) -> Option<i64> {
        self.skip_ws();
        let start = self.pos;
        if self.bytes.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        let digit_start = self.pos;
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
            self.pos += 1;
        }
        if self.pos == digit_start {
            return None;
        }
        std::str::from_utf8(&self.bytes[start..self.pos])
            .ok()?
            .parse()
            .ok()
    }

    fn parse_u64(&mut self) -> Option<u64> {
        self.skip_ws();
        let start = self.pos;
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
            self.pos += 1;
        }
        if self.pos == start {
            return None;
        }
        std::str::from_utf8(&self.bytes[start..self.pos])
            .ok()?
            .parse()
            .ok()
    }

    fn parse_opt_str(&mut self) -> Option<Option<String>> {
        self.skip_ws();
        if self.bytes[self.pos..].starts_with(b"null") {
            self.pos += 4;
            Some(None)
        } else {
            self.parse_str().map(Some)
        }
    }
}

fn parse_probe_cache_json(text: &str) -> Option<BTreeMap<ProbeFileKey, CachedProbeEntry>> {
    let mut cur = JsonCursor {
        bytes: text.as_bytes(),
        pos: 0,
    };
    let mut out = BTreeMap::new();
    let mut version = None;
    cur.eat(b'{')?;
    cur.skip_ws();
    if cur.bytes.get(cur.pos) != Some(&b'}') {
        loop {
            let key = cur.parse_str()?;
            cur.eat(b':')?;
            match key.as_str() {
                "version" => version = Some(cur.parse_u64()?),
                "entries" => {
                    cur.eat(b'[')?;
                    cur.skip_ws();
                    if cur.bytes.get(cur.pos) != Some(&b']') {
                        loop {
                            cur.eat(b'{')?;
                            let mut path = None;
                            let mut size = None;
                            let mut mtime_secs = None;
                            let mut mtime_nanos = None;
                            #[cfg(unix)]
                            let mut dev = None;
                            #[cfg(unix)]
                            let mut ino = None;
                            let mut cc_version = None;
                            let mut default_triple = None;
                            let mut saw_triple = false;
                            cur.skip_ws();
                            if cur.bytes.get(cur.pos) != Some(&b'}') {
                                loop {
                                    let f = cur.parse_str()?;
                                    cur.eat(b':')?;
                                    match f.as_str() {
                                        "path" => path = Some(cur.parse_str()?),
                                        "size" => size = Some(cur.parse_u64()?),
                                        "mtime_secs" => mtime_secs = Some(cur.parse_i64()?),
                                        "mtime_nanos" => {
                                            mtime_nanos =
                                                Some(u32::try_from(cur.parse_u64()?).ok()?)
                                        }
                                        #[cfg(unix)]
                                        "dev" => dev = Some(cur.parse_u64()?),
                                        #[cfg(unix)]
                                        "ino" => ino = Some(cur.parse_u64()?),
                                        "cc_version" => cc_version = Some(cur.parse_str()?),
                                        "default_triple" => {
                                            default_triple = cur.parse_opt_str()?;
                                            saw_triple = true;
                                        }
                                        _ => return None,
                                    }
                                    cur.skip_ws();
                                    if cur.bytes.get(cur.pos) == Some(&b',') {
                                        cur.pos += 1;
                                    } else {
                                        break;
                                    }
                                }
                            }
                            cur.eat(b'}')?;
                            if !saw_triple {
                                return None;
                            }
                            let key = ProbeFileKey {
                                canonical_path: path?,
                                file_size: size?,
                                mtime_secs: mtime_secs?,
                                mtime_nanos: mtime_nanos?,
                                #[cfg(unix)]
                                dev: dev?,
                                #[cfg(unix)]
                                ino: ino?,
                            };
                            out.insert(
                                key,
                                CachedProbeEntry {
                                    cc_version: cc_version?,
                                    default_triple,
                                },
                            );
                            cur.skip_ws();
                            if cur.bytes.get(cur.pos) == Some(&b',') {
                                cur.pos += 1;
                            } else {
                                break;
                            }
                        }
                    }
                    cur.eat(b']')?;
                }
                _ => return None,
            }
            cur.skip_ws();
            if cur.bytes.get(cur.pos) == Some(&b',') {
                cur.pos += 1;
            } else {
                break;
            }
        }
    }
    cur.eat(b'}')?;
    cur.skip_ws();
    if cur.pos != cur.bytes.len() || version != Some(1) {
        return None;
    }
    Some(out)
}

fn probe_version(port: &dyn ToolchainPort, cc: &Path) -> DiagnosticResult<String> {
    let out = port.run(&ToolchainCmd {
        program: cc.to_path_buf(),
        args: vec![OsString::from("--version")],
        stdin: None,
        env: BTreeMap::new(),
    })?;
    if out.exit_code != 0 {
        return Err(backend_config_error(
            "E-NATIVE-TOOLCHAIN-NOT-FOUND",
            format!("{} --version exited with {}", cc.display(), out.exit_code),
            "specify a valid clang/cc driver",
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(text.lines().next().unwrap_or("unknown").trim().to_owned())
}

fn probe_machine(port: &dyn ToolchainPort, cc: &Path) -> DiagnosticResult<String> {
    let out = port.run(&ToolchainCmd {
        program: cc.to_path_buf(),
        args: vec![OsString::from("-dumpmachine")],
        stdin: None,
        env: BTreeMap::new(),
    })?;
    if out.exit_code != 0 {
        return Err(backend_config_error(
            "E-NATIVE-TOOLCHAIN-NOT-FOUND",
            format!(
                "{} -dumpmachine exited with {}",
                cc.display(),
                out.exit_code
            ),
            "specify --target-triple explicitly",
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn normalize_triple(raw: &str) -> &str {
    match raw {
        "x86_64-pc-linux-gnu" | "x86_64-redhat-linux" | "x86_64-linux-gnu" => {
            "x86_64-unknown-linux-gnu"
        }
        "aarch64-linux-gnu" => "aarch64-unknown-linux-gnu",
        s if s.starts_with("arm64-apple-darwin") || s.starts_with("aarch64-apple-darwin") => {
            "aarch64-apple-darwin"
        }
        other => other,
    }
}

fn clip_stderr(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .chars()
        .take(STDERR_CLIP_CHARS)
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    use utiny_abi::TargetSpec;
    use utiny_base::diagnostic::DiagnosticResult;

    use crate::toolchain::{
        HostToolchain, ToolchainCmd, ToolchainOutput, ToolchainPort, sanitize_staged_name,
    };

    #[test]
    fn test_v2_lto_sanitize_staged_name_eliminates_dotdot_and_specials() {
        let cases = [
            ("foo...", ".o"),
            ("foo..", ".o"),
            ("...", ".o"),
            ("dir\\sub\\bar.o", ".o"),
            ("bad\0name", ".o"),
            ("", ".a"),
            ("../../../etc/passwd", ".a"),
        ];
        for (raw, ext) in cases {
            let sanitized = sanitize_staged_name(0, raw, ext);
            assert!(
                !sanitized.contains(".."),
                "raw={raw:?} ext={ext:?} produced literal '..': {sanitized:?}"
            );
            assert!(
                !sanitized.contains('\\') && !sanitized.contains('/') && !sanitized.contains('\0'),
                "raw={raw:?} ext={ext:?} leaked path/null char: {sanitized:?}"
            );
            assert!(
                sanitized.ends_with(ext),
                "raw={raw:?} ext={ext:?} missing ext: {sanitized:?}"
            );
        }
        assert_eq!(sanitize_staged_name(3, "", ".o"), "3_input.o");
        assert_eq!(sanitize_staged_name(0, "foo...", ".o"), "0_foo_.o");
    }

    #[test]
    fn test_v2_lto_resolve_tool_falls_back_to_cc_version_major() {
        struct CapturePort(Arc<Mutex<Vec<PathBuf>>>);
        impl ToolchainPort for CapturePort {
            fn run(&self, cmd: &ToolchainCmd) -> DiagnosticResult<ToolchainOutput> {
                self.0.lock().unwrap().push(cmd.program.clone());
                Ok(ToolchainOutput {
                    exit_code: 0,
                    stdout: b"; linked\n".to_vec(),
                    stderr: Vec::new(),
                })
            }
        }

        let dir =
            std::env::temp_dir().join(format!("utiny-lto-ver-fallback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let make_exec = |name: &str| {
            let p = dir.join(name);
            std::fs::write(&p, "#!/bin/sh\nexit 0\n").expect("write stub");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut perms = std::fs::metadata(&p).unwrap().permissions();
                perms.set_mode(0o755);
                std::fs::set_permissions(&p, perms).unwrap();
            }
            p
        };
        let cc = make_exec("clang");
        let expected_link = make_exec("llvm-link-18");
        let _unsuffixed_link = make_exec("llvm-link");
        let expected_opt = make_exec("opt-18");
        let _unsuffixed_opt = make_exec("opt");

        let calls = Arc::new(Mutex::new(Vec::new()));
        let tc = HostToolchain::new(
            cc.clone(),
            cc.clone(),
            true,
            true,
            "clang version 18.1.3 (1ubuntu1)".to_owned(),
            TargetSpec::from_triple("x86_64-unknown-linux-gnu").unwrap(),
            None,
            Arc::new(CapturePort(calls.clone())),
        );
        let res = tc.link_and_optimize_llvm_ir(&["; a\n", "; b\n"], 2);
        assert!(res.is_ok(), "lto link+opt failed: {res:?}");
        let got = calls.lock().unwrap().clone();
        assert_eq!(
            got,
            vec![expected_link, expected_opt],
            "expected cc_version major fallback to select llvm-link-18 & opt-18"
        );

        // PATH {tool}-18 must win over unsuffixed sibling {tool}.
        let path_dir = dir.join("path_bin");
        std::fs::create_dir_all(&path_dir).expect("mkdir path_bin");
        let path_link = path_dir.join("llvm-link-18");
        std::fs::write(&path_link, "#!/bin/sh\nexit 0\n").expect("write path stub");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&path_link).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&path_link, perms).unwrap();
        }
        std::fs::remove_file(dir.join("llvm-link-18")).expect("remove sibling llvm-link-18");
        let resolved = crate::toolchain::resolve_lto_tool_with_path(
            &None,
            &cc,
            "clang version 18.1.3",
            "llvm-link",
            Some(path_dir.as_os_str()),
        )
        .expect("resolve via PATH major version");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(resolved, path_link);
    }

    static TEST_ENV_LOCK: Mutex<()> = Mutex::new(());

    struct EnvGuard {
        saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    }

    impl EnvGuard {
        fn set(pairs: &[(&'static str, Option<&std::ffi::OsStr>)]) -> Self {
            let mut saved = Vec::with_capacity(pairs.len());
            for &(k, v) in pairs {
                saved.push((k, std::env::var_os(k)));
                // SAFETY: all probe-cache tests hold TEST_ENV_LOCK for their full duration.
                unsafe {
                    match v {
                        Some(val) => std::env::set_var(k, val),
                        None => std::env::remove_var(k),
                    }
                }
            }
            Self { saved }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            for (k, prev) in self.saved.drain(..).rev() {
                // SAFETY: all probe-cache tests hold TEST_ENV_LOCK for their full duration.
                unsafe {
                    match prev {
                        Some(val) => std::env::set_var(k, val),
                        None => std::env::remove_var(k),
                    }
                }
            }
        }
    }

    fn write_exec_script(path: &std::path::Path, body: &str) {
        std::fs::write(path, body).expect("write wrapper script");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(path).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(path, perms).unwrap();
        }
    }

    #[test]
    fn test_v2_w5_perf_01_fake_port_always_runs_discover_probes() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct CountingPort(AtomicUsize);
        impl ToolchainPort for CountingPort {
            fn run(&self, cmd: &ToolchainCmd) -> DiagnosticResult<ToolchainOutput> {
                self.0.fetch_add(1, Ordering::SeqCst);
                let out = if cmd.args.iter().any(|a| a == "--version") {
                    b"fake clang version 18.0.0\n".as_slice()
                } else {
                    b"x86_64-unknown-linux-gnu\n".as_slice()
                };
                Ok(ToolchainOutput {
                    exit_code: 0,
                    stdout: out.to_vec(),
                    stderr: Vec::new(),
                })
            }
        }

        let _guard = TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("utiny-w5b-fake-port-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cc = dir.join("fake-cc");
        write_exec_script(&cc, "#!/bin/sh\nexit 0\n");
        let cache_dir = dir.join("cache");
        let _env = EnvGuard::set(&[
            ("UTINY_TOOLCHAIN_CACHE_DIR", Some(cache_dir.as_os_str())),
            ("UTINY_NO_TOOLCHAIN_CACHE", None),
        ]);

        let port = Arc::new(CountingPort(AtomicUsize::new(0)));
        assert!(!port.supports_probe_cache());
        let cfg = crate::toolchain::ToolchainConfig {
            cc_override: Some(cc.clone()),
            ..Default::default()
        };
        let _ = HostToolchain::discover(cfg.clone(), port.clone()).expect("first discover");
        let _ = HostToolchain::discover(cfg, port.clone()).expect("second discover");
        let calls = port.0.load(Ordering::SeqCst);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            calls, 4,
            "fake port must invoke --version and -dumpmachine on every discover"
        );
        assert!(
            !cache_dir.join("probes.json").exists(),
            "fake port must not write L2 cache"
        );
    }

    #[test]
    fn test_v2_w5_perf_01_process_port_l1_l2_invalidation_corrupt_and_bypass() {
        let _guard = TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("utiny-w5b-proc-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cc = dir.join("mock-clang");
        let counter = dir.join("count.log");
        let cache_dir = dir.join("cache");
        let make_script = |ver: &str| {
            format!(
                "#!/bin/sh\necho x >> '{}'\nif [ \"$1\" = \"--version\" ]; then\n  echo '{ver}'\nelse\n  echo 'x86_64-unknown-linux-gnu'\nfi\n",
                counter.display()
            )
        };
        write_exec_script(&cc, &make_script("mock clang version 18.1.0"));
        let _env = EnvGuard::set(&[
            ("UTINY_TOOLCHAIN_CACHE_DIR", Some(cache_dir.as_os_str())),
            ("UTINY_NO_TOOLCHAIN_CACHE", None),
        ]);

        let port = Arc::new(crate::toolchain::ProcessToolchainPort);
        assert!(
            crate::toolchain::ToolchainPort::supports_probe_cache(port.as_ref()),
            "ProcessToolchainPort must enable probe cache"
        );
        let cfg = crate::toolchain::ToolchainConfig {
            cc_override: Some(cc.clone()),
            ..Default::default()
        };
        let count_lines = || {
            std::fs::read_to_string(&counter)
                .map(|s| s.lines().count())
                .unwrap_or(0)
        };

        // 1. Cold discover populates L1 and L2 (2 subprocesses: --version, -dumpmachine).
        let tc1 = HostToolchain::discover(cfg.clone(), port.clone()).expect("cold discover");
        assert_eq!(tc1.cc_version(), "mock clang version 18.1.0");
        assert_eq!(count_lines(), 2);
        let probes_path = cache_dir.join("probes.json");
        assert!(
            probes_path.is_file(),
            "expected L2 probes.json to be written"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&cache_dir).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "L2 cache dir must be private 0o700");
        }

        // 2. Warm L1 hit spawns zero subprocesses.
        let tc2 = HostToolchain::discover(cfg.clone(), port.clone()).expect("L1 hit");
        assert_eq!(tc2.cc_version(), "mock clang version 18.1.0");
        assert_eq!(count_lines(), 2, "L1 hit must not respawn wrapper");

        // 3. Clearing L1 hits L2 probes.json with zero subprocesses.
        crate::toolchain::clear_probe_cache_l1();
        let tc3 = HostToolchain::discover(cfg.clone(), port.clone()).expect("L2 hit");
        assert_eq!(tc3.cc_version(), "mock clang version 18.1.0");
        assert_eq!(count_lines(), 2, "L2 hit must not respawn wrapper");

        // 4. Changing wrapper size/content invalidates cache immediately.
        write_exec_script(&cc, &make_script("mock clang version 18.9.99-updated"));
        let tc4 = HostToolchain::discover(cfg.clone(), port.clone()).expect("invalidated discover");
        assert_eq!(tc4.cc_version(), "mock clang version 18.9.99-updated");
        assert_eq!(count_lines(), 4, "modified wrapper must re-probe");

        // 5. Corrupt probes.json recovers cleanly on cold L1 and rewrites valid JSON.
        crate::toolchain::clear_probe_cache_l1();
        std::fs::write(&probes_path, "{corrupt json!!!").unwrap();
        let tc5 = HostToolchain::discover(cfg.clone(), port.clone()).expect("corrupt recovery");
        assert_eq!(tc5.cc_version(), "mock clang version 18.9.99-updated");
        assert_eq!(count_lines(), 6, "corrupt L2 with cold L1 must re-probe");
        let repaired = std::fs::read_to_string(&probes_path).unwrap();
        assert!(
            crate::toolchain::parse_probe_cache_json(&repaired).is_some(),
            "corrupt probes.json must be rewritten with valid JSON"
        );

        // 6. UTINY_NO_TOOLCHAIN_CACHE=1 completely bypasses both L1 and L2.
        let bypass_dir = dir.join("bypass-cache");
        let _env_bypass = EnvGuard::set(&[
            ("UTINY_TOOLCHAIN_CACHE_DIR", Some(bypass_dir.as_os_str())),
            ("UTINY_NO_TOOLCHAIN_CACHE", Some(std::ffi::OsStr::new("1"))),
        ]);
        let tc6 = HostToolchain::discover(cfg, port).expect("bypass discover");
        assert_eq!(tc6.cc_version(), "mock clang version 18.9.99-updated");
        assert_eq!(
            count_lines(),
            8,
            "UTINY_NO_TOOLCHAIN_CACHE=1 must bypass cache"
        );
        assert!(
            !bypass_dir.join("probes.json").exists(),
            "UTINY_NO_TOOLCHAIN_CACHE=1 must not create probes.json"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

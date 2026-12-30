//! Explicit `ToolchainPort` DI driver for `clang`/`cc` (direct spawn, zero host leaks).

mod probe_cache;
mod resolve;

use std::collections::BTreeMap;
use std::env;
use std::ffi::OsString;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use utiny_abi::TargetSpec;
use utiny_base::diagnostic::DiagnosticResult;
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::hash::blake3_hex;
use utiny_ir::ssa::module::{SsaModule, Verified};

use crate::archive::{ArchiveMemberInput, build_static_archive};
use crate::spi::{
    EmitKind, EmitOpts, EmittedUnit, NativeEmitter, backend_codegen_error, backend_config_error,
    validate_sanitizers,
};

use probe_cache::probe_toolchain_cached;
use resolve::{
    StageDir, TempFileGuard, atomic_write_file, clip_stderr, ensure_executable, ensure_parent_dir,
    normalize_triple, resolve_cc, resolve_explicit, resolve_lto_tool, single_bag,
    sysroot_has_self_prefixed_ld_script, temp_sibling_path,
};

const MAX_OPT_LEVEL: u8 = 3;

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
        self.push_target_and_sysroot(&mut args, self.cc_is_clang, false);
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
        self.push_target_and_sysroot(&mut args, self.linker_is_clang, true);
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
        self.push_target_and_sysroot(&mut args, self.linker_is_clang, true);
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

    fn push_target_and_sysroot(&self, args: &mut Vec<OsString>, is_clang: bool, for_link: bool) {
        if is_clang {
            args.push(OsString::from("-target"));
            args.push(OsString::from(self.target.triple));
        }
        if let Some(sysroot) = &self.sysroot {
            let omit_sysroot =
                for_link && !is_clang && sysroot_has_self_prefixed_ld_script(sysroot);
            if !omit_sysroot {
                args.push(OsString::from(format!("--sysroot={}", sysroot.display())));
            }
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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    use utiny_abi::TargetSpec;
    use utiny_base::diagnostic::DiagnosticResult;

    use super::probe_cache::TestTempDir;
    use crate::toolchain::{HostToolchain, ToolchainCmd, ToolchainOutput, ToolchainPort};

    #[test]
    fn test_v2_w6_arm64_01_gnu_cross_sysroot_ld_script_guard() {
        use std::ffi::OsString;
        use std::path::Path;

        struct CapturePort {
            cmds: Arc<Mutex<Vec<Vec<OsString>>>>,
            emit_obj: bool,
        }
        impl ToolchainPort for CapturePort {
            fn run(&self, cmd: &ToolchainCmd) -> DiagnosticResult<ToolchainOutput> {
                self.cmds.lock().unwrap().push(cmd.args.clone());
                if !self.emit_obj {
                    if let Some(pos) = cmd.args.iter().position(|a| a == "-o") {
                        if let Some(out_path) = cmd.args.get(pos + 1) {
                            let _ = std::fs::write(out_path, b"\x7fELF");
                        }
                    }
                }
                Ok(ToolchainOutput {
                    exit_code: 0,
                    stdout: if self.emit_obj {
                        b"\x7fELFobj".to_vec()
                    } else {
                        Vec::new()
                    },
                    stderr: Vec::new(),
                })
            }
        }

        let has_sysroot_arg = |args: &[OsString]| {
            args.iter()
                .any(|a| a.to_string_lossy().starts_with("--sysroot="))
        };
        let get_sysroot_arg = |args: &[OsString]| {
            args.iter()
                .map(|a| a.to_string_lossy().into_owned())
                .find(|a| a.starts_with("--sysroot="))
        };

        let target = TargetSpec::from_triple("aarch64-unknown-linux-gnu").unwrap();
        let tmp = TestTempDir::new("utiny-w6b-sysroot-guard");

        // 1. Debian-style cross sysroot whose lib/libm.so references <sysroot>/lib/libm.so.6.
        let debian_sr = tmp.join("debian-aarch64");
        std::fs::create_dir_all(debian_sr.join("lib")).unwrap();
        std::fs::write(
            debian_sr.join("lib/libm.so"),
            format!(
                "/* GNU ld script */\nOUTPUT_FORMAT(elf64-littleaarch64)\nGROUP ( {}/lib/libm.so.6  AS_NEEDED ( {}/lib/libmvec.so.1 ) )\n",
                debian_sr.display(),
                debian_sr.display()
            ),
        )
        .unwrap();

        let gnu_cmds = Arc::new(Mutex::new(Vec::new()));
        let gnu_link_tc = HostToolchain::new(
            PathBuf::from("/fake/clang"),
            PathBuf::from("/fake/aarch64-linux-gnu-gcc"),
            true,
            false,
            "clang version 18".to_owned(),
            target,
            Some(debian_sr.clone()),
            Arc::new(CapturePort {
                cmds: gnu_cmds.clone(),
                emit_obj: false,
            }),
        );
        gnu_link_tc
            .link_executable(
                &[],
                &tmp.join("out_exe"),
                &crate::toolchain::LinkOpts::default(),
            )
            .expect("mock link_executable");
        gnu_link_tc
            .link_shared(
                &[],
                &tmp.join("libout.so"),
                &crate::toolchain::LinkOpts::default(),
            )
            .expect("mock link_shared");
        {
            let recorded = gnu_cmds.lock().unwrap();
            assert_eq!(recorded.len(), 2);
            assert!(
                !has_sysroot_arg(&recorded[0]),
                "GNU link_executable must omit --sysroot for self-prefixed ld script: {:?}",
                recorded[0]
            );
            assert!(
                !has_sysroot_arg(&recorded[1]),
                "GNU link_shared must omit --sysroot for self-prefixed ld script: {:?}",
                recorded[1]
            );
        }

        // compile_ir_to_object with clang must KEEP --sysroot=...
        let cc_cmds = Arc::new(Mutex::new(Vec::new()));
        let cc_tc = HostToolchain::new(
            PathBuf::from("/fake/clang"),
            PathBuf::from("/fake/aarch64-linux-gnu-gcc"),
            true,
            false,
            "clang version 18".to_owned(),
            target,
            Some(debian_sr.clone()),
            Arc::new(CapturePort {
                cmds: cc_cmds.clone(),
                emit_obj: true,
            }),
        );
        cc_tc
            .compile_ir_to_object("", &crate::toolchain::CompileObjectOpts::default())
            .expect("mock compile_ir_to_object");
        {
            let recorded = cc_cmds.lock().unwrap();
            assert_eq!(recorded.len(), 1);
            assert_eq!(
                get_sysroot_arg(&recorded[0]).as_deref(),
                Some(format!("--sysroot={}", debian_sr.display()).as_str()),
                "clang compile_ir_to_object must keep --sysroot"
            );
        }

        // 2. Real chroot sysroot whose lib/libm.so uses `/lib/libm.so.6` must KEEP --sysroot=...
        let chroot_sr = tmp.join("real-chroot");
        std::fs::create_dir_all(chroot_sr.join("lib")).unwrap();
        std::fs::write(
            chroot_sr.join("lib/libm.so"),
            "/* GNU ld script */\nGROUP ( /lib/libm.so.6 /usr/lib/libmvec.so.1 )\n",
        )
        .unwrap();
        let chroot_cmds = Arc::new(Mutex::new(Vec::new()));
        let chroot_tc = HostToolchain::new(
            PathBuf::from("/fake/clang"),
            PathBuf::from("/fake/aarch64-linux-gnu-gcc"),
            true,
            false,
            "clang version 18".to_owned(),
            target,
            Some(chroot_sr.clone()),
            Arc::new(CapturePort {
                cmds: chroot_cmds.clone(),
                emit_obj: false,
            }),
        );
        chroot_tc
            .link_executable(
                &[],
                &tmp.join("chroot_exe"),
                &crate::toolchain::LinkOpts::default(),
            )
            .expect("mock chroot link");
        {
            let recorded = chroot_cmds.lock().unwrap();
            assert_eq!(
                get_sysroot_arg(&recorded[0]).as_deref(),
                Some(format!("--sysroot={}", chroot_sr.display()).as_str()),
                "real chroot must keep --sysroot"
            );
        }

        // 3. ELF binary lib/libm.so must KEEP --sysroot=...
        let elf_sr = tmp.join("elf-sysroot");
        std::fs::create_dir_all(elf_sr.join("lib")).unwrap();
        let mut fake_elf = b"\x7fELFGROUP ".to_vec();
        fake_elf.extend_from_slice(elf_sr.to_string_lossy().as_bytes());
        fake_elf.extend_from_slice(b"/lib/libm.so.6");
        std::fs::write(elf_sr.join("lib/libm.so"), fake_elf).unwrap();
        let elf_cmds = Arc::new(Mutex::new(Vec::new()));
        let elf_tc = HostToolchain::new(
            PathBuf::from("/fake/clang"),
            PathBuf::from("/fake/aarch64-linux-gnu-gcc"),
            true,
            false,
            "clang version 18".to_owned(),
            target,
            Some(elf_sr.clone()),
            Arc::new(CapturePort {
                cmds: elf_cmds.clone(),
                emit_obj: false,
            }),
        );
        elf_tc
            .link_executable(
                &[],
                &tmp.join("elf_exe"),
                &crate::toolchain::LinkOpts::default(),
            )
            .expect("mock elf link");
        {
            let recorded = elf_cmds.lock().unwrap();
            assert_eq!(
                get_sysroot_arg(&recorded[0]).as_deref(),
                Some(format!("--sysroot={}", elf_sr.display()).as_str()),
                "ELF binary libm.so must keep --sysroot"
            );
        }

        // 4. Root `/` must KEEP --sysroot=/
        let root_cmds = Arc::new(Mutex::new(Vec::new()));
        let root_tc = HostToolchain::new(
            PathBuf::from("/fake/clang"),
            PathBuf::from("/fake/aarch64-linux-gnu-gcc"),
            true,
            false,
            "clang version 18".to_owned(),
            target,
            Some(Path::new("/").to_path_buf()),
            Arc::new(CapturePort {
                cmds: root_cmds.clone(),
                emit_obj: false,
            }),
        );
        root_tc
            .link_executable(
                &[],
                &tmp.join("root_exe"),
                &crate::toolchain::LinkOpts::default(),
            )
            .expect("mock root link");
        {
            let recorded = root_cmds.lock().unwrap();
            assert_eq!(
                get_sysroot_arg(&recorded[0]).as_deref(),
                Some("--sysroot=/"),
                "root sysroot must keep --sysroot=/"
            );
        }

        // 5. Clang linker + Debian-style prefix must KEEP --sysroot=...
        let clang_cmds = Arc::new(Mutex::new(Vec::new()));
        let clang_tc = HostToolchain::new(
            PathBuf::from("/fake/clang"),
            PathBuf::from("/fake/clang"),
            true,
            true,
            "clang version 18".to_owned(),
            target,
            Some(debian_sr.clone()),
            Arc::new(CapturePort {
                cmds: clang_cmds.clone(),
                emit_obj: false,
            }),
        );
        clang_tc
            .link_executable(
                &[],
                &tmp.join("clang_exe"),
                &crate::toolchain::LinkOpts::default(),
            )
            .expect("mock clang link");
        {
            let recorded = clang_cmds.lock().unwrap();
            assert_eq!(
                get_sysroot_arg(&recorded[0]).as_deref(),
                Some(format!("--sysroot={}", debian_sr.display()).as_str()),
                "clang linker must keep --sysroot"
            );
        }

        // 6. Comment substring + non-boundary prefix must KEEP --sysroot=...
        let tricky_sr = tmp.join("tricky");
        std::fs::create_dir_all(tricky_sr.join("lib")).unwrap();
        std::fs::write(
            tricky_sr.join("lib/libm.so"),
            format!(
                "/* {} */\nGROUP ( /other{}/lib/libm.so.6 )\n",
                tricky_sr.display(),
                tricky_sr.display()
            ),
        )
        .unwrap();
        let tricky_cmds = Arc::new(Mutex::new(Vec::new()));
        let tricky_tc = HostToolchain::new(
            PathBuf::from("/fake/clang"),
            PathBuf::from("/fake/aarch64-linux-gnu-gcc"),
            true,
            false,
            "clang version 18".to_owned(),
            target,
            Some(tricky_sr.clone()),
            Arc::new(CapturePort {
                cmds: tricky_cmds.clone(),
                emit_obj: false,
            }),
        );
        tricky_tc
            .link_executable(
                &[],
                &tmp.join("tricky_exe"),
                &crate::toolchain::LinkOpts::default(),
            )
            .expect("mock tricky link");
        {
            let recorded = tricky_cmds.lock().unwrap();
            assert_eq!(
                get_sysroot_arg(&recorded[0]).as_deref(),
                Some(format!("--sysroot={}", tricky_sr.display()).as_str()),
                "comment substring and non-boundary prefix must keep --sysroot"
            );
        }

        // 7. Relative sysroot path must KEEP --sysroot=... even if its canonical target matches.
        let rel_sr = tmp.join("rel-base/aarch64");
        std::fs::create_dir_all(rel_sr.join("lib")).unwrap();
        let rel_canon = std::fs::canonicalize(&rel_sr).unwrap();
        std::fs::write(
            rel_sr.join("lib/libm.so"),
            format!("GROUP ( {}/lib/libm.so.6 )\n", rel_canon.display()),
        )
        .unwrap();
        let cwd = std::env::current_dir().unwrap();
        let depth = cwd.components().count().saturating_sub(1);
        let mut rel_path = PathBuf::new();
        for _ in 0..depth {
            rel_path.push("..");
        }
        rel_path.push(rel_canon.strip_prefix("/").unwrap());
        assert!(!rel_path.is_absolute());
        assert!(
            !crate::toolchain::sysroot_has_self_prefixed_ld_script(&rel_path),
            "relative sysroot path `{}` must never trigger ld script omission",
            rel_path.display()
        );
        #[cfg(unix)]
        {
            let root_link = tmp.join("root-link");
            let _ = std::fs::remove_file(&root_link);
            std::os::unix::fs::symlink("/", &root_link).unwrap();
            assert!(
                !crate::toolchain::sysroot_has_self_prefixed_ld_script(&root_link),
                "symlink resolving to root must return false"
            );
        }
    }
}

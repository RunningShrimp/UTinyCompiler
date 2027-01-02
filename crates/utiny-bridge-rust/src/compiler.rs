//! Thin stable `rustc` / `cargo` upstream bridge compiler (`CompilationMode::NativeBridge`).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Condvar, Mutex, OnceLock};

use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::hash::Sha256Builder;
use utiny_base::source::digest_bytes;
use utiny_base::workspace_model::{DiscoveryMode, validate_logical_path};
use utiny_bridge_kit::{
    DEFAULT_SAFE_PATH, TempDirGuard, append_abi_surface_digest, bridge_error,
    empty_bridge_output as empty_output, make_llvm_ir_artifact, sanitized_command_with_env,
};
use utiny_frontend_spi::spi::{
    BridgeAbiSurface, BridgeArtifact, BridgeBuildKind, BridgeCompileContext, BridgeCompileOutput,
};

use crate::abi::extract_abi_surface_and_checks;
use crate::diagnostics::{
    CargoArtifactRecord, parse_cargo_ndjson, parse_rustc_ndjson, split_native_static_libs,
};

#[derive(Debug, Clone)]
struct HostRustcInfo {
    host_triple: String,
    llvm_major: u32,
}

static HOST_RUSTC_INFO: OnceLock<Option<HostRustcInfo>> = OnceLock::new();
static ACTIVE_LOCKFILE_ROOTS: OnceLock<(Mutex<BTreeSet<PathBuf>>, Condvar)> = OnceLock::new();

/// Serializes lockfile-less cargo runs per canonical workspace root and removes
/// any newly generated `Cargo.lock` on drop so source trees stay untouched.
struct LockfileGuard {
    key: PathBuf,
    has_lockfile: bool,
    created_candidates: Vec<PathBuf>,
}

impl LockfileGuard {
    fn acquire(ws_root: &Path, lock_candidates: &[PathBuf]) -> Self {
        let key = fs::canonicalize(ws_root).unwrap_or_else(|_| ws_root.to_path_buf());
        let (lock, cvar) =
            ACTIVE_LOCKFILE_ROOTS.get_or_init(|| (Mutex::new(BTreeSet::new()), Condvar::new()));
        let mut active = lock.lock().unwrap_or_else(|e| e.into_inner());
        while active.contains(&key) {
            active = cvar.wait(active).unwrap_or_else(|e| e.into_inner());
        }
        active.insert(key.clone());
        drop(active);
        let has_lockfile = lock_candidates.iter().any(|p| p.exists());
        let created_candidates = lock_candidates
            .iter()
            .filter(|p| !p.exists())
            .cloned()
            .collect();
        Self {
            key,
            has_lockfile,
            created_candidates,
        }
    }

    fn has_lockfile(&self) -> bool {
        self.has_lockfile
    }
}

impl Drop for LockfileGuard {
    fn drop(&mut self) {
        for path in &self.created_candidates {
            if path.is_file() {
                let _ = fs::remove_file(path);
            }
        }
        if let Some((lock, cvar)) = ACTIVE_LOCKFILE_ROOTS.get() {
            let mut active = lock.lock().unwrap_or_else(|e| e.into_inner());
            active.remove(&self.key);
            cvar.notify_all();
        }
    }
}

fn sanitized_command(program: &str) -> Command {
    let mut cmd =
        sanitized_command_with_env(program, &["RUSTUP_HOME", "CARGO_HOME"], DEFAULT_SAFE_PATH);
    cmd.env("CARGO_TERM_COLOR", "never");
    cmd
}

fn resolve_edition(std_opt: Option<&str>) -> &'static str {
    match std_opt.unwrap_or("2024") {
        "2018" => "2018",
        "2021" | "rust2021" => "2021",
        _ => "2024",
    }
}

fn sanitize_crate_name(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() || out.as_bytes()[0].is_ascii_digit() {
        out.insert(0, '_');
    }
    if matches!(
        out.as_str(),
        "as" | "break"
            | "const"
            | "continue"
            | "crate"
            | "else"
            | "enum"
            | "extern"
            | "false"
            | "fn"
            | "for"
            | "if"
            | "impl"
            | "in"
            | "let"
            | "loop"
            | "match"
            | "mod"
            | "move"
            | "mut"
            | "pub"
            | "ref"
            | "return"
            | "self"
            | "Self"
            | "static"
            | "struct"
            | "super"
            | "trait"
            | "true"
            | "type"
            | "unsafe"
            | "use"
            | "where"
            | "while"
            | "async"
            | "await"
            | "dyn"
    ) {
        out.push_str("_mod");
    }
    out
}

#[derive(Debug, Clone)]
struct RustBackendConfig {
    backend_path: PathBuf,
    toolchain: Option<String>,
}

fn rust_backend_config() -> Option<RustBackendConfig> {
    let backend_raw = std::env::var_os("UTINY_RUST_CODEGEN_BACKEND")?;
    if backend_raw.is_empty() {
        return None;
    }
    let toolchain = std::env::var_os("UTINY_RUST_TOOLCHAIN")
        .filter(|v| !v.is_empty())
        .map(|v| v.to_string_lossy().into_owned());
    Some(RustBackendConfig {
        backend_path: PathBuf::from(backend_raw),
        toolchain,
    })
}

fn rust_rustc_command(toolchain: Option<&str>) -> Command {
    if let Some(tc) = toolchain {
        if tc.contains(std::path::MAIN_SEPARATOR) || Path::new(tc).is_file() {
            return sanitized_command(tc);
        }
        let mut cmd = sanitized_command("rustc");
        if tc.starts_with('+') {
            cmd.arg(tc);
        } else {
            cmd.arg(format!("+{tc}"));
        }
        return cmd;
    }
    sanitized_command("rustc")
}

fn rust_cargo_command(toolchain: Option<&str>) -> Command {
    if let Some(tc) = toolchain {
        if tc.contains(std::path::MAIN_SEPARATOR) || Path::new(tc).is_file() {
            let mut cmd = sanitized_command("cargo");
            cmd.env("RUSTC", tc);
            return cmd;
        }
        let mut cmd = sanitized_command("cargo");
        if tc.starts_with('+') {
            cmd.arg(tc);
        } else {
            cmd.arg(format!("+{tc}"));
        }
        return cmd;
    }
    sanitized_command("cargo")
}

fn parse_rustc_info(stdout: &[u8]) -> Option<HostRustcInfo> {
    let text = String::from_utf8_lossy(stdout);
    let mut host_triple = String::new();
    let mut llvm_major = 0u32;
    for line in text.lines() {
        if let Some(triple) = line.strip_prefix("host:") {
            host_triple = triple.trim().to_owned();
        } else if let Some(ver) = line.strip_prefix("LLVM version:") {
            if let Some(maj) = ver.trim().split('.').next() {
                llvm_major = maj.parse::<u32>().unwrap_or(0);
            }
        }
    }
    if host_triple.is_empty() {
        return None;
    }
    Some(HostRustcInfo {
        host_triple,
        llvm_major,
    })
}

fn rustc_info_for(toolchain: Option<&str>) -> Option<HostRustcInfo> {
    let Some(tc) = toolchain else {
        return host_rustc_info().cloned();
    };
    let out = rust_rustc_command(Some(tc)).args(["-vV"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    parse_rustc_info(&out.stdout)
}

fn host_rustc_info() -> Option<&'static HostRustcInfo> {
    HOST_RUSTC_INFO
        .get_or_init(|| {
            let out = sanitized_command("rustc").args(["-vV"]).output().ok()?;
            if !out.status.success() {
                return None;
            }
            parse_rustc_info(&out.stdout)
        })
        .as_ref()
}

fn shared_lib_ext(target_triple: &str) -> &'static str {
    let lower = target_triple.to_ascii_lowercase();
    if lower.contains("-apple-") || lower.contains("-darwin") {
        "dylib"
    } else if lower.contains("-windows-") || lower.ends_with("-windows") {
        "dll"
    } else {
        "so"
    }
}

fn normalize_target_name(raw: &str) -> String {
    raw.replace('-', "_")
}

#[derive(Debug, Default)]
struct CargoManifestInfo {
    package_name: Option<String>,
    has_lib_target: bool,
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_double = false;
    let mut in_single = false;
    let mut escape = false;
    for (idx, ch) in line.char_indices() {
        if escape {
            escape = false;
            continue;
        }
        match ch {
            '\\' if in_double => escape = true,
            '"' if !in_single => in_double = !in_double,
            '\'' if !in_double => in_single = !in_single,
            '#' if !in_double && !in_single => return &line[..idx],
            _ => {}
        }
    }
    line
}

fn parse_cargo_manifest_info(manifest_path: &Path) -> CargoManifestInfo {
    let mut info = CargoManifestInfo::default();
    if let Some(parent) = manifest_path.parent() {
        if parent.join("src/lib.rs").is_file() {
            info.has_lib_target = true;
        }
    }
    let Ok(text) = fs::read_to_string(manifest_path) else {
        return info;
    };
    let mut section = String::new();
    for raw_line in text.lines() {
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = rest.trim().to_owned();
            if section == "lib" {
                info.has_lib_target = true;
            }
            continue;
        }
        if section == "package" && info.package_name.is_none() {
            if let Some((key, val)) = line.split_once('=') {
                if key.trim() == "name" {
                    let v = val.trim();
                    let unquoted = v
                        .strip_prefix('"')
                        .and_then(|s| s.strip_suffix('"'))
                        .or_else(|| v.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')));
                    if let Some(name) = unquoted.filter(|s| !s.is_empty()) {
                        info.package_name = Some(name.to_owned());
                    }
                }
            }
        }
    }
    info
}

fn hash_disk_file(sh: &mut Sha256Builder, label: &str, path: &Path) {
    if let Ok(bytes) = fs::read(path) {
        sh.field(label);
        sh.field(&digest_bytes(&bytes));
    }
}

fn compute_digests(
    ctx: &BridgeCompileContext<'_>,
    edition: &str,
    abi: &BridgeAbiSurface,
    cargo_manifest: Option<(&Path, &Path)>,
    backend_cfg: Option<&RustBackendConfig>,
) -> (String, String) {
    let file_set: BTreeSet<&str> = ctx.module.files.iter().map(String::as_str).collect();
    let mut sh = Sha256Builder::new();
    sh.field("utiny.bridge.rust.src.v1");
    sh.field(edition);
    sh.field(ctx.target_triple);
    sh.field(&ctx.opt_level.to_string());
    sh.field(if ctx.debug { "dbg" } else { "nodbg" });
    sh.field(if ctx.pic { "pic" } else { "nopic" });
    sh.field(if ctx.lto { "lto" } else { "nolto" });
    if let Some(cfg) = backend_cfg {
        sh.field("utiny.rust.backend");
        sh.field(&cfg.backend_path.to_string_lossy());
        hash_disk_file(&mut sh, "utiny.rust.backend.bytes", &cfg.backend_path);
        if let Some(tc) = cfg.toolchain.as_deref() {
            sh.field("utiny.rust.toolchain");
            sh.field(tc);
        }
    }
    if let Some((ws_root, manifest_path)) = cargo_manifest {
        hash_disk_file(&mut sh, "cargo.toml", manifest_path);
        let ws_lock = ws_root.join("Cargo.lock");
        hash_disk_file(&mut sh, "cargo.lock", &ws_lock);
        if let Some(manifest_dir) = manifest_path.parent() {
            let member_lock = manifest_dir.join("Cargo.lock");
            if member_lock != ws_lock {
                hash_disk_file(&mut sh, "member.cargo.lock", &member_lock);
            }
            hash_disk_file(&mut sh, "build.rs", &manifest_dir.join("build.rs"));
            if manifest_dir != ws_root {
                hash_disk_file(&mut sh, "ws.build.rs", &ws_root.join("build.rs"));
            }
        } else {
            hash_disk_file(&mut sh, "ws.build.rs", &ws_root.join("build.rs"));
        }
    }
    for f in &ctx.workspace.snapshot.files {
        if file_set.contains(f.logical_path.as_str()) {
            sh.field(&f.logical_path);
            sh.field(&f.digest);
        }
    }
    let source_digest = sh.finish_prefixed();

    let mut ih = Sha256Builder::new();
    append_abi_surface_digest(&mut ih, "utiny.bridge.rust.iface.v1", abi, false);
    let interface_digest = ih.finish_prefixed();
    (source_digest, interface_digest)
}

fn locate_cargo_manifest(ctx: &BridgeCompileContext<'_>) -> Option<(PathBuf, PathBuf)> {
    if ctx.workspace.discovery != DiscoveryMode::CargoToml {
        return None;
    }
    let root_str = ctx.workspace.root_dir.as_deref()?;
    let ws_root = PathBuf::from(root_str);
    if let Some(dir) = ctx.module.dir.as_deref() {
        let member_manifest = ws_root.join(dir).join("Cargo.toml");
        if member_manifest.is_file() {
            return Some((ws_root, member_manifest));
        }
    }
    let root_manifest = ws_root.join("Cargo.toml");
    if root_manifest.is_file() {
        return Some((ws_root, root_manifest));
    }
    None
}

fn select_crate_root(files: &[String], prefer_lib: bool) -> Option<&str> {
    let priorities: &[&str] = if prefer_lib {
        &["src/lib.rs", "lib.rs", "src/main.rs", "main.rs"]
    } else {
        &["src/main.rs", "main.rs", "src/lib.rs", "lib.rs"]
    };
    for wanted in priorities {
        if let Some(hit) = files.iter().find(|f| f.as_str() == *wanted) {
            return Some(hit.as_str());
        }
    }
    for wanted in priorities {
        if let Some(hit) = files.iter().find(|f| f.ends_with(&format!("/{wanted}"))) {
            return Some(hit.as_str());
        }
    }
    files
        .iter()
        .find(|f| f.ends_with(".rs"))
        .map(String::as_str)
}

/// Compiles a single Rust module via `cargo` (Cargo.toml roots) or `rustc` (standalone staging).
pub fn compile_rust_bridge(ctx: &BridgeCompileContext<'_>) -> BridgeCompileOutput {
    let backend_cfg = rust_backend_config();
    let edition = resolve_edition(ctx.workspace.language_standard.as_deref());
    let (abi_surface, abi_diags) = extract_abi_surface_and_checks(
        &ctx.module.module_id,
        &ctx.module.language_profile,
        &ctx.workspace.snapshot,
        &ctx.module.files,
        ctx.target_triple,
    );
    let cargo_manifest = locate_cargo_manifest(ctx);
    let cargo_refs = cargo_manifest
        .as_ref()
        .map(|(ws_root, manifest_path)| (ws_root.as_path(), manifest_path.as_path()));
    let (source_digest, interface_digest) =
        compute_digests(ctx, edition, &abi_surface, cargo_refs, backend_cfg.as_ref());

    if !abi_diags.is_empty() {
        let mut bag = DiagnosticBag::new(ctx.limits);
        for d in abi_diags {
            bag.push(d);
        }
        if bag.has_errors() {
            return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
        }
    }

    if let Some(cfg) = backend_cfg.as_ref() {
        if !cfg.backend_path.is_file() {
            let mut bag = DiagnosticBag::new(ctx.limits);
            bag.push_boxed(bridge_error(
                "E-NATIVE-TOOLCHAIN-FAILED",
                format!(
                    "UTINY_RUST_CODEGEN_BACKEND does not exist or is not a file: {}",
                    cfg.backend_path.display()
                ),
                "point UTINY_RUST_CODEGEN_BACKEND at a built librustc_codegen_utiny.so",
            ));
            return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
        }
    }

    let host_info = rustc_info_for(backend_cfg.as_ref().and_then(|c| c.toolchain.as_deref()));
    let llvm_major = if backend_cfg.is_some() {
        18
    } else {
        host_info.as_ref().map_or(0, |i| i.llvm_major)
    };

    if ctx.lto && llvm_major != 18 {
        let mut bag = DiagnosticBag::new(ctx.limits);
        let ver_desc = if llvm_major == 0 {
            "an unknown LLVM version".to_owned()
        } else {
            format!("LLVM {llvm_major}")
        };
        bag.push_boxed(bridge_error(
            "E-NATIVE-TOOLCHAIN-FAILED",
            format!(
                "--lto is unsupported when rustc bundles {ver_desc}, which cannot participate in LLVM-18 LTO"
            ),
            "build without --lto so Rust compiles natively or emits verbatim LLVM IR without LLVM-18 LTO",
        ));
        return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
    }

    if ctx.is_mixed
        && abi_surface.has_entry_main
        && matches!(
            ctx.build_kind,
            BridgeBuildKind::Executable | BridgeBuildKind::SharedLib
        )
    {
        let mut bag = DiagnosticBag::new(ctx.limits);
        let mut diag = bridge_error(
            "E-ABI-MIXED-UNSUPPORTED",
            format!(
                "mixed workspace Rust module `{}` defines `fn main()`, which cannot be linked via staticlib alongside UTiny modules",
                ctx.module.module_id
            ),
            "place `main` in C and export `#[unsafe(no_mangle)] pub extern \"C\" fn ...` from Rust for bidirectional C<->Rust calls",
        );
        diag.stage = "link".to_owned();
        bag.push_boxed(diag);
        return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
    }

    let pass_target = !ctx.target_triple.is_empty()
        && host_info.as_ref().map(|i| i.host_triple.as_str()) != Some(ctx.target_triple);
    let host_triple_opt = host_info.as_ref().map(|i| i.host_triple.as_str());

    if let Some((ws_root, manifest_path)) = cargo_manifest {
        return compile_via_cargo(
            ctx,
            &ws_root,
            &manifest_path,
            pass_target,
            host_triple_opt,
            backend_cfg.as_ref(),
            llvm_major,
            source_digest,
            interface_digest,
            abi_surface,
        );
    }

    compile_via_rustc(
        ctx,
        edition,
        pass_target,
        backend_cfg.as_ref(),
        llvm_major,
        source_digest,
        interface_digest,
        abi_surface,
    )
}

fn apply_cargo_profile_flags(cmd: &mut Command, opt_level: u8, debug: bool) {
    let profile = if opt_level >= 2 { "release" } else { "dev" };
    if opt_level >= 2 {
        cmd.arg("--release");
    }
    cmd.arg("--config")
        .arg(format!("profile.{profile}.opt-level={}", opt_level.min(3)));
    cmd.arg("--config").arg(format!(
        "profile.{profile}.debug={}",
        if debug { "true" } else { "false" }
    ));
}

#[allow(clippy::too_many_arguments)]
fn compile_via_cargo(
    ctx: &BridgeCompileContext<'_>,
    ws_root: &Path,
    manifest_path: &Path,
    pass_target: bool,
    host_triple: Option<&str>,
    backend_cfg: Option<&RustBackendConfig>,
    llvm_major: u32,
    source_digest: String,
    interface_digest: String,
    abi_surface: BridgeAbiSurface,
) -> BridgeCompileOutput {
    let stage = match TempDirGuard::new("rust-cargo") {
        Ok(s) => s,
        Err(e) => {
            let mut bag = DiagnosticBag::new(ctx.limits);
            bag.push_boxed(bridge_error(
                "E-RUST-COMPILE",
                format!("failed to create staging directory for cargo: {e}"),
                "verify TMPDIR is writable",
            ));
            return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
        }
    };
    let manifest_info = parse_cargo_manifest_info(manifest_path);
    let mut lock_candidates = vec![ws_root.join("Cargo.lock")];
    if let Some(manifest_dir) = manifest_path.parent() {
        let member_lock = manifest_dir.join("Cargo.lock");
        if member_lock != lock_candidates[0] {
            lock_candidates.push(member_lock);
        }
    }
    let lock_guard = LockfileGuard::acquire(ws_root, &lock_candidates);
    let has_lockfile = lock_guard.has_lockfile();

    let target_dir = stage.path().join("target");
    let mut cmd = rust_cargo_command(backend_cfg.and_then(|c| c.toolchain.as_deref()));
    let effective_target = if pass_target {
        Some(ctx.target_triple)
    } else if backend_cfg.is_some() {
        host_triple.filter(|t| !t.is_empty())
    } else {
        None
    };
    if let Some(cfg) = backend_cfg {
        let be = cfg.backend_path.display().to_string();
        if let Some(t) = effective_target {
            let key = format!(
                "CARGO_TARGET_{}_RUSTFLAGS",
                t.to_ascii_uppercase().replace('-', "_")
            );
            cmd.env(key, format!("-Zcodegen-backend={be} -Cpanic=abort"));
        } else {
            cmd.env(
                "CARGO_ENCODED_RUSTFLAGS",
                format!("-Zcodegen-backend={be}\x1f-C\x1fpanic=abort"),
            );
        }
    }
    let effective_kind =
        if ctx.lto && backend_cfg.is_some() && ctx.build_kind != BridgeBuildKind::CheckOnly {
            BridgeBuildKind::LlvmIr
        } else if ctx.is_mixed && ctx.build_kind != BridgeBuildKind::CheckOnly {
            BridgeBuildKind::StaticLib
        } else {
            ctx.build_kind
        };

    match effective_kind {
        BridgeBuildKind::CheckOnly => {
            cmd.args(["check", "--message-format=json", "--manifest-path"]);
            cmd.arg(manifest_path);
            cmd.arg("--target-dir").arg(&target_dir);
            if has_lockfile {
                cmd.arg("--locked");
            }
            apply_cargo_profile_flags(&mut cmd, ctx.opt_level, ctx.debug);
            if let Some(t) = effective_target {
                cmd.args(["--target", t]);
            }
        }
        BridgeBuildKind::Executable => {
            cmd.args(["build", "--message-format=json", "--manifest-path"]);
            cmd.arg(manifest_path);
            cmd.arg("--target-dir").arg(&target_dir);
            if has_lockfile {
                cmd.arg("--locked");
            }
            apply_cargo_profile_flags(&mut cmd, ctx.opt_level, ctx.debug);
            if let Some(t) = effective_target {
                cmd.args(["--target", t]);
            }
        }
        BridgeBuildKind::StaticLib => {
            cmd.args([
                "rustc",
                "--lib",
                "--crate-type=staticlib",
                "--message-format=json",
                "--manifest-path",
            ]);
            cmd.arg(manifest_path);
            cmd.arg("--target-dir").arg(&target_dir);
            if has_lockfile {
                cmd.arg("--locked");
            }
            apply_cargo_profile_flags(&mut cmd, ctx.opt_level, ctx.debug);
            if let Some(t) = effective_target {
                cmd.args(["--target", t]);
            }
            cmd.args(["--", "--print=native-static-libs"]);
            if ctx.pic {
                cmd.args(["-C", "relocation-model=pic"]);
            }
        }
        BridgeBuildKind::SharedLib => {
            cmd.args([
                "rustc",
                "--lib",
                "--crate-type=cdylib",
                "--message-format=json",
                "--manifest-path",
            ]);
            cmd.arg(manifest_path);
            cmd.arg("--target-dir").arg(&target_dir);
            if has_lockfile {
                cmd.arg("--locked");
            }
            apply_cargo_profile_flags(&mut cmd, ctx.opt_level, ctx.debug);
            if let Some(t) = effective_target {
                cmd.args(["--target", t]);
            }
        }
        BridgeBuildKind::Object => {
            cmd.arg("rustc");
            if manifest_info.has_lib_target {
                cmd.arg("--lib");
            } else if let Some(pkg) = manifest_info.package_name.as_deref() {
                cmd.args(["--bin", pkg]);
            } else {
                cmd.arg("--lib");
            }
            cmd.args(["--message-format=json", "--manifest-path"]);
            cmd.arg(manifest_path);
            cmd.arg("--target-dir").arg(&target_dir);
            if has_lockfile {
                cmd.arg("--locked");
            }
            apply_cargo_profile_flags(&mut cmd, ctx.opt_level, ctx.debug);
            if let Some(t) = effective_target {
                cmd.args(["--target", t]);
            }
            cmd.args(["--", "--emit=obj"]);
        }
        BridgeBuildKind::LlvmIr => {
            cmd.arg("rustc");
            if manifest_info.has_lib_target {
                cmd.arg("--lib");
            } else if let Some(pkg) = manifest_info.package_name.as_deref() {
                cmd.args(["--bin", pkg]);
            } else {
                cmd.arg("--lib");
            }
            cmd.args(["--message-format=json", "--manifest-path"]);
            cmd.arg(manifest_path);
            cmd.arg("--target-dir").arg(&target_dir);
            if has_lockfile {
                cmd.arg("--locked");
            }
            apply_cargo_profile_flags(&mut cmd, ctx.opt_level, ctx.debug);
            if let Some(t) = effective_target {
                cmd.args(["--target", t]);
            }
            cmd.args(["--", "--emit=llvm-ir"]);
        }
    }

    let output = match cmd.output() {
        Ok(o) => o,
        Err(e) => {
            let mut bag = DiagnosticBag::new(ctx.limits);
            bag.push_boxed(bridge_error(
                "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                format!("failed to invoke `cargo`: {e}"),
                "ensure stable `cargo` and `rustc` are installed and on PATH",
            ));
            return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let (mut bag, records, nsl_tokens) =
        parse_cargo_ndjson(&stdout, &stderr, Some(ws_root), ctx.limits);

    if !output.status.success() {
        if !bag.has_errors() {
            let tail = stderr.trim();
            let detail = if tail.is_empty() { stdout.trim() } else { tail };
            bag.push_boxed(bridge_error(
                "E-RUST-COMPILE",
                format!(
                    "cargo exited with {}: {}",
                    output.status.code().unwrap_or(-1),
                    clip_text(detail, 512)
                ),
                "inspect Cargo.toml and upstream cargo diagnostics",
            ));
        }
        return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
    }

    let (extra_link_libs, extra_link_args) = split_native_static_libs(&nsl_tokens);
    let mut artifacts = Vec::new();
    if effective_kind != BridgeBuildKind::CheckOnly {
        match collect_cargo_artifact(
            effective_kind,
            &ctx.module.module_id,
            manifest_info.package_name.as_deref(),
            llvm_major,
            &records,
        ) {
            Ok(Some(art)) => artifacts.push(art),
            Ok(None) => {
                bag.push_boxed(bridge_error(
                    "E-RUST-COMPILE",
                    format!(
                        "cargo produced no matching artifact for build kind `{effective_kind:?}`"
                    ),
                    "use `utiny check` or `--emit staticlib` for library-only Cargo packages",
                ));
            }
            Err(msg) => {
                bag.push_boxed(bridge_error(
                    "E-RUST-COMPILE",
                    msg,
                    "check cargo output permissions and target directory",
                ));
            }
        }
    }

    BridgeCompileOutput {
        module_id: ctx.module.module_id.clone(),
        source_digest,
        interface_digest,
        ssa_modules: Vec::new(),
        artifacts,
        abi_surface,
        extra_link_libs,
        extra_link_args,
        diagnostics: bag,
    }
}

fn collect_cargo_artifact(
    kind: BridgeBuildKind,
    module_id: &str,
    package_name: Option<&str>,
    llvm_major: u32,
    records: &[CargoArtifactRecord],
) -> Result<Option<BridgeArtifact>, String> {
    let norm_mod = normalize_target_name(module_id);
    let norm_pkg = package_name.map(normalize_target_name);
    let matches_target = |r: &CargoArtifactRecord| {
        let norm_t = normalize_target_name(&r.target_name);
        norm_t == norm_mod || norm_pkg.as_deref() == Some(norm_t.as_str())
    };
    let pick_path =
        |pred: &dyn Fn(&CargoArtifactRecord) -> Option<String>| -> Result<Option<String>, String> {
            let mut hits: Vec<(String, String)> = Vec::new();
            for r in records {
                if !matches_target(r) {
                    continue;
                }
                if let Some(p) = pred(r) {
                    hits.push((r.target_name.clone(), p));
                }
            }
            match hits.len() {
                0 => Ok(None),
                1 => Ok(Some(hits.remove(0).1)),
                _ => {
                    let names: Vec<&str> = hits.iter().map(|(n, _)| n.as_str()).collect();
                    Err(format!(
                        "ambiguous cargo artifacts for build kind `{kind:?}` matching `{module_id}`: {}",
                        names.join(", ")
                    ))
                }
            }
        };

    match kind {
        BridgeBuildKind::CheckOnly => Ok(None),
        BridgeBuildKind::Executable => {
            let Some(path) = pick_path(&|r| {
                if r.target_kinds.iter().any(|k| k == "bin") {
                    r.executable.clone()
                } else {
                    None
                }
            })?
            else {
                return Ok(None);
            };
            let bytes = fs::read(&path)
                .map_err(|e| format!("failed to read cargo binary `{path}`: {e}"))?;
            Ok(Some(BridgeArtifact::LinkedBinary { bytes }))
        }
        BridgeBuildKind::StaticLib => {
            let Some(path) = pick_path(&|r| {
                if r.crate_types.iter().any(|k| k == "staticlib") {
                    r.filenames.iter().find(|f| f.ends_with(".a")).cloned()
                } else {
                    None
                }
            })?
            else {
                return Ok(None);
            };
            let bytes = fs::read(&path)
                .map_err(|e| format!("failed to read cargo staticlib `{path}`: {e}"))?;
            let name = Path::new(&path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| format!("lib{module_id}.a"));
            Ok(Some(BridgeArtifact::StaticArchive { name, bytes }))
        }
        BridgeBuildKind::SharedLib => {
            let Some(path) = pick_path(&|r| {
                if r.crate_types.iter().any(|k| k == "cdylib") {
                    r.filenames
                        .iter()
                        .find(|f| {
                            f.ends_with(".so") || f.ends_with(".dylib") || f.ends_with(".dll")
                        })
                        .cloned()
                } else {
                    None
                }
            })?
            else {
                return Ok(None);
            };
            let bytes = fs::read(&path)
                .map_err(|e| format!("failed to read cargo cdylib `{path}`: {e}"))?;
            Ok(Some(BridgeArtifact::LinkedBinary { bytes }))
        }
        BridgeBuildKind::Object => {
            let Some(path) = pick_path(&|r| find_emitted_cargo_file(r, ".o"))? else {
                return Ok(None);
            };
            let bytes = fs::read(&path)
                .map_err(|e| format!("failed to read cargo object `{path}`: {e}"))?;
            let name = Path::new(&path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| format!("{module_id}.o"));
            Ok(Some(BridgeArtifact::ObjectFile { name, bytes }))
        }
        BridgeBuildKind::LlvmIr => {
            let Some(path) = pick_path(&|r| find_emitted_cargo_file(r, ".ll"))? else {
                return Ok(None);
            };
            let ir_text = fs::read_to_string(&path)
                .map_err(|e| format!("failed to read cargo LLVM IR `{path}`: {e}"))?;
            Ok(Some(make_llvm_ir_artifact(module_id, llvm_major, ir_text)))
        }
    }
}

fn find_emitted_cargo_file(r: &CargoArtifactRecord, ext: &str) -> Option<String> {
    if let Some(hit) = r.filenames.iter().find(|f| f.ends_with(ext)) {
        return Some(hit.clone());
    }
    // `cargo rustc -- --emit=obj|llvm-ir` emits `<name>-<hash>.o|.ll` alongside
    // `lib<name>-<hash>.rmeta` without listing the side-output in JSON `filenames`.
    for f in &r.filenames {
        let path = Path::new(f);
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if path.extension().and_then(|e| e.to_str()) == Some("rmeta") {
            let trimmed = stem.strip_prefix("lib").unwrap_or(stem);
            let candidate = path.with_file_name(format!("{trimmed}{ext}"));
            if candidate.is_file() {
                return Some(candidate.to_string_lossy().into_owned());
            }
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn compile_via_rustc(
    ctx: &BridgeCompileContext<'_>,
    edition: &str,
    pass_target: bool,
    backend_cfg: Option<&RustBackendConfig>,
    llvm_major: u32,
    source_digest: String,
    interface_digest: String,
    abi_surface: BridgeAbiSurface,
) -> BridgeCompileOutput {
    let stage = match TempDirGuard::new("rust-rustc") {
        Ok(s) => s,
        Err(e) => {
            let mut bag = DiagnosticBag::new(ctx.limits);
            bag.push_boxed(bridge_error(
                "E-RUST-COMPILE",
                format!("failed to create staging directory for rustc: {e}"),
                "verify TMPDIR is writable",
            ));
            return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
        }
    };

    let file_set: BTreeSet<&str> = ctx.module.files.iter().map(String::as_str).collect();
    for captured in &ctx.workspace.snapshot.files {
        if !file_set.contains(captured.logical_path.as_str()) {
            continue;
        }
        if let Err(diag) = validate_logical_path(&captured.logical_path) {
            let mut bag = DiagnosticBag::new(ctx.limits);
            bag.push_boxed(diag);
            return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
        }
        let dest = stage.path().join(&captured.logical_path);
        if let Some(parent) = dest.parent() {
            if let Err(e) = fs::create_dir_all(parent) {
                let mut bag = DiagnosticBag::new(ctx.limits);
                bag.push_boxed(bridge_error(
                    "E-RUST-COMPILE",
                    format!("failed to stage `{}`: {e}", captured.logical_path),
                    "verify TMPDIR is writable",
                ));
                return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
            }
        }
        if let Err(e) = fs::write(&dest, &captured.bytes) {
            let mut bag = DiagnosticBag::new(ctx.limits);
            bag.push_boxed(bridge_error(
                "E-RUST-COMPILE",
                format!(
                    "failed to write staged file `{}`: {e}",
                    captured.logical_path
                ),
                "verify TMPDIR is writable",
            ));
            return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
        }
    }

    let prefer_lib = (ctx.is_mixed && !abi_surface.has_entry_main)
        || matches!(
            ctx.build_kind,
            BridgeBuildKind::StaticLib | BridgeBuildKind::SharedLib
        );
    let Some(root_rel) = select_crate_root(&ctx.module.files, prefer_lib) else {
        let mut bag = DiagnosticBag::new(ctx.limits);
        bag.push_boxed(bridge_error(
            "E-RUST-COMPILE",
            format!(
                "Rust module `{}` contains no `.rs` source files",
                ctx.module.module_id
            ),
            "list at least one `.rs` source file in the module",
        ));
        return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
    };
    let root_path = stage.path().join(root_rel);
    let crate_name = sanitize_crate_name(&ctx.module.module_id);
    let effective_kind =
        if ctx.lto && backend_cfg.is_some() && ctx.build_kind != BridgeBuildKind::CheckOnly {
            BridgeBuildKind::LlvmIr
        } else if ctx.is_mixed && ctx.build_kind != BridgeBuildKind::CheckOnly {
            BridgeBuildKind::StaticLib
        } else {
            ctx.build_kind
        };

    let mut cmd = rust_rustc_command(backend_cfg.and_then(|c| c.toolchain.as_deref()));
    cmd.arg("--edition")
        .arg(edition)
        .arg("--crate-name")
        .arg(&crate_name)
        .arg("--error-format=json")
        .arg(format!("--remap-path-prefix={}=", stage.path().display()))
        .arg("-C")
        .arg(format!("opt-level={}", ctx.opt_level.min(3)))
        .arg("-C")
        .arg(format!(
            "metadata={}",
            &source_digest[..source_digest.len().min(20)]
        ));
    if let Some(cfg) = backend_cfg {
        cmd.arg(format!("-Zcodegen-backend={}", cfg.backend_path.display()))
            .args(["-C", "panic=abort"]);
    }
    if ctx.debug {
        cmd.args(["-C", "debuginfo=2"]);
    }
    if ctx.pic || effective_kind == BridgeBuildKind::SharedLib {
        cmd.args(["-C", "relocation-model=pic"]);
    }
    if pass_target {
        cmd.args(["--target", ctx.target_triple]);
    }

    let out_path = match effective_kind {
        BridgeBuildKind::CheckOnly => {
            let ct = if abi_surface.has_entry_main {
                "bin"
            } else {
                "lib"
            };
            let p = stage.path().join(format!("{crate_name}.mir"));
            cmd.arg(format!("--crate-type={ct}"))
                .arg("--emit=mir")
                .arg("-o")
                .arg(&p);
            p
        }
        BridgeBuildKind::Executable => {
            let p = stage.path().join(format!("{crate_name}.bin"));
            cmd.arg("--crate-type=bin").arg("-o").arg(&p);
            p
        }
        BridgeBuildKind::StaticLib => {
            let p = stage.path().join(format!("lib{crate_name}.a"));
            cmd.arg("--crate-type=staticlib")
                .arg("--print=native-static-libs")
                .arg("-o")
                .arg(&p);
            p
        }
        BridgeBuildKind::SharedLib => {
            let ext = shared_lib_ext(ctx.target_triple);
            let p = stage.path().join(format!("lib{crate_name}.{ext}"));
            cmd.arg("--crate-type=cdylib").arg("-o").arg(&p);
            p
        }
        BridgeBuildKind::Object => {
            let ct = if abi_surface.has_entry_main {
                "bin"
            } else {
                "lib"
            };
            let p = stage.path().join(format!("{crate_name}.o"));
            cmd.arg(format!("--crate-type={ct}"))
                .arg("--emit=obj")
                .arg("-o")
                .arg(&p);
            p
        }
        BridgeBuildKind::LlvmIr => {
            let ct = if abi_surface.has_entry_main {
                "bin"
            } else {
                "lib"
            };
            let p = stage.path().join(format!("{crate_name}.ll"));
            cmd.arg(format!("--crate-type={ct}"))
                .arg("--emit=llvm-ir")
                .arg("-o")
                .arg(&p);
            p
        }
    };
    cmd.arg(&root_path);

    let output = match cmd.output() {
        Ok(o) => o,
        Err(e) => {
            let mut bag = DiagnosticBag::new(ctx.limits);
            bag.push_boxed(bridge_error(
                "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                format!("failed to invoke `rustc`: {e}"),
                "ensure stable `rustc` is installed and on PATH",
            ));
            return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
        }
    };

    let stderr = String::from_utf8_lossy(&output.stderr);
    let (mut bag, nsl_tokens) = parse_rustc_ndjson(&stderr, Some(stage.path()), ctx.limits);

    if !output.status.success() {
        if !bag.has_errors() {
            bag.push_boxed(bridge_error(
                "E-RUST-COMPILE",
                format!(
                    "rustc exited with {}: {}",
                    output.status.code().unwrap_or(-1),
                    clip_text(stderr.trim(), 512)
                ),
                "inspect rustc diagnostics",
            ));
        }
        return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
    }

    let (extra_link_libs, extra_link_args) = split_native_static_libs(&nsl_tokens);
    let mut artifacts = Vec::new();
    match effective_kind {
        BridgeBuildKind::CheckOnly => {}
        BridgeBuildKind::Executable | BridgeBuildKind::SharedLib => match fs::read(&out_path) {
            Ok(bytes) => artifacts.push(BridgeArtifact::LinkedBinary { bytes }),
            Err(e) => bag.push_boxed(bridge_error(
                "E-RUST-COMPILE",
                format!("failed to read rustc output `{}`: {e}", out_path.display()),
                "verify rustc emitted the requested binary artifact",
            )),
        },
        BridgeBuildKind::StaticLib => match fs::read(&out_path) {
            Ok(bytes) => artifacts.push(BridgeArtifact::StaticArchive {
                name: format!("lib{crate_name}.a"),
                bytes,
            }),
            Err(e) => bag.push_boxed(bridge_error(
                "E-RUST-COMPILE",
                format!(
                    "failed to read rustc staticlib `{}`: {e}",
                    out_path.display()
                ),
                "verify rustc emitted the requested staticlib",
            )),
        },
        BridgeBuildKind::Object => match fs::read(&out_path) {
            Ok(bytes) => artifacts.push(BridgeArtifact::ObjectFile {
                name: format!("{crate_name}.o"),
                bytes,
            }),
            Err(e) => bag.push_boxed(bridge_error(
                "E-RUST-COMPILE",
                format!("failed to read rustc object `{}`: {e}", out_path.display()),
                "verify rustc emitted the requested object file",
            )),
        },
        BridgeBuildKind::LlvmIr => {
            if out_path.is_file() {
                match fs::read_to_string(&out_path) {
                    Ok(ir_text) => artifacts.push(make_llvm_ir_artifact(
                        &ctx.module.module_id,
                        llvm_major,
                        ir_text,
                    )),
                    Err(e) => bag.push_boxed(bridge_error(
                        "E-RUST-COMPILE",
                        format!("failed to read rustc LLVM IR `{}`: {e}", out_path.display()),
                        "verify rustc emitted the requested LLVM IR file",
                    )),
                }
            } else if backend_cfg.is_some() {
                let mut ll_files: Vec<PathBuf> = fs::read_dir(stage.path())
                    .into_iter()
                    .flatten()
                    .filter_map(|e| e.ok().map(|x| x.path()))
                    .filter(|p| p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("ll"))
                    .collect();
                ll_files.sort();
                if ll_files.is_empty() {
                    bag.push_boxed(bridge_error(
                        "E-RUST-COMPILE",
                        format!(
                            "rustc codegen backend emitted no LLVM IR files in `{}`",
                            stage.path().display()
                        ),
                        "verify rustc emitted the requested LLVM IR file",
                    ));
                } else {
                    let single = ll_files.len() == 1;
                    for p in ll_files {
                        match fs::read_to_string(&p) {
                            Ok(ir_text) => {
                                let mod_id = if single {
                                    ctx.module.module_id.clone()
                                } else {
                                    p.file_stem()
                                        .map(|s| s.to_string_lossy().into_owned())
                                        .unwrap_or_else(|| ctx.module.module_id.clone())
                                };
                                artifacts.push(make_llvm_ir_artifact(&mod_id, llvm_major, ir_text));
                            }
                            Err(e) => bag.push_boxed(bridge_error(
                                "E-RUST-COMPILE",
                                format!("failed to read rustc LLVM IR `{}`: {e}", p.display()),
                                "verify rustc emitted the requested LLVM IR file",
                            )),
                        }
                    }
                }
            } else {
                bag.push_boxed(bridge_error(
                    "E-RUST-COMPILE",
                    format!(
                        "failed to read rustc LLVM IR `{}`: file not found",
                        out_path.display()
                    ),
                    "verify rustc emitted the requested LLVM IR file",
                ));
            }
        }
    }

    BridgeCompileOutput {
        module_id: ctx.module.module_id.clone(),
        source_digest,
        interface_digest,
        ssa_modules: Vec::new(),
        artifacts,
        abi_surface,
        extra_link_libs,
        extra_link_args,
        diagnostics: bag,
    }
}

fn clip_text(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_owned()
    } else {
        let head: String = s.chars().take(max_chars).collect();
        format!("{head}...")
    }
}

#[cfg(test)]
mod tests {
    use crate::compiler::{
        LockfileGuard, collect_cargo_artifact, resolve_edition, sanitize_crate_name,
        select_crate_root, shared_lib_ext,
    };
    use crate::diagnostics::CargoArtifactRecord;
    use utiny_bridge_kit::TempDirGuard;
    use utiny_frontend_spi::spi::BridgeBuildKind;

    #[test]
    fn sanitizes_crate_names_and_editions() {
        assert_eq!(sanitize_crate_name("my-app"), "my_app");
        assert_eq!(sanitize_crate_name("123"), "_123");
        assert_eq!(sanitize_crate_name("match"), "match_mod");
        assert_eq!(resolve_edition(None), "2024");
        assert_eq!(resolve_edition(Some("rust2021")), "2021");
        assert_eq!(resolve_edition(Some("2018")), "2018");
        assert_eq!(shared_lib_ext("aarch64-apple-darwin"), "dylib");
        assert_eq!(shared_lib_ext("x86_64-pc-windows-msvc"), "dll");
        assert_eq!(shared_lib_ext("x86_64-unknown-linux-gnu"), "so");
    }

    #[test]
    fn selects_expected_crate_roots() {
        let files = vec!["src/lib.rs".to_owned(), "src/main.rs".to_owned()];
        assert_eq!(select_crate_root(&files, false), Some("src/main.rs"));
        assert_eq!(select_crate_root(&files, true), Some("src/lib.rs"));
    }

    #[test]
    fn p1_6_collect_cargo_artifact_rejects_missing_and_ambiguous() {
        let dir = TempDirGuard::new("rust-p1-6-test").unwrap();
        let make = |name: &str| {
            let p = dir.join(name);
            std::fs::write(&p, b"bin").unwrap();
            p.to_string_lossy().into_owned()
        };
        let bin_a = make("bin_a");
        let bin_b = make("bin_b");
        let my1 = make("my_app_1");
        let my2 = make("my_app_2");
        let recs = vec![
            CargoArtifactRecord {
                target_name: "bin_a".to_owned(),
                crate_types: vec!["bin".to_owned()],
                target_kinds: vec!["bin".to_owned()],
                executable: Some(bin_a.clone()),
                filenames: vec![bin_a],
            },
            CargoArtifactRecord {
                target_name: "bin_b".to_owned(),
                crate_types: vec!["bin".to_owned()],
                target_kinds: vec!["bin".to_owned()],
                executable: Some(bin_b.clone()),
                filenames: vec![bin_b],
            },
        ];
        let missing =
            collect_cargo_artifact(BridgeBuildKind::Executable, "my-app", None, 23, &recs);
        assert!(
            missing.is_ok() && missing.as_ref().unwrap().is_none(),
            "unmatched multi-bin must return Ok(None) (not silently pick bin_b): {missing:?}"
        );
        let hyphen_match = collect_cargo_artifact(
            BridgeBuildKind::Executable,
            "root",
            Some("my-app"),
            23,
            &[CargoArtifactRecord {
                target_name: "my_app".to_owned(),
                crate_types: vec!["bin".to_owned()],
                target_kinds: vec!["bin".to_owned()],
                executable: Some(my1.clone()),
                filenames: vec![my1.clone()],
            }],
        );
        assert!(
            hyphen_match.unwrap().is_some(),
            "my-app pkg must match my_app target"
        );
        let dup_recs = vec![
            CargoArtifactRecord {
                target_name: "my_app".to_owned(),
                crate_types: vec!["bin".to_owned()],
                target_kinds: vec!["bin".to_owned()],
                executable: Some(my1.clone()),
                filenames: vec![my1],
            },
            CargoArtifactRecord {
                target_name: "my-app".to_owned(),
                crate_types: vec!["bin".to_owned()],
                target_kinds: vec!["bin".to_owned()],
                executable: Some(my2.clone()),
                filenames: vec![my2],
            },
        ];
        let dup =
            collect_cargo_artifact(BridgeBuildKind::Executable, "my-app", None, 23, &dup_recs);
        assert!(
            dup.is_err(),
            "duplicate matching artifacts must error: {dup:?}"
        );
    }

    #[test]
    fn p1_6_lockfile_guard_eliminates_has_lockfile_toctou() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, mpsc};
        use std::time::Duration;

        let dir = TempDirGuard::new("rust-lock-toctou").unwrap();
        let root = dir.path().to_path_buf();
        let lock_path = root.join("Cargo.lock");

        // Case 1: absent lockfile -> guard1 acquires, writes transient Cargo.lock,
        // thread 2 starts acquire and MUST block until guard1 drops, then see has_lockfile() == false.
        let guard1 = LockfileGuard::acquire(&root, std::slice::from_ref(&lock_path));
        assert!(!guard1.has_lockfile());
        std::fs::write(&lock_path, b"transient").unwrap();

        let (started_tx, started_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let guard1_dropped = Arc::new(AtomicBool::new(false));
        let guard1_dropped_t2 = Arc::clone(&guard1_dropped);
        let root_t2 = root.clone();
        let lock_t2 = lock_path.clone();

        let t2 = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let guard2 = LockfileGuard::acquire(&root_t2, &[lock_t2]);
            let saw_after_drop = guard1_dropped_t2.load(Ordering::SeqCst);
            let saw_has_lockfile = guard2.has_lockfile();
            drop(guard2);
            done_tx.send((saw_after_drop, saw_has_lockfile)).unwrap();
        });

        started_rx.recv().unwrap();
        std::thread::sleep(Duration::from_millis(40));
        assert!(
            done_rx.try_recv().is_err(),
            "thread 2 must block until guard1 drops"
        );
        guard1_dropped.store(true, Ordering::SeqCst);
        drop(guard1);

        let (saw_after_drop, saw_has_lockfile) =
            done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        t2.join().unwrap();
        assert!(saw_after_drop, "thread 2 must acquire after guard1 drops");
        assert!(
            !saw_has_lockfile,
            "thread 2 must observe has_lockfile() == false after guard1 removes transient Cargo.lock"
        );
        assert!(
            !lock_path.exists(),
            "Cargo.lock must remain absent after thread 2 drops"
        );

        // Case 2: pre-existing lockfile -> has_lockfile() == true and Drop preserves Cargo.lock.
        std::fs::write(&lock_path, b"existing-lock").unwrap();
        let guard_existing = LockfileGuard::acquire(&root, std::slice::from_ref(&lock_path));
        assert!(guard_existing.has_lockfile());
        drop(guard_existing);
        assert_eq!(std::fs::read(&lock_path).unwrap(), b"existing-lock");
    }

    fn rust_ws(
        root_dir: Option<String>,
        discovery: utiny_base::workspace_model::DiscoveryMode,
        mod_id: &str,
        mod_dir: Option<&str>,
        files: Vec<(&str, &str)>,
    ) -> utiny_base::workspace_model::WorkspaceSnapshot {
        let mut cap_files = Vec::new();
        let mut rels = Vec::new();
        for (path, src) in files {
            rels.push(path.to_owned());
            cap_files.push(utiny_base::source::CapturedFile {
                logical_path: path.to_owned(),
                bytes: src.as_bytes().to_vec(),
                digest: utiny_base::source::digest_bytes(src.as_bytes()),
            });
        }
        let snapshot =
            utiny_base::source::Snapshot::from_files("rust2024", "native", cap_files).unwrap();
        utiny_base::workspace_model::WorkspaceSnapshot {
            snapshot,
            discovery,
            module_path: None,
            modules: vec![utiny_base::workspace_model::ModuleSnapshot {
                module_id: mod_id.to_owned(),
                language_profile: "rust2024".to_owned(),
                dir: mod_dir.map(ToOwned::to_owned),
                files: rels,
                include_dirs: Vec::new(),
                defines: Default::default(),
            }],
            headers: Vec::new(),
            include_dirs: Vec::new(),
            defines: Default::default(),
            stdlib: true,
            entry_module: Some(mod_id.to_owned()),
            forced_includes: Vec::new(),
            language_standard: Some("2024".to_owned()),
            freestanding: false,
            unsigned_char: false,
            short_wchar: false,
            undefs: Vec::new(),
            codegen_flags: Vec::new(),
            root_dir,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn rust_ctx<'a>(
        ws: &'a utiny_base::workspace_model::WorkspaceSnapshot,
        kind: BridgeBuildKind,
        is_mixed: bool,
        opt_level: u8,
        debug: bool,
        pic: bool,
        target_triple: &'a str,
        deps: &'a std::collections::BTreeMap<String, String>,
    ) -> utiny_frontend_spi::spi::BridgeCompileContext<'a> {
        utiny_frontend_spi::spi::BridgeCompileContext {
            workspace: ws,
            module: &ws.modules[0],
            target_triple,
            sysroot: None,
            freestanding: false,
            opt_level,
            debug,
            pic,
            lto: false,
            build_kind: kind,
            link_dirs: &[],
            link_libs: &[],
            sanitizers: &[],
            snapshot_id: &ws.snapshot.id,
            dep_interfaces: deps,
            shared_state: None,
            is_mixed,
            limits: utiny_base::diagnostic::DiagnosticLimits::default(),
        }
    }

    #[test]
    fn test_v2_w7_cov_rust_helpers_and_collect_artifacts() {
        use crate::compiler::{clip_text, parse_cargo_manifest_info, strip_toml_comment};
        use utiny_frontend_spi::spi::BridgeArtifact;

        assert_eq!(
            strip_toml_comment(r##"name = "a\"#b" # trailing"##),
            r##"name = "a\"#b" "##
        );
        assert_eq!(strip_toml_comment("k = 'a#b' # c"), "k = 'a#b' ");
        assert_eq!(clip_text("abcdef", 10), "abcdef");
        assert_eq!(clip_text("abcdef", 3), "abc...");
        assert_eq!(
            select_crate_root(&["pkg/src/main.rs".to_owned()], false),
            Some("pkg/src/main.rs")
        );
        assert_eq!(
            select_crate_root(&["custom.rs".to_owned()], true),
            Some("custom.rs")
        );
        assert_eq!(select_crate_root(&["README.md".to_owned()], true), None);

        let dir = TempDirGuard::new("rust-w7c-helpers").unwrap();
        let missing_info = parse_cargo_manifest_info(&dir.join("missing/Cargo.toml"));
        assert!(missing_info.package_name.is_none());
        assert!(!missing_info.has_lib_target);

        let manifest = dir.join("Cargo.toml");
        std::fs::write(
            &manifest,
            "# comment\n\n[package]\nname = 'my-lib'\n\n[lib]\n",
        )
        .unwrap();
        let info = parse_cargo_manifest_info(&manifest);
        assert_eq!(info.package_name.as_deref(), Some("my-lib"));
        assert!(info.has_lib_target);

        let make = |name: &str, data: &[u8]| {
            let p = dir.join(name);
            std::fs::write(&p, data).unwrap();
            p.to_string_lossy().into_owned()
        };
        let a_path = make("libmy_lib.a", b"arch");
        let so_path = make("libmy_lib.so", b"so");
        let o_path = make("my_lib.o", b"obj");
        let ll_path = make("my_lib.ll", b"define i32 @f() { ret i32 0 }\n");

        assert!(
            collect_cargo_artifact(BridgeBuildKind::CheckOnly, "my-lib", None, 18, &[])
                .unwrap()
                .is_none()
        );
        assert!(
            collect_cargo_artifact(BridgeBuildKind::StaticLib, "my-lib", None, 18, &[])
                .unwrap()
                .is_none()
        );
        assert!(
            collect_cargo_artifact(BridgeBuildKind::SharedLib, "my-lib", None, 18, &[])
                .unwrap()
                .is_none()
        );
        assert!(
            collect_cargo_artifact(BridgeBuildKind::Object, "my-lib", None, 18, &[])
                .unwrap()
                .is_none()
        );
        assert!(
            collect_cargo_artifact(BridgeBuildKind::LlvmIr, "my-lib", None, 18, &[])
                .unwrap()
                .is_none()
        );

        let rec = |ct: &str, f: String| CargoArtifactRecord {
            target_name: "my_lib".to_owned(),
            crate_types: vec![ct.to_owned()],
            target_kinds: vec![ct.to_owned()],
            executable: None,
            filenames: vec![f],
        };
        assert!(matches!(
            collect_cargo_artifact(
                BridgeBuildKind::StaticLib,
                "my-lib",
                None,
                18,
                &[rec("staticlib", a_path)]
            )
            .unwrap(),
            Some(BridgeArtifact::StaticArchive { .. })
        ));
        assert!(matches!(
            collect_cargo_artifact(
                BridgeBuildKind::SharedLib,
                "my-lib",
                None,
                18,
                &[rec("cdylib", so_path)]
            )
            .unwrap(),
            Some(BridgeArtifact::LinkedBinary { .. })
        ));
        assert!(matches!(
            collect_cargo_artifact(
                BridgeBuildKind::Object,
                "my-lib",
                None,
                18,
                &[rec("lib", o_path)]
            )
            .unwrap(),
            Some(BridgeArtifact::ObjectFile { .. })
        ));
        assert!(matches!(
            collect_cargo_artifact(
                BridgeBuildKind::LlvmIr,
                "my-lib",
                None,
                18,
                &[rec("lib", ll_path)]
            )
            .unwrap(),
            Some(BridgeArtifact::Llvm18Ir { .. })
        ));
        // Unreadable file paths return Err cleanly.
        assert!(
            collect_cargo_artifact(
                BridgeBuildKind::Executable,
                "my-lib",
                None,
                18,
                &[CargoArtifactRecord {
                    target_name: "my_lib".to_owned(),
                    crate_types: vec!["bin".to_owned()],
                    target_kinds: vec!["bin".to_owned()],
                    executable: Some(dir.join("no-such-bin").to_string_lossy().into_owned()),
                    filenames: vec![],
                }]
            )
            .is_err()
        );
        assert!(
            collect_cargo_artifact(
                BridgeBuildKind::LlvmIr,
                "my-lib",
                None,
                18,
                &[rec(
                    "lib",
                    dir.join("no-such.ll").to_string_lossy().into_owned()
                )]
            )
            .is_err()
        );
    }

    #[test]
    fn test_v2_w7_cov_rust_rustc_and_cargo_all_emit_kinds() {
        use crate::compiler::compile_rust_bridge;
        use utiny_base::workspace_model::DiscoveryMode;

        let deps = std::collections::BTreeMap::new();
        let host = crate::compiler::host_rustc_info()
            .expect("host rustc info")
            .host_triple
            .clone();

        // 1. Standalone rustc: SharedLib (pic + debug), Object, LlvmIr, empty module, invalid path, compile error.
        let ws_lib = rust_ws(
            None,
            DiscoveryMode::Explicit,
            "w7c_lib",
            None,
            vec![(
                "src/lib.rs",
                "#[unsafe(no_mangle)] pub extern \"C\" fn w7c_add(a: i32, b: i32) -> i32 { a + b }\n",
            )],
        );
        for (kind, debug, pic) in [
            (BridgeBuildKind::SharedLib, true, true),
            (BridgeBuildKind::Object, false, false),
            (BridgeBuildKind::LlvmIr, false, false),
            (BridgeBuildKind::StaticLib, false, true),
        ] {
            let out =
                compile_rust_bridge(&rust_ctx(&ws_lib, kind, false, 0, debug, pic, &host, &deps));
            assert!(
                !out.diagnostics.has_errors() && out.artifacts.len() == 1,
                "rustc {kind:?} failed: {:?}",
                out.diagnostics.items()
            );
        }

        let ws_empty = rust_ws(
            None,
            DiscoveryMode::Explicit,
            "empty_rs",
            None,
            vec![("README.txt", "no rust here")],
        );
        let err_empty = compile_rust_bridge(&rust_ctx(
            &ws_empty,
            BridgeBuildKind::CheckOnly,
            false,
            0,
            false,
            false,
            &host,
            &deps,
        ));
        assert!(
            err_empty
                .diagnostics
                .items()
                .iter()
                .any(|d| d.code == "E-RUST-COMPILE")
        );

        let ws_bad_path = rust_ws(
            None,
            DiscoveryMode::Explicit,
            "bad_path",
            None,
            vec![("../escape.rs", "fn main() {}")],
        );
        let err_path = compile_rust_bridge(&rust_ctx(
            &ws_bad_path,
            BridgeBuildKind::CheckOnly,
            false,
            0,
            false,
            false,
            &host,
            &deps,
        ));
        assert!(err_path.diagnostics.has_errors());

        let ws_err = rust_ws(
            None,
            DiscoveryMode::Explicit,
            "bad_rs",
            None,
            vec![("src/lib.rs", "pub fn broken() -> i32 { \"nope\" }\n")],
        );
        let err_compile = compile_rust_bridge(&rust_ctx(
            &ws_err,
            BridgeBuildKind::Object,
            false,
            0,
            false,
            false,
            &host,
            &deps,
        ));
        assert!(err_compile.diagnostics.has_errors());

        // 2. Cargo member package: Executable (mixed->StaticLib), SharedLib, Object, LlvmIr, missing bin.
        let dir = TempDirGuard::new("rust-w7c-cargo").unwrap();
        let member = dir.join("m_lib");
        std::fs::create_dir_all(member.join("src")).unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[workspace]\nmembers = [\"m_lib\"]\nresolver = \"2\"\n",
        )
        .unwrap();
        std::fs::write(member.join("build.rs"), "fn main() {}\n").unwrap();
        std::fs::write(
            member.join("Cargo.toml"),
            "[package]\nname = \"m_lib\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .unwrap();
        let lib_src = "#[unsafe(no_mangle)] pub extern \"C\" fn m_lib_val() -> i32 { 42 }\n";
        std::fs::write(member.join("src/lib.rs"), lib_src).unwrap();
        let ws_cargo = rust_ws(
            Some(dir.path().to_string_lossy().into_owned()),
            DiscoveryMode::CargoToml,
            "m_lib",
            Some("m_lib"),
            vec![("m_lib/src/lib.rs", lib_src)],
        );
        for (kind, mixed, opt, pic) in [
            (BridgeBuildKind::StaticLib, true, 2, true),
            (BridgeBuildKind::SharedLib, false, 0, false),
            (BridgeBuildKind::Object, false, 0, false),
            (BridgeBuildKind::LlvmIr, false, 0, false),
            (BridgeBuildKind::CheckOnly, false, 0, false),
        ] {
            let out = compile_rust_bridge(&rust_ctx(
                &ws_cargo, kind, mixed, opt, false, pic, &host, &deps,
            ));
            assert!(
                !out.diagnostics.has_errors(),
                "cargo {kind:?} failed: {:?}",
                out.diagnostics.items()
            );
            if kind != BridgeBuildKind::CheckOnly {
                assert_eq!(out.artifacts.len(), 1, "cargo {kind:?} artifact count");
            }
        }
        // Library-only Cargo package asked for Executable produces E-RUST-COMPILE.
        let no_bin = compile_rust_bridge(&rust_ctx(
            &ws_cargo,
            BridgeBuildKind::Executable,
            false,
            0,
            false,
            false,
            &host,
            &deps,
        ));
        assert!(
            no_bin
                .diagnostics
                .items()
                .iter()
                .any(|d| d.code == "E-RUST-COMPILE")
        );

        // Mixed module with main() rejected with E-ABI-MIXED-UNSUPPORTED.
        let ws_main = rust_ws(
            None,
            DiscoveryMode::Explicit,
            "m_main",
            None,
            vec![("src/main.rs", "fn main() {}\n")],
        );
        let mixed_main = compile_rust_bridge(&rust_ctx(
            &ws_main,
            BridgeBuildKind::Executable,
            true,
            0,
            false,
            false,
            &host,
            &deps,
        ));
        assert!(
            mixed_main
                .diagnostics
                .items()
                .iter()
                .any(|d| d.code == "E-ABI-MIXED-UNSUPPORTED")
        );
    }
}

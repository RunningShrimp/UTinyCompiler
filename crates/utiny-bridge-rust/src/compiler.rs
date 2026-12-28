//! Thin stable `rustc` / `cargo` upstream bridge compiler (`CompilationMode::NativeBridge`).

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};

use utiny_base::diagnostic::Diagnostic;
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::hash::Sha256Builder;
use utiny_base::source::digest_bytes;
use utiny_base::workspace_model::{DiscoveryMode, validate_logical_path};
use utiny_frontend_spi::spi::{
    BridgeAbiSurface, BridgeArtifact, BridgeBuildKind, BridgeCompileContext, BridgeCompileOutput,
};

use crate::abi::extract_abi_surface;
use crate::diagnostics::{
    CargoArtifactRecord, parse_cargo_ndjson, parse_rustc_ndjson, split_native_static_libs,
};

static STAGE_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone)]
struct HostRustcInfo {
    host_triple: String,
    llvm_major: u32,
}

static HOST_RUSTC_INFO: OnceLock<Option<HostRustcInfo>> = OnceLock::new();
static ACTIVE_LOCKFILE_ROOTS: OnceLock<(Mutex<BTreeSet<PathBuf>>, Condvar)> = OnceLock::new();

struct StageDir(PathBuf);

impl StageDir {
    fn new(tag: &str) -> std::io::Result<Self> {
        let dir = env::temp_dir().join(format!(
            "utiny-bridge-rust-{tag}-{}-{}",
            std::process::id(),
            STAGE_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir)?;
        let canonical = fs::canonicalize(&dir)?;
        Ok(Self(canonical))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for StageDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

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
    let mut cmd = Command::new(program);
    cmd.env_clear()
        .env("LC_ALL", "C")
        .env("TZ", "UTC")
        .env("CARGO_TERM_COLOR", "never")
        .env("SOURCE_DATE_EPOCH", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for key in ["PATH", "RUSTUP_HOME", "CARGO_HOME", "HOME", "TMPDIR"] {
        if let Some(val) = env::var_os(key).filter(|v| !v.is_empty()) {
            cmd.env(key, val);
        }
    }
    if env::var_os("PATH").filter(|v| !v.is_empty()).is_none() {
        cmd.env("PATH", "/usr/local/bin:/usr/bin:/bin");
    }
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

fn host_rustc_info() -> Option<&'static HostRustcInfo> {
    HOST_RUSTC_INFO
        .get_or_init(|| {
            let out = sanitized_command("rustc").args(["-vV"]).output().ok()?;
            if !out.status.success() {
                return None;
            }
            let text = String::from_utf8_lossy(&out.stdout);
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
) -> (String, String) {
    let file_set: BTreeSet<&str> = ctx.module.files.iter().map(String::as_str).collect();
    let mut sh = Sha256Builder::new();
    sh.field("utiny.bridge.rust.src.v1");
    sh.field(edition);
    sh.field(ctx.target_triple);
    sh.field(&ctx.opt_level.to_string());
    sh.field(if ctx.debug { "dbg" } else { "nodbg" });
    sh.field(if ctx.pic { "pic" } else { "nopic" });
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
    ih.field("utiny.bridge.rust.iface.v1");
    ih.field(&abi.module_id);
    ih.field(if abi.has_entry_main { "main" } else { "nomain" });
    for f in &abi.exports {
        ih.field("exp");
        ih.field(&f.symbol);
        ih.field(if f.is_weak { "weak" } else { "strong" });
        for p in &f.params {
            ih.field(&p.key);
        }
        ih.field(f.ret.as_ref().map_or("void", |r| r.key.as_str()));
    }
    for f in &abi.imports {
        ih.field("imp");
        ih.field(&f.symbol);
        for p in &f.params {
            ih.field(&p.key);
        }
        ih.field(f.ret.as_ref().map_or("void", |r| r.key.as_str()));
    }
    let interface_digest = ih.finish_prefixed();
    (source_digest, interface_digest)
}

fn empty_output(
    ctx: &BridgeCompileContext<'_>,
    source_digest: String,
    interface_digest: String,
    abi_surface: BridgeAbiSurface,
    diagnostics: DiagnosticBag,
) -> BridgeCompileOutput {
    BridgeCompileOutput {
        module_id: ctx.module.module_id.clone(),
        source_digest,
        interface_digest,
        ssa_modules: Vec::new(),
        artifacts: Vec::new(),
        abi_surface,
        extra_link_libs: Vec::new(),
        extra_link_args: Vec::new(),
        diagnostics,
    }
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

fn bridge_error(code: &str, msg: impl Into<String>, help: impl Into<String>) -> Box<Diagnostic> {
    let mut diag = Diagnostic::project_config(code, msg, help);
    diag.category = "compiler_limitation".to_owned();
    diag.stage = "compile".to_owned();
    diag
}

fn make_llvm_ir_artifact(module_id: &str, llvm_major: u32, ir_text: String) -> BridgeArtifact {
    if llvm_major == 18 {
        BridgeArtifact::Llvm18Ir {
            module_id: module_id.to_owned(),
            ir_text,
        }
    } else {
        BridgeArtifact::ForeignLlvmIr {
            module_id: module_id.to_owned(),
            llvm_major,
            ir_text,
        }
    }
}

/// Compiles a single Rust module via `cargo` (Cargo.toml roots) or `rustc` (standalone staging).
pub fn compile_rust_bridge(ctx: &BridgeCompileContext<'_>) -> BridgeCompileOutput {
    let edition = resolve_edition(ctx.workspace.language_standard.as_deref());
    let abi_surface = extract_abi_surface(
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
    let (source_digest, interface_digest) = compute_digests(ctx, edition, &abi_surface, cargo_refs);

    let host_info = host_rustc_info();
    let llvm_major = host_info.map_or(0, |i| i.llvm_major);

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
        && host_info.map(|i| i.host_triple.as_str()) != Some(ctx.target_triple);

    if let Some((ws_root, manifest_path)) = cargo_manifest {
        return compile_via_cargo(
            ctx,
            &ws_root,
            &manifest_path,
            pass_target,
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
    llvm_major: u32,
    source_digest: String,
    interface_digest: String,
    abi_surface: BridgeAbiSurface,
) -> BridgeCompileOutput {
    let stage = match StageDir::new("cargo") {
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
    let mut cmd = sanitized_command("cargo");
    let effective_kind = if ctx.is_mixed && ctx.build_kind != BridgeBuildKind::CheckOnly {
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
            if pass_target {
                cmd.args(["--target", ctx.target_triple]);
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
            if pass_target {
                cmd.args(["--target", ctx.target_triple]);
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
            if pass_target {
                cmd.args(["--target", ctx.target_triple]);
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
            if pass_target {
                cmd.args(["--target", ctx.target_triple]);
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
            if pass_target {
                cmd.args(["--target", ctx.target_triple]);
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
            if pass_target {
                cmd.args(["--target", ctx.target_triple]);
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
            let Some(path) =
                pick_path(&|r| r.filenames.iter().find(|f| f.ends_with(".o")).cloned())?
            else {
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
            let Some(path) =
                pick_path(&|r| r.filenames.iter().find(|f| f.ends_with(".ll")).cloned())?
            else {
                return Ok(None);
            };
            let ir_text = fs::read_to_string(&path)
                .map_err(|e| format!("failed to read cargo LLVM IR `{path}`: {e}"))?;
            Ok(Some(make_llvm_ir_artifact(module_id, llvm_major, ir_text)))
        }
    }
}

fn compile_via_rustc(
    ctx: &BridgeCompileContext<'_>,
    edition: &str,
    pass_target: bool,
    llvm_major: u32,
    source_digest: String,
    interface_digest: String,
    abi_surface: BridgeAbiSurface,
) -> BridgeCompileOutput {
    let stage = match StageDir::new("rustc") {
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
    let effective_kind = if ctx.is_mixed && ctx.build_kind != BridgeBuildKind::CheckOnly {
        BridgeBuildKind::StaticLib
    } else {
        ctx.build_kind
    };

    let mut cmd = sanitized_command("rustc");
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
        BridgeBuildKind::LlvmIr => match fs::read_to_string(&out_path) {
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
        },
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
        let dir = TempDirGuard(
            std::env::temp_dir().join(format!("utiny-bridge-p1-6-test-{}", std::process::id())),
        );
        let _ = std::fs::remove_dir_all(&dir.0);
        std::fs::create_dir_all(&dir.0).unwrap();
        let make = |name: &str| {
            let p = dir.0.join(name);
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

    struct TempDirGuard(std::path::PathBuf);

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn p1_6_lockfile_guard_eliminates_has_lockfile_toctou() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, mpsc};
        use std::time::Duration;

        let dir = TempDirGuard(
            std::env::temp_dir().join(format!("utiny-bridge-lock-toctou-{}", std::process::id())),
        );
        let _ = std::fs::remove_dir_all(&dir.0);
        std::fs::create_dir_all(&dir.0).unwrap();
        let root = dir.0.clone();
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
}

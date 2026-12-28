//! Thin stable `rustc` / `cargo` upstream bridge compiler (`CompilationMode::NativeBridge`).

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_base::diagnostic::Diagnostic;
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::hash::Sha256Builder;
use utiny_base::workspace_model::DiscoveryMode;
use utiny_frontend_spi::spi::{
    BridgeAbiSurface, BridgeArtifact, BridgeBuildKind, BridgeCompileContext, BridgeCompileOutput,
};

use crate::abi::extract_abi_surface;
use crate::diagnostics::{
    CargoArtifactRecord, parse_cargo_ndjson, parse_rustc_ndjson, split_native_static_libs,
};

static STAGE_SEQ: AtomicU64 = AtomicU64::new(1);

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
        Ok(Self(dir))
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

fn host_rustc_triple() -> Option<String> {
    let out = sanitized_command("rustc").args(["-vV"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if let Some(triple) = line.strip_prefix("host:") {
            let trimmed = triple.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

fn compute_digests(
    ctx: &BridgeCompileContext<'_>,
    edition: &str,
    abi: &BridgeAbiSurface,
) -> (String, String) {
    let file_set: BTreeSet<&str> = ctx.module.files.iter().map(String::as_str).collect();
    let mut sh = Sha256Builder::new();
    sh.field("utiny.bridge.rust.src.v1");
    sh.field(edition);
    sh.field(ctx.target_triple);
    sh.field(&ctx.opt_level.to_string());
    sh.field(if ctx.debug { "dbg" } else { "nodbg" });
    sh.field(if ctx.pic { "pic" } else { "nopic" });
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

/// Compiles a single Rust module via `cargo` (Cargo.toml roots) or `rustc` (standalone staging).
pub fn compile_rust_bridge(ctx: &BridgeCompileContext<'_>) -> BridgeCompileOutput {
    let edition = resolve_edition(ctx.workspace.language_standard.as_deref());
    let abi_surface = extract_abi_surface(
        &ctx.module.module_id,
        &ctx.module.language_profile,
        &ctx.workspace.snapshot,
        &ctx.module.files,
    );
    let (source_digest, interface_digest) = compute_digests(ctx, edition, &abi_surface);

    if ctx.lto && ctx.is_mixed {
        let mut bag = DiagnosticBag::new(ctx.limits);
        bag.push_boxed(bridge_error(
            "E-NATIVE-TOOLCHAIN-FAILED",
            "cross-language --lto is unsupported when mixing stable rustc (newer bundled LLVM) with UTiny SSA v3 / Clang LLVM 18 IR",
            "build without --lto so Rust links via staticlib archive at the native ABI boundary",
        ));
        return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
    }

    let host_triple = host_rustc_triple();
    let pass_target =
        !ctx.target_triple.is_empty() && host_triple.as_deref() != Some(ctx.target_triple);

    if let Some((ws_root, manifest_path)) = locate_cargo_manifest(ctx) {
        return compile_via_cargo(
            ctx,
            &ws_root,
            &manifest_path,
            pass_target,
            source_digest,
            interface_digest,
            abi_surface,
        );
    }

    compile_via_rustc(
        ctx,
        edition,
        pass_target,
        source_digest,
        interface_digest,
        abi_surface,
    )
}

#[allow(clippy::too_many_arguments)]
fn compile_via_cargo(
    ctx: &BridgeCompileContext<'_>,
    ws_root: &Path,
    manifest_path: &Path,
    pass_target: bool,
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
            if ctx.opt_level >= 2 {
                cmd.arg("--release");
            }
            if pass_target {
                cmd.args(["--target", ctx.target_triple]);
            }
        }
        BridgeBuildKind::Executable => {
            cmd.args(["build", "--message-format=json", "--manifest-path"]);
            cmd.arg(manifest_path);
            cmd.arg("--target-dir").arg(&target_dir);
            if ctx.opt_level >= 2 {
                cmd.arg("--release");
            }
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
            if ctx.opt_level >= 2 {
                cmd.arg("--release");
            }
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
            if ctx.opt_level >= 2 {
                cmd.arg("--release");
            }
            if pass_target {
                cmd.args(["--target", ctx.target_triple]);
            }
        }
        BridgeBuildKind::Object => {
            cmd.args(["rustc", "--lib", "--message-format=json", "--manifest-path"]);
            cmd.arg(manifest_path);
            cmd.arg("--target-dir").arg(&target_dir);
            if ctx.opt_level >= 2 {
                cmd.arg("--release");
            }
            if pass_target {
                cmd.args(["--target", ctx.target_triple]);
            }
            cmd.args(["--", "--emit=obj"]);
        }
        BridgeBuildKind::LlvmIr => {
            cmd.args(["rustc", "--lib", "--message-format=json", "--manifest-path"]);
            cmd.arg(manifest_path);
            cmd.arg("--target-dir").arg(&target_dir);
            if ctx.opt_level >= 2 {
                cmd.arg("--release");
            }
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
        match collect_cargo_artifact(effective_kind, &ctx.module.module_id, &records) {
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
    records: &[CargoArtifactRecord],
) -> Result<Option<BridgeArtifact>, String> {
    let pick_path = |pred: &dyn Fn(&CargoArtifactRecord) -> Option<String>| -> Option<String> {
        records
            .iter()
            .filter(|r| r.target_name == module_id)
            .find_map(pred)
            .or_else(|| records.iter().rev().find_map(pred))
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
            }) else {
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
            }) else {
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
                        .find(|f| f.ends_with(".so") || f.ends_with(".dylib"))
                        .cloned()
                } else {
                    None
                }
            }) else {
                return Ok(None);
            };
            let bytes = fs::read(&path)
                .map_err(|e| format!("failed to read cargo cdylib `{path}`: {e}"))?;
            Ok(Some(BridgeArtifact::LinkedBinary { bytes }))
        }
        BridgeBuildKind::Object => {
            let Some(path) =
                pick_path(&|r| r.filenames.iter().find(|f| f.ends_with(".o")).cloned())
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
                pick_path(&|r| r.filenames.iter().find(|f| f.ends_with(".ll")).cloned())
            else {
                return Ok(None);
            };
            let ir_text = fs::read_to_string(&path)
                .map_err(|e| format!("failed to read cargo LLVM IR `{path}`: {e}"))?;
            Ok(Some(BridgeArtifact::Llvm18Ir {
                module_id: module_id.to_owned(),
                ir_text,
            }))
        }
    }
}

fn compile_via_rustc(
    ctx: &BridgeCompileContext<'_>,
    edition: &str,
    pass_target: bool,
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

    let prefer_lib = ctx.is_mixed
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
            let ct = if abi_surface.has_entry_main && !ctx.is_mixed {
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
            let p = stage.path().join(format!("lib{crate_name}.so"));
            cmd.arg("--crate-type=cdylib").arg("-o").arg(&p);
            p
        }
        BridgeBuildKind::Object => {
            let p = stage.path().join(format!("{crate_name}.o"));
            cmd.arg("--crate-type=lib")
                .arg("--emit=obj")
                .arg("-o")
                .arg(&p);
            p
        }
        BridgeBuildKind::LlvmIr => {
            let p = stage.path().join(format!("{crate_name}.ll"));
            cmd.arg("--crate-type=lib")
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
            Ok(ir_text) => artifacts.push(BridgeArtifact::Llvm18Ir {
                module_id: ctx.module.module_id.clone(),
                ir_text,
            }),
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
    use crate::compiler::{resolve_edition, sanitize_crate_name, select_crate_root};

    #[test]
    fn sanitizes_crate_names_and_editions() {
        assert_eq!(sanitize_crate_name("my-app"), "my_app");
        assert_eq!(sanitize_crate_name("123"), "_123");
        assert_eq!(sanitize_crate_name("match"), "match_mod");
        assert_eq!(resolve_edition(None), "2024");
        assert_eq!(resolve_edition(Some("rust2021")), "2021");
        assert_eq!(resolve_edition(Some("2018")), "2018");
    }

    #[test]
    fn selects_expected_crate_roots() {
        let files = vec!["src/lib.rs".to_owned(), "src/main.rs".to_owned()];
        assert_eq!(select_crate_root(&files, false), Some("src/main.rs"));
        assert_eq!(select_crate_root(&files, true), Some("src/lib.rs"));
    }
}

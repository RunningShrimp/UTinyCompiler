//! Thin host `clang++` upstream bridge compiler (`CompilationMode::NativeBridge`).

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_base::diagnostic::Diagnostic;
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::hash::Sha256Builder;
use utiny_base::workspace_model::validate_logical_path;
use utiny_frontend_spi::spi::{
    BridgeAbiSurface, BridgeArtifact, BridgeBuildKind, BridgeCompileContext, BridgeCompileOutput,
};

use crate::abi::extract_abi_surface_and_checks;
use crate::diagnostics::parse_clangxx_diagnostics;

static STAGE_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone)]
struct HostClangxxInfo {
    program: PathBuf,
    llvm_major: u32,
}

static HOST_CLANGXX_INFO: OnceLock<Option<HostClangxxInfo>> = OnceLock::new();

struct StageDir {
    raw: PathBuf,
    canonical: PathBuf,
}

impl StageDir {
    fn new(tag: &str) -> std::io::Result<Self> {
        let dir = env::temp_dir().join(format!(
            "utiny-bridge-cpp-{tag}-{}-{}",
            std::process::id(),
            STAGE_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir)?;
        let canonical = fs::canonicalize(&dir)?;
        Ok(Self {
            raw: dir,
            canonical,
        })
    }

    fn path(&self) -> &Path {
        &self.canonical
    }
}

impl Drop for StageDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.canonical);
    }
}

fn sanitized_command(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.env_clear()
        .env("LC_ALL", "C")
        .env("TZ", "UTC")
        .env("SOURCE_DATE_EPOCH", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for key in ["PATH", "HOME", "TMPDIR"] {
        if let Some(val) = env::var_os(key).filter(|v| !v.is_empty()) {
            cmd.env(key, val);
        }
    }
    if env::var_os("PATH").filter(|v| !v.is_empty()).is_none() {
        cmd.env("PATH", "/usr/local/bin:/usr/bin:/bin");
    }
    cmd
}

fn parse_clang_major(version_text: &str) -> u32 {
    if let Some(idx) = version_text.find("version ") {
        let rest = &version_text[idx + "version ".len()..];
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if let Ok(maj) = digits.parse::<u32>() {
            return maj;
        }
    }
    0
}

fn probe_clangxx(candidate: &Path) -> Option<HostClangxxInfo> {
    let out = sanitized_command(candidate)
        .arg("--version")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if !text.to_ascii_lowercase().contains("clang") {
        return None;
    }
    let llvm_major = parse_clang_major(&text);
    if llvm_major == 0 {
        return None;
    }
    Some(HostClangxxInfo {
        program: candidate.to_path_buf(),
        llvm_major,
    })
}

fn discover_host_clangxx() -> Option<HostClangxxInfo> {
    if let Some(explicit) = env::var_os("UTINY_CXX").filter(|v| !v.is_empty()) {
        return probe_clangxx(Path::new(&explicit));
    }
    HOST_CLANGXX_INFO
        .get_or_init(|| {
            for name in ["clang++-18", "clang++"] {
                if let Some(info) = probe_clangxx(Path::new(name)) {
                    return Some(info);
                }
            }
            None
        })
        .clone()
}

fn normalize_cpp_standard(std_opt: Option<&str>) -> Result<&'static str, Box<Diagnostic>> {
    match std_opt.unwrap_or("c++20").trim() {
        "c++17" => Ok("c++17"),
        "c++20" => Ok("c++20"),
        "c++23" => Ok("c++23"),
        "gnu++17" => Ok("gnu++17"),
        "gnu++20" => Ok("gnu++20"),
        "gnu++23" => Ok("gnu++23"),
        other => Err(Diagnostic::project_config(
            "E-PROJECT-MANIFEST",
            format!("unsupported C++ standard `{other}`"),
            "use one of: c++17, c++20, c++23, gnu++17, gnu++20, gnu++23",
        )),
    }
}

fn validate_cpp_sanitizers(sanitizers: &[String]) -> Result<(), Box<Diagnostic>> {
    for raw in sanitizers {
        let name = raw.trim();
        if !matches!(name, "address" | "undefined" | "thread") {
            return Err(Diagnostic::project_config(
                "E-NATIVE-SANITIZER-UNKNOWN",
                format!("unknown sanitizer '{name}'"),
                "supported sanitizers are: address, undefined, thread",
            ));
        }
    }
    Ok(())
}

fn validate_macro_key(kind: &str, key: &str) -> Result<(), Box<Diagnostic>> {
    if key.is_empty()
        || key.starts_with('-')
        || key.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(Diagnostic::project_config(
            "E-PROJECT-MANIFEST",
            format!("invalid {kind} macro name `{key}`"),
            "macro names must be non-empty, must not start with `-`, and must not contain whitespace or control characters",
        ));
    }
    Ok(())
}

fn is_cpp_source(path: &str) -> bool {
    path.ends_with(".cpp") || path.ends_with(".cc") || path.ends_with(".cxx")
}

fn is_header(path: &str) -> bool {
    path.ends_with(".hpp")
        || path.ends_with(".hh")
        || path.ends_with(".hxx")
        || path.ends_with(".h")
        || path.ends_with(".inl")
        || path.ends_with(".inc")
        || path.ends_with(".tpp")
        || path.ends_with(".def")
}

fn unit_stem(logical_path: &str) -> String {
    let mut out = String::with_capacity(logical_path.len() + 13);
    for ch in logical_path.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let digest = utiny_base::source::digest_bytes(logical_path.as_bytes());
    let hex = digest.strip_prefix("sha256:").unwrap_or(&digest);
    let hash12 = &hex[..hex.len().min(12)];
    out.push('_');
    out.push_str(hash12);
    out
}

fn bridge_error(code: &str, msg: impl Into<String>, help: impl Into<String>) -> Box<Diagnostic> {
    let mut diag = Diagnostic::project_config(code, msg, help);
    diag.category = "compiler_limitation".to_owned();
    diag.stage = "compile".to_owned();
    diag
}

fn build_kind_tag(kind: BridgeBuildKind) -> &'static str {
    match kind {
        BridgeBuildKind::CheckOnly => "check",
        BridgeBuildKind::LlvmIr => "llvm-ir",
        BridgeBuildKind::Object => "obj",
        BridgeBuildKind::StaticLib => "staticlib",
        BridgeBuildKind::SharedLib => "cdylib",
        BridgeBuildKind::Executable => "exe",
    }
}

fn compute_digests(
    ctx: &BridgeCompileContext<'_>,
    cpp_std: &str,
    host_llvm_major: u32,
    abi: &BridgeAbiSurface,
) -> (String, String) {
    let file_set: BTreeSet<&str> = ctx.module.files.iter().map(String::as_str).collect();
    let mut sh = Sha256Builder::new();
    sh.field("utiny.bridge.cpp.src.v1");
    sh.field(cpp_std);
    sh.field(ctx.target_triple);
    sh.field(&ctx.opt_level.to_string());
    sh.field(if ctx.debug { "dbg" } else { "nodbg" });
    sh.field(if ctx.pic { "pic" } else { "nopic" });
    sh.field(if ctx.lto { "lto" } else { "nolto" });
    sh.field(if ctx.workspace.unsigned_char {
        "uchar"
    } else {
        "schar"
    });
    sh.field(if ctx.workspace.short_wchar {
        "swchar"
    } else {
        "lwchar"
    });
    sh.field(if ctx.freestanding {
        "freestanding"
    } else {
        "hosted"
    });
    sh.field(ctx.sysroot.unwrap_or(""));
    sh.field(build_kind_tag(ctx.build_kind));
    sh.field(&host_llvm_major.to_string());
    for f in &ctx.workspace.snapshot.files {
        if file_set.contains(f.logical_path.as_str()) {
            sh.field(&f.logical_path);
            sh.field(&f.digest);
        }
    }
    for h in &ctx.workspace.headers {
        sh.field(&h.logical_path);
        sh.field(&h.digest);
    }
    for (k, v) in &ctx.workspace.defines {
        sh.field("wd");
        sh.field(k);
        sh.field(v);
    }
    for (k, v) in &ctx.module.defines {
        sh.field("md");
        sh.field(k);
        sh.field(v);
    }
    for u in &ctx.workspace.undefs {
        sh.field("u");
        sh.field(u);
    }
    for fi in &ctx.workspace.forced_includes {
        sh.field("fi");
        sh.field(fi);
    }
    for inc in &ctx.workspace.include_dirs {
        sh.field("wi");
        sh.field(inc);
    }
    for inc in &ctx.module.include_dirs {
        sh.field("mi");
        sh.field(inc);
    }
    for san in ctx.sanitizers {
        sh.field("san");
        sh.field(san);
    }
    let source_digest = sh.finish_prefixed();

    let mut ih = Sha256Builder::new();
    ih.field("utiny.bridge.cpp.iface.v1");
    ih.field(&abi.module_id);
    ih.field(if abi.has_entry_main { "main" } else { "nomain" });
    for f in &abi.exports {
        ih.field("exp");
        ih.field(&f.symbol);
        ih.field(if f.is_hidden { "hidden" } else { "pub" });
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

fn runtime_link_libs(ctx: &BridgeCompileContext<'_>) -> Vec<String> {
    if ctx.freestanding
        || ctx.target_triple.starts_with("wasm32")
        || !matches!(
            ctx.build_kind,
            BridgeBuildKind::Executable | BridgeBuildKind::SharedLib
        )
    {
        return Vec::new();
    }
    let lower = ctx.target_triple.to_ascii_lowercase();
    if lower.contains("-windows-msvc") {
        Vec::new()
    } else if lower.contains("-apple-")
        || lower.contains("-darwin")
        || lower.contains("-freebsd")
        || lower.contains("-openbsd")
        || lower.contains("-android")
    {
        vec!["c++".to_owned()]
    } else {
        vec!["stdc++".to_owned()]
    }
}

fn stage_file(stage_root: &Path, logical_path: &str, bytes: &[u8]) -> Result<(), Box<Diagnostic>> {
    validate_logical_path(logical_path)?;
    let dest = stage_root.join(logical_path);
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            bridge_error(
                "E-CPP-TOOLCHAIN",
                format!("failed to create staged directory for `{logical_path}`: {e}"),
                "verify TMPDIR is writable",
            )
        })?;
    }
    fs::write(&dest, bytes).map_err(|e| {
        bridge_error(
            "E-CPP-TOOLCHAIN",
            format!("failed to stage `{logical_path}`: {e}"),
            "verify TMPDIR is writable",
        )
    })
}

fn append_include_flag(
    cmd: &mut Command,
    stage_root: &Path,
    raw: &str,
) -> Result<(), Box<Diagnostic>> {
    let trimmed = raw.trim();
    if trimmed.contains('\0') {
        return Err(Diagnostic::project_config(
            "E-PROJECT-INVALID-PATH",
            format!(
                "include directory must not contain NUL byte: {}",
                trimmed.replace('\0', "\\0")
            ),
            "remove NUL bytes from include_dirs",
        ));
    }
    if trimmed.is_empty() {
        return Ok(());
    }
    let p = Path::new(trimmed);
    if p.is_absolute() {
        if p.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(Diagnostic::project_config(
                "E-PROJECT-INVALID-PATH",
                format!("include directory must not contain parent traversal: {trimmed}"),
                "provide a canonical absolute include path without `..`",
            ));
        }
        if p.is_dir() {
            cmd.arg("-isystem").arg(p);
        }
        return Ok(());
    }
    if trimmed == "." || trimmed == "./" {
        cmd.arg("-I").arg(stage_root);
        return Ok(());
    }
    let cleaned = trimmed
        .strip_prefix("./")
        .unwrap_or(trimmed)
        .trim_end_matches('/');
    validate_logical_path(cleaned)?;
    cmd.arg("-I").arg(stage_root.join(cleaned));
    Ok(())
}

fn normalize_lto_target_attrs(ir: &str) -> String {
    const BASELINE_TOKENS: &[&str] = &[
        "\"target-cpu\"=\"x86-64\"",
        "\"target-cpu\"=\"generic\"",
        "\"tune-cpu\"=\"generic\"",
        "\"target-features\"=\"+cmov,+cx8,+fxsr,+mmx,+sse,+sse2,+x87\"",
        "\"target-features\"=\"+fp-armv8,+neon,+outline-atomics,+v8a\"",
        "\"target-features\"=\"+fp-armv8,+neon,+v8a\"",
    ];
    let mut out = String::with_capacity(ir.len());
    for line in ir.lines() {
        if line.starts_with("attributes #") {
            let mut normalized = line.to_owned();
            for tok in BASELINE_TOKENS {
                normalized = normalized.replace(&format!(" {tok}"), "");
            }
            out.push_str(&normalized);
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    out
}

fn make_ir_artifact(unit_id: &str, llvm_major: u32, ir_text: String, lto: bool) -> BridgeArtifact {
    let ir_text = if lto {
        normalize_lto_target_attrs(&ir_text)
    } else {
        ir_text
    };
    if llvm_major == 18 {
        BridgeArtifact::Llvm18Ir {
            module_id: unit_id.to_owned(),
            ir_text,
        }
    } else {
        BridgeArtifact::ForeignLlvmIr {
            module_id: unit_id.to_owned(),
            llvm_major,
            ir_text,
        }
    }
}

/// Compiles a single C++ module via host `clang++` (`CompilationMode::NativeBridge`).
pub fn compile_cpp_bridge(ctx: &BridgeCompileContext<'_>) -> BridgeCompileOutput {
    let cpp_std = match normalize_cpp_standard(ctx.workspace.language_standard.as_deref()) {
        Ok(s) => s,
        Err(diag) => {
            let mut bag = DiagnosticBag::new(ctx.limits);
            bag.push_boxed(diag);
            return empty_output(
                ctx,
                String::new(),
                String::new(),
                BridgeAbiSurface::default(),
                bag,
            );
        }
    };

    if let Err(diag) = validate_cpp_sanitizers(ctx.sanitizers) {
        let mut bag = DiagnosticBag::new(ctx.limits);
        bag.push_boxed(diag);
        return empty_output(
            ctx,
            String::new(),
            String::new(),
            BridgeAbiSurface::default(),
            bag,
        );
    }

    for k in ctx
        .workspace
        .defines
        .keys()
        .chain(ctx.module.defines.keys())
    {
        if let Err(diag) = validate_macro_key("define", k) {
            let mut bag = DiagnosticBag::new(ctx.limits);
            bag.push_boxed(diag);
            return empty_output(
                ctx,
                String::new(),
                String::new(),
                BridgeAbiSurface::default(),
                bag,
            );
        }
    }
    for u in &ctx.workspace.undefs {
        if let Err(diag) = validate_macro_key("undef", u) {
            let mut bag = DiagnosticBag::new(ctx.limits);
            bag.push_boxed(diag);
            return empty_output(
                ctx,
                String::new(),
                String::new(),
                BridgeAbiSurface::default(),
                bag,
            );
        }
    }

    let (abi_surface, abi_diags) = extract_abi_surface_and_checks(
        &ctx.module.module_id,
        &ctx.module.language_profile,
        &ctx.workspace.snapshot,
        &ctx.module.files,
        ctx.target_triple,
    );

    let host_opt = discover_host_clangxx();
    let (source_digest, interface_digest) = compute_digests(
        ctx,
        cpp_std,
        host_opt.as_ref().map_or(0, |h| h.llvm_major),
        &abi_surface,
    );

    let mut bag = DiagnosticBag::new(ctx.limits);
    for d in abi_diags {
        bag.push(d);
    }

    let Some(host) = host_opt else {
        bag.push_boxed(bridge_error(
            "E-CPP-TOOLCHAIN",
            "host `clang++` compiler was not found or failed `--version`",
            "install `clang++-18` or set `UTINY_CXX` to a valid clang++ executable",
        ));
        return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
    };

    if ctx.lto && host.llvm_major != 18 {
        bag.push_boxed(bridge_error(
            "E-CPP-TOOLCHAIN",
            format!(
                "--lto requires LLVM 18 clang++, but detected LLVM major version {}",
                host.llvm_major
            ),
            "install `clang++-18` or build without `--lto`",
        ));
        return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
    }

    let stage = match StageDir::new("tu") {
        Ok(s) => s,
        Err(e) => {
            bag.push_boxed(bridge_error(
                "E-CPP-TOOLCHAIN",
                format!("failed to create staging directory for clang++: {e}"),
                "verify TMPDIR is writable",
            ));
            return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
        }
    };

    let module_file_set: BTreeSet<&str> = ctx.module.files.iter().map(String::as_str).collect();
    let mut file_contents: BTreeMap<String, &str> = BTreeMap::new();
    for captured in &ctx.workspace.snapshot.files {
        let keep = module_file_set.contains(captured.logical_path.as_str())
            || is_header(&captured.logical_path);
        if !keep {
            continue;
        }
        if let Err(diag) = stage_file(stage.path(), &captured.logical_path, &captured.bytes) {
            bag.push_boxed(diag);
            return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
        }
        if let Ok(text) = std::str::from_utf8(&captured.bytes) {
            file_contents.insert(captured.logical_path.clone(), text);
        }
    }
    for hdr in &ctx.workspace.headers {
        if let Err(diag) = stage_file(stage.path(), &hdr.logical_path, &hdr.bytes) {
            bag.push_boxed(diag);
            return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
        }
        if let Ok(text) = std::str::from_utf8(&hdr.bytes) {
            file_contents.insert(hdr.logical_path.clone(), text);
        }
    }

    let mut tu_paths: Vec<&str> = ctx
        .module
        .files
        .iter()
        .map(String::as_str)
        .filter(|p| is_cpp_source(p))
        .collect();
    tu_paths.sort_unstable();
    if tu_paths.is_empty() {
        bag.push_boxed(bridge_error(
            "E-CPP-COMPILE",
            format!(
                "C++ module `{}` contains no `.cpp`/`.cc`/`.cxx` translation units",
                ctx.module.module_id
            ),
            "list at least one C++ source file in the module",
        ));
        return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
    }

    let mut common_includes: Vec<&str> = Vec::new();
    let mut seen_inc: BTreeSet<&str> = BTreeSet::new();
    for inc in ctx
        .workspace
        .include_dirs
        .iter()
        .chain(ctx.module.include_dirs.iter())
    {
        if seen_inc.insert(inc.as_str()) {
            common_includes.push(inc.as_str());
        }
    }

    let mut defines = ctx.workspace.defines.clone();
    for (k, v) in &ctx.module.defines {
        defines.insert(k.clone(), v.clone());
    }

    let emit_ir = ctx.build_kind == BridgeBuildKind::LlvmIr || ctx.lto;
    let mut artifacts: Vec<BridgeArtifact> = Vec::new();

    for tu_rel in tu_paths {
        let mut cmd = sanitized_command(&host.program);
        cmd.arg(format!("-std={cpp_std}"));
        if !ctx.target_triple.is_empty() {
            cmd.args(["-target", ctx.target_triple]);
        }
        cmd.args([
            "-fno-caret-diagnostics",
            "-fno-color-diagnostics",
            "-fdiagnostics-show-option",
            "-fdiagnostics-absolute-paths",
            "-Wall",
            "-Werror=return-type",
            "-Werror=return-stack-address",
            "-Werror=array-bounds",
            "-Werror=division-by-zero",
        ]);
        for inc in &common_includes {
            if let Err(diag) = append_include_flag(&mut cmd, stage.path(), inc) {
                bag.push_boxed(diag);
                return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
            }
        }
        for (k, v) in &defines {
            if v.is_empty() {
                cmd.arg(format!("-D{k}"));
            } else {
                cmd.arg(format!("-D{k}={v}"));
            }
        }
        for u in &ctx.workspace.undefs {
            cmd.arg(format!("-U{u}"));
        }
        for fi in &ctx.workspace.forced_includes {
            if let Err(diag) = validate_logical_path(fi) {
                bag.push_boxed(diag);
                return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
            }
            cmd.arg("-include").arg(stage.path().join(fi));
        }
        if let Some(sr) = ctx.sysroot {
            cmd.arg(format!("--sysroot={sr}"));
        }
        if ctx.freestanding {
            cmd.arg("-ffreestanding");
        }
        if ctx.workspace.unsigned_char {
            cmd.arg("-funsigned-char");
        }
        if ctx.workspace.short_wchar {
            cmd.arg("-fshort-wchar");
        }
        if !ctx.sanitizers.is_empty() {
            cmd.arg(format!("-fsanitize={}", ctx.sanitizers.join(",")));
        }
        if ctx.debug {
            cmd.arg("-g");
        }
        if ctx.pic || ctx.build_kind == BridgeBuildKind::SharedLib {
            cmd.arg("-fPIC");
        }

        let tu_path = Path::new(tu_rel);
        let stem = unit_stem(tu_rel);
        cmd.current_dir(stage.path());
        cmd.arg(format!("-ffile-prefix-map={}=", stage.canonical.display()));
        cmd.arg(format!("-ffile-prefix-map={}=", stage.raw.display()));
        let out_path = if ctx.build_kind == BridgeBuildKind::CheckOnly {
            cmd.arg("-fsyntax-only").arg(tu_path);
            None
        } else if emit_ir {
            let p = stage.path().join(format!("{stem}.ll"));
            cmd.arg("-emit-llvm").arg("-S");
            if ctx.lto && ctx.opt_level == 0 {
                // Under `--lto -O0`, emit unoptimized IR without `optnone`/`noinline`
                // so downstream `opt -O2` Cross-LTO can inline across languages
                // (while defining `__OPTIMIZE__=1` to match `-O1` frontend attrs).
                cmd.args(["-O1", "-Xclang", "-disable-llvm-optzns"]);
            } else {
                cmd.arg(format!("-O{}", ctx.opt_level.min(3)));
            }
            cmd.arg(tu_path).arg("-o").arg(&p);
            Some(p)
        } else {
            let p = stage.path().join(format!("{stem}.o"));
            cmd.arg("-c")
                .arg(format!("-O{}", ctx.opt_level.min(3)))
                .arg(tu_path)
                .arg("-o")
                .arg(&p);
            Some(p)
        };

        let output = match cmd.output() {
            Ok(o) => o,
            Err(e) => {
                bag.push_boxed(bridge_error(
                    "E-CPP-TOOLCHAIN",
                    format!("failed to invoke `{}`: {e}", host.program.display()),
                    "verify clang++ is installed and executable",
                ));
                return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
            }
        };

        let stderr = String::from_utf8_lossy(&output.stderr);
        parse_clangxx_diagnostics(
            &stderr,
            &stage.canonical,
            &stage.raw,
            &file_contents,
            &mut bag,
        );

        if !output.status.success() {
            if !bag.has_errors() {
                bag.push_boxed(bridge_error(
                    "E-CPP-COMPILE",
                    format!(
                        "clang++ exited with {}: {}",
                        output.status.code().unwrap_or(-1),
                        stderr.trim()
                    ),
                    "inspect upstream clang++ diagnostics",
                ));
            }
            continue;
        }

        if let Some(p) = out_path {
            if emit_ir {
                match fs::read_to_string(&p) {
                    Ok(ir_text) => {
                        let unit_id = format!("{}::{tu_rel}", ctx.module.module_id);
                        artifacts.push(make_ir_artifact(
                            &unit_id,
                            host.llvm_major,
                            ir_text,
                            ctx.lto,
                        ));
                    }
                    Err(e) => bag.push_boxed(bridge_error(
                        "E-CPP-TOOLCHAIN",
                        format!("failed to read emitted LLVM IR `{}`: {e}", p.display()),
                        "verify clang++ emitted the requested IR file",
                    )),
                }
            } else {
                match fs::read(&p) {
                    Ok(bytes) => artifacts.push(BridgeArtifact::ObjectFile {
                        name: format!("{stem}.o"),
                        bytes,
                    }),
                    Err(e) => bag.push_boxed(bridge_error(
                        "E-CPP-TOOLCHAIN",
                        format!("failed to read emitted object `{}`: {e}", p.display()),
                        "verify clang++ emitted the requested object file",
                    )),
                }
            }
        }
    }

    if bag.has_errors() {
        artifacts.clear();
    }

    let extra_link_libs = if bag.has_errors() {
        Vec::new()
    } else {
        runtime_link_libs(ctx)
    };

    BridgeCompileOutput {
        module_id: ctx.module.module_id.clone(),
        source_digest,
        interface_digest,
        ssa_modules: Vec::new(),
        artifacts,
        abi_surface,
        extra_link_libs,
        extra_link_args: Vec::new(),
        diagnostics: bag,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::compiler::{
        append_include_flag, compile_cpp_bridge, compute_digests, is_header,
        normalize_cpp_standard, normalize_lto_target_attrs, parse_clang_major, probe_clangxx,
        runtime_link_libs, unit_stem,
    };
    use utiny_base::diagnostic::DiagnosticLimits;
    use utiny_base::source::{CapturedFile, Snapshot, digest_bytes};
    use utiny_base::workspace_model::{ModuleSnapshot, WorkspaceSnapshot};
    use utiny_frontend_spi::spi::{BridgeAbiSurface, BridgeBuildKind, BridgeCompileContext};

    fn test_workspace(files: Vec<(&str, &str)>) -> WorkspaceSnapshot {
        let captured = files
            .into_iter()
            .map(|(p, s)| CapturedFile {
                logical_path: p.to_owned(),
                bytes: s.as_bytes().to_vec(),
                digest: digest_bytes(s.as_bytes()),
            })
            .collect();
        let snapshot = Snapshot::from_files("cpp", "native", captured).unwrap();
        let module = ModuleSnapshot {
            module_id: "m".to_owned(),
            language_profile: "cpp".to_owned(),
            dir: None,
            files: snapshot
                .files
                .iter()
                .map(|f| f.logical_path.clone())
                .collect(),
            include_dirs: Vec::new(),
            defines: Default::default(),
        };
        WorkspaceSnapshot {
            snapshot,
            discovery: utiny_base::workspace_model::DiscoveryMode::Explicit,
            module_path: None,
            modules: vec![module],
            headers: Vec::new(),
            include_dirs: Vec::new(),
            defines: Default::default(),
            stdlib: true,
            entry_module: Some("m".to_owned()),
            forced_includes: Vec::new(),
            language_standard: Some("c++20".to_owned()),
            freestanding: false,
            unsigned_char: false,
            short_wchar: false,
            undefs: Vec::new(),
            codegen_flags: Vec::new(),
            root_dir: None,
        }
    }

    fn base_ctx<'a>(
        ws: &'a WorkspaceSnapshot,
        target_triple: &'a str,
        sanitizers: &'a [String],
        build_kind: BridgeBuildKind,
        deps: &'a std::collections::BTreeMap<String, String>,
    ) -> BridgeCompileContext<'a> {
        BridgeCompileContext {
            workspace: ws,
            module: &ws.modules[0],
            target_triple,
            sysroot: None,
            freestanding: false,
            opt_level: 0,
            debug: false,
            pic: false,
            lto: false,
            build_kind,
            link_dirs: &[],
            link_libs: &[],
            sanitizers,
            snapshot_id: &ws.snapshot.id,
            dep_interfaces: deps,
            shared_state: None,
            is_mixed: false,
            limits: DiagnosticLimits::default(),
        }
    }

    #[test]
    fn parses_clang_major_and_validates_standards() {
        assert_eq!(
            parse_clang_major("Ubuntu clang version 18.1.3 (1ubuntu1)"),
            18
        );
        assert_eq!(normalize_cpp_standard(None).unwrap(), "c++20");
        assert_eq!(normalize_cpp_standard(Some("gnu++23")).unwrap(), "gnu++23");
        assert!(normalize_cpp_standard(Some("c++99")).is_err());
        assert_ne!(unit_stem("a/util.cpp"), unit_stem("b/util.cpp"));
        let stripped = normalize_lto_target_attrs(
            "attributes #1 = { mustprogress uwtable \"target-cpu\"=\"x86-64\" \"target-features\"=\"+cmov,+cx8,+fxsr,+mmx,+sse,+sse2,+x87\" \"tune-cpu\"=\"generic\" }\nattributes #2 = { \"target-features\"=\"+avx2\" }\n",
        );
        assert!(!stripped.contains("target-cpu"));
        assert!(!stripped.contains("+cmov"));
        assert!(stripped.contains("+avx2"));
    }

    #[test]
    fn unit_stem_hashes_logical_path_to_prevent_collisions() {
        assert_ne!(unit_stem("a_b/util.cpp"), unit_stem("a/b_util.cpp"));
        assert_ne!(unit_stem("foo-bar.cpp"), unit_stem("foo_bar.cpp"));
        assert_ne!(unit_stem("util.cpp"), unit_stem("util_cpp"));
        assert_eq!(unit_stem("a_b/util.cpp"), unit_stem("a_b/util.cpp"));
    }

    #[test]
    fn validates_sanitizers_defines_and_undefs_in_check_mode() {
        let deps = std::collections::BTreeMap::new();
        let ws = test_workspace(vec![("main.cpp", "int main() { return 0; }\n")]);
        let bogus_san = vec!["bogus".to_owned()];
        let out = compile_cpp_bridge(&base_ctx(
            &ws,
            "x86_64-unknown-linux-gnu",
            &bogus_san,
            BridgeBuildKind::CheckOnly,
            &deps,
        ));
        assert!(
            out.diagnostics
                .items()
                .iter()
                .any(|d| d.code == "E-NATIVE-SANITIZER-UNKNOWN"),
            "expected E-NATIVE-SANITIZER-UNKNOWN, got {:?}",
            out.diagnostics.items()
        );

        for bad_key in ["", "-fsyntax-only", "FOO BAR", "BAD\nKEY"] {
            let mut ws_def = ws.clone();
            ws_def.defines.insert(bad_key.to_owned(), "1".to_owned());
            let out_def = compile_cpp_bridge(&base_ctx(
                &ws_def,
                "x86_64-unknown-linux-gnu",
                &[],
                BridgeBuildKind::CheckOnly,
                &deps,
            ));
            assert!(
                out_def
                    .diagnostics
                    .items()
                    .iter()
                    .any(|d| d.code == "E-PROJECT-MANIFEST"),
                "expected E-PROJECT-MANIFEST for define `{bad_key:?}`, got {:?}",
                out_def.diagnostics.items()
            );

            let mut ws_undef = ws.clone();
            ws_undef.undefs.push(bad_key.to_owned());
            let out_undef = compile_cpp_bridge(&base_ctx(
                &ws_undef,
                "x86_64-unknown-linux-gnu",
                &[],
                BridgeBuildKind::CheckOnly,
                &deps,
            ));
            assert!(
                out_undef
                    .diagnostics
                    .items()
                    .iter()
                    .any(|d| d.code == "E-PROJECT-MANIFEST"),
                "expected E-PROJECT-MANIFEST for undef `{bad_key:?}`, got {:?}",
                out_undef.diagnostics.items()
            );
        }
    }

    #[test]
    fn probe_clangxx_rejects_non_clang_compiler() {
        assert!(probe_clangxx(Path::new("g++")).is_none());
    }

    #[test]
    fn include_flag_and_stageable_extensions_and_link_libs() {
        let mut cmd = std::process::Command::new("true");
        let root = Path::new("/tmp/stage-root");
        assert!(append_include_flag(&mut cmd, root, "include/").is_ok());
        let nul_err = append_include_flag(&mut cmd, root, "inc\0bad").unwrap_err();
        assert_eq!(nul_err.code, "E-PROJECT-INVALID-PATH");

        for ext in ["a.inl", "b.inc", "c.tpp", "d.def", "e.hpp"] {
            assert!(
                is_header(ext),
                "expected stageable include extension: {ext}"
            );
        }

        let ws = test_workspace(vec![("main.cpp", "int main() { return 0; }\n")]);
        let deps = std::collections::BTreeMap::new();
        for triple in [
            "aarch64-apple-darwin",
            "x86_64-apple-darwin",
            "x86_64-unknown-freebsd",
            "x86_64-unknown-openbsd",
            "aarch64-linux-android",
        ] {
            assert_eq!(
                runtime_link_libs(&base_ctx(
                    &ws,
                    triple,
                    &[],
                    BridgeBuildKind::Executable,
                    &deps
                )),
                vec!["c++"]
            );
        }
        assert!(
            runtime_link_libs(&base_ctx(
                &ws,
                "x86_64-pc-windows-msvc",
                &[],
                BridgeBuildKind::Executable,
                &deps
            ))
            .is_empty()
        );
        assert_eq!(
            runtime_link_libs(&base_ctx(
                &ws,
                "x86_64-unknown-linux-gnu",
                &[],
                BridgeBuildKind::Executable,
                &deps
            )),
            vec!["stdc++"]
        );
    }

    #[test]
    fn compute_digests_tracks_all_compile_inputs() {
        let deps = std::collections::BTreeMap::new();
        let abi = BridgeAbiSurface::default();
        let ws = test_workspace(vec![("main.cpp", "int main() { return 0; }\n")]);
        let base = compute_digests(
            &base_ctx(
                &ws,
                "x86_64-unknown-linux-gnu",
                &[],
                BridgeBuildKind::Executable,
                &deps,
            ),
            "c++20",
            18,
            &abi,
        )
        .0;

        assert_ne!(
            base,
            compute_digests(
                &base_ctx(
                    &ws,
                    "x86_64-unknown-linux-gnu",
                    &[],
                    BridgeBuildKind::Executable,
                    &deps
                ),
                "c++20",
                19,
                &abi
            )
            .0
        );

        let mut ws_undef = ws.clone();
        ws_undef.undefs.push("FOO".to_owned());
        assert_ne!(
            base,
            compute_digests(
                &base_ctx(
                    &ws_undef,
                    "x86_64-unknown-linux-gnu",
                    &[],
                    BridgeBuildKind::Executable,
                    &deps
                ),
                "c++20",
                18,
                &abi
            )
            .0
        );

        let mut ws_fi = ws.clone();
        ws_fi.forced_includes.push("pre.hpp".to_owned());
        assert_ne!(
            base,
            compute_digests(
                &base_ctx(
                    &ws_fi,
                    "x86_64-unknown-linux-gnu",
                    &[],
                    BridgeBuildKind::Executable,
                    &deps
                ),
                "c++20",
                18,
                &abi
            )
            .0
        );

        let mut ws_inc = ws.clone();
        ws_inc.include_dirs.push("include".to_owned());
        assert_ne!(
            base,
            compute_digests(
                &base_ctx(
                    &ws_inc,
                    "x86_64-unknown-linux-gnu",
                    &[],
                    BridgeBuildKind::Executable,
                    &deps
                ),
                "c++20",
                18,
                &abi
            )
            .0
        );

        let mut ws_uchar = ws.clone();
        ws_uchar.unsigned_char = true;
        assert_ne!(
            base,
            compute_digests(
                &base_ctx(
                    &ws_uchar,
                    "x86_64-unknown-linux-gnu",
                    &[],
                    BridgeBuildKind::Executable,
                    &deps
                ),
                "c++20",
                18,
                &abi
            )
            .0
        );

        let mut ws_swchar = ws.clone();
        ws_swchar.short_wchar = true;
        assert_ne!(
            base,
            compute_digests(
                &base_ctx(
                    &ws_swchar,
                    "x86_64-unknown-linux-gnu",
                    &[],
                    BridgeBuildKind::Executable,
                    &deps
                ),
                "c++20",
                18,
                &abi
            )
            .0
        );

        let mut ctx_fs = base_ctx(
            &ws,
            "x86_64-unknown-linux-gnu",
            &[],
            BridgeBuildKind::Executable,
            &deps,
        );
        ctx_fs.freestanding = true;
        assert_ne!(base, compute_digests(&ctx_fs, "c++20", 18, &abi).0);

        let mut ctx_sr = base_ctx(
            &ws,
            "x86_64-unknown-linux-gnu",
            &[],
            BridgeBuildKind::Executable,
            &deps,
        );
        ctx_sr.sysroot = Some("/opt/sysroot");
        assert_ne!(base, compute_digests(&ctx_sr, "c++20", 18, &abi).0);

        let san = vec!["address".to_owned()];
        assert_ne!(
            base,
            compute_digests(
                &base_ctx(
                    &ws,
                    "x86_64-unknown-linux-gnu",
                    &san,
                    BridgeBuildKind::Executable,
                    &deps
                ),
                "c++20",
                18,
                &abi
            )
            .0
        );

        assert_ne!(
            base,
            compute_digests(
                &base_ctx(
                    &ws,
                    "x86_64-unknown-linux-gnu",
                    &[],
                    BridgeBuildKind::SharedLib,
                    &deps
                ),
                "c++20",
                18,
                &abi
            )
            .0
        );
    }
}

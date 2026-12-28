//! Thin upstream `go` toolchain bridge compiler (`CompilationMode::NativeBridge`).

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;
use utiny_abi::TargetSpec;
use utiny_base::diagnostic::Diagnostic;
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::hash::Sha256Builder;
use utiny_base::source::digest_bytes;
use utiny_base::workspace_model::validate_logical_path;
use utiny_frontend_spi::spi::{
    BridgeAbiSurface, BridgeArtifact, BridgeBuildKind, BridgeCompileContext, BridgeCompileOutput,
};

use crate::abi::{
    GoAnalysisResult, TargetIntWidths, ensure_analyzer_binary, synthesize_cgo_bridge,
};
use crate::diagnostics::{ingest_analyzer_diagnostics, parse_go_build_output, parse_go_vet_json};

static STAGE_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone)]
struct HostGoInfo {
    bin: PathBuf,
    version: String,
    host_os: String,
    host_arch: String,
}

static HOST_GO_CACHE: OnceLock<Result<HostGoInfo, String>> = OnceLock::new();

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> std::io::Result<Self> {
        Self::create_unique_private_dir(&env::temp_dir(), tag)
    }

    fn create_unique_private_dir(base: &Path, tag: &str) -> std::io::Result<Self> {
        let pid = std::process::id();
        for _ in 0..64 {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let seq = STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = base.join(format!("utiny-bridge-go-{tag}-{pid}-{nanos:x}-{seq}"));
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(&dir) {
                Ok(()) => {
                    let canon = fs::canonicalize(&dir)?;
                    return Ok(Self(canon));
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "failed to allocate unique private Go bridge temp directory",
        ))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn sanitized_go_command(go_bin: &Path) -> Command {
    let mut cmd = Command::new(go_bin);
    cmd.env_clear()
        .env("LC_ALL", "C")
        .env("TZ", "UTC")
        .env("GOWORK", "off")
        .env("GOTOOLCHAIN", "local")
        .env("GOPROXY", "off")
        .env("CGO_ENABLED", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for key in [
        "PATH",
        "HOME",
        "TMPDIR",
        "GOCACHE",
        "GOMODCACHE",
        "GOPATH",
        "GOROOT",
        "GONOSUMDB",
        "GOSUMDB",
        "CC",
        "CXX",
        "AR",
    ] {
        if let Some(val) = env::var_os(key).filter(|v| !v.is_empty()) {
            cmd.env(key, val);
        }
    }
    if env::var_os("PATH").filter(|v| !v.is_empty()).is_none() {
        cmd.env("PATH", "/usr/local/go/bin:/usr/local/bin:/usr/bin:/bin");
    }
    cmd
}

fn discover_go_toolchain() -> Result<HostGoInfo, String> {
    if let Some(override_bin) = env::var_os("UTINY_GO").filter(|v| !v.is_empty()) {
        return probe_go_binary(Path::new(&override_bin));
    }
    match HOST_GO_CACHE.get_or_init(|| probe_go_binary(Path::new("go"))) {
        Ok(info) => Ok(info.clone()),
        Err(e) => Err(e.clone()),
    }
}

fn probe_go_binary(bin: &Path) -> Result<HostGoInfo, String> {
    let ver_out = sanitized_go_command(bin)
        .arg("version")
        .output()
        .map_err(|e| format!("failed to execute `{}`: {e}", bin.display()))?;
    if !ver_out.status.success() {
        return Err(format!(
            "`{} version` exited with status {}",
            bin.display(),
            ver_out.status
        ));
    }
    let version = String::from_utf8_lossy(&ver_out.stdout).trim().to_owned();
    if !version.starts_with("go version go") {
        return Err(format!(
            "unexpected `go version` output from `{}`: {version}",
            bin.display()
        ));
    }
    let env_out = sanitized_go_command(bin)
        .args(["env", "GOOS", "GOARCH"])
        .output()
        .map_err(|e| format!("failed to query `go env`: {e}"))?;
    if !env_out.status.success() {
        return Err(format!(
            "`{} env GOOS GOARCH` exited with status {}",
            bin.display(),
            env_out.status
        ));
    }
    let env_text = String::from_utf8_lossy(&env_out.stdout);
    let mut lines = env_text.lines().map(str::trim);
    let host_os = lines.next().unwrap_or("").to_owned();
    let host_arch = lines.next().unwrap_or("").to_owned();
    if host_os.is_empty() || host_arch.is_empty() {
        return Err("`go env GOOS GOARCH` returned empty values".to_owned());
    }
    Ok(HostGoInfo {
        bin: bin.to_path_buf(),
        version,
        host_os,
        host_arch,
    })
}

fn map_target_triple(triple: &str) -> Result<(&'static str, &'static str), String> {
    let Some(spec) = TargetSpec::from_triple(triple) else {
        return Err(format!("unsupported Go bridge target triple `{triple}`"));
    };
    if spec.is_wasm() {
        return Err(format!(
            "Go native bridge does not support target triple `{triple}` (wasm32 is unsupported)"
        ));
    }
    match (spec.os, spec.arch) {
        ("linux", "x86_64") => Ok(("linux", "amd64")),
        ("linux", "aarch64") => Ok(("linux", "arm64")),
        ("darwin", "aarch64") => Ok(("darwin", "arm64")),
        ("darwin", "x86_64") => Ok(("darwin", "amd64")),
        _ => Err(format!("unsupported Go bridge target triple `{triple}`")),
    }
}

fn go_c_extra_link_flags(goos: &str) -> (Vec<String>, Vec<String>) {
    match goos {
        "linux" => (
            ["pthread", "m", "dl", "resolv"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            Vec::new(),
        ),
        "darwin" => (
            Vec::new(),
            ["-framework", "CoreFoundation", "-framework", "Security"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
        ),
        _ => (
            ["pthread", "m"].into_iter().map(str::to_owned).collect(),
            Vec::new(),
        ),
    }
}

fn extract_go_mod_module_path(text: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.split("//").next().unwrap_or("").trim();
        if let Some(rest) = trimmed.strip_prefix("module") {
            if rest.starts_with(char::is_whitespace) {
                let path = rest.trim().trim_matches('"');
                if !path.is_empty() {
                    return Some(path.to_owned());
                }
            }
        }
    }
    None
}

fn go_version_directive(std_opt: Option<&str>) -> &'static str {
    match std_opt.unwrap_or("go1.24").trim() {
        "go1.22" | "go122" => "1.22",
        "go1.27" | "go127" => "1.24",
        _ => "1.24",
    }
}

fn pkg_dir_for_files(files: &[String]) -> String {
    for f in files {
        if f.ends_with(".go") {
            let parent = Path::new(f)
                .parent()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            let clean = parent.trim_matches('/');
            return if clean.is_empty() || clean == "." {
                ".".to_owned()
            } else {
                clean.to_owned()
            };
        }
    }
    ".".to_owned()
}

fn go_pkg_arg(pkg_dir: &str) -> String {
    if pkg_dir == "." || pkg_dir.is_empty() {
        ".".to_owned()
    } else {
        format!("./{}", pkg_dir.trim_start_matches("./"))
    }
}

fn is_go_profile_name(profile: &str) -> bool {
    let lower = profile.trim();
    lower.is_empty() || lower == "go" || lower.starts_with("go1")
}

fn fail_output(
    ctx: &BridgeCompileContext<'_>,
    source_digest: String,
    diag: Box<Diagnostic>,
) -> BridgeCompileOutput {
    let mut bag = DiagnosticBag::new(ctx.limits);
    bag.push_boxed(diag);
    BridgeCompileOutput {
        module_id: ctx.module.module_id.clone(),
        source_digest,
        interface_digest: String::new(),
        ssa_modules: Vec::new(),
        artifacts: Vec::new(),
        abi_surface: BridgeAbiSurface {
            module_id: ctx.module.module_id.clone(),
            language_profile: ctx.module.language_profile.clone(),
            ..BridgeAbiSurface::default()
        },
        extra_link_libs: Vec::new(),
        extra_link_args: Vec::new(),
        diagnostics: bag,
    }
}

fn compute_source_digest(ctx: &BridgeCompileContext<'_>) -> String {
    let mut hasher = Sha256Builder::new();
    hasher.field("utiny-bridge-go-v1");
    hasher.field(&ctx.module.module_id);
    hasher.field(ctx.target_triple);
    hasher.field(ctx.workspace.language_standard.as_deref().unwrap_or(""));
    let mut files = ctx.module.files.clone();
    files.sort();
    for rel in &files {
        hasher.field(rel);
        if let Some(cap) = ctx
            .workspace
            .snapshot
            .files
            .iter()
            .find(|f| f.logical_path == *rel)
        {
            hasher.field(&digest_bytes(&cap.bytes));
        }
    }
    hasher.finish_prefixed()
}

fn compute_interface_digest(surface: &BridgeAbiSurface, source_digest: &str) -> String {
    let encoded = serde_json::to_vec(surface).unwrap_or_default();
    if encoded.is_empty() {
        source_digest.to_owned()
    } else {
        digest_bytes(&encoded)
    }
}

struct StagedWorkspace {
    sources: BTreeMap<String, String>,
    all_go_files: Vec<String>,
    module_path: String,
}

fn stage_workspace(
    ctx: &BridgeCompileContext<'_>,
    stage_root: &Path,
) -> Result<StagedWorkspace, Box<Diagnostic>> {
    let mut go_files_owner: BTreeMap<String, bool> = BTreeMap::new();
    let mut all_go_files = Vec::new();
    let mut sources = BTreeMap::new();
    let mut go_mod_bytes: Option<Vec<u8>> = None;
    let mut go_sum_bytes: Option<Vec<u8>> = None;

    for m in &ctx.workspace.modules {
        let is_go_mod = is_go_profile_name(&m.language_profile);
        for rel in &m.files {
            validate_logical_path(rel)?;
            if is_go_mod {
                go_files_owner.insert(rel.clone(), true);
            }
        }
    }
    // Also accept Go files listed in the snapshot when single-module implicit layout is used.
    if go_files_owner.is_empty() {
        for rel in &ctx.module.files {
            validate_logical_path(rel)?;
            go_files_owner.insert(rel.clone(), true);
        }
    }

    for cap in &ctx.workspace.snapshot.files {
        validate_logical_path(&cap.logical_path)?;
        if cap.logical_path == "go.mod" {
            go_mod_bytes = Some(cap.bytes.clone());
            continue;
        }
        if cap.logical_path == "go.sum" {
            go_sum_bytes = Some(cap.bytes.clone());
            continue;
        }
        let is_go_ext = cap.logical_path.ends_with(".go");
        let is_owned_by_go_mod = go_files_owner.contains_key(&cap.logical_path);
        if !is_owned_by_go_mod && (!is_go_ext || ctx.is_mixed) {
            continue;
        }
        let dest = stage_root.join(&cap.logical_path);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                Diagnostic::project_config(
                    "E-GO-TOOLCHAIN",
                    format!(
                        "failed to create staged directory `{}`: {e}",
                        parent.display()
                    ),
                    "check temporary directory permissions",
                )
            })?;
        }
        fs::write(&dest, &cap.bytes).map_err(|e| {
            Diagnostic::project_config(
                "E-GO-TOOLCHAIN",
                format!("failed to stage file `{}`: {e}", cap.logical_path),
                "check temporary directory permissions",
            )
        })?;
        if is_go_ext {
            all_go_files.push(cap.logical_path.clone());
            if let Ok(text) = std::str::from_utf8(&cap.bytes) {
                sources.insert(cap.logical_path.clone(), text.to_owned());
            }
        }
    }

    if go_mod_bytes.is_none() {
        if let Some(root_dir) = ctx.workspace.root_dir.as_deref() {
            let p = Path::new(root_dir).join("go.mod");
            if let Ok(bytes) = fs::read(p) {
                go_mod_bytes = Some(bytes);
            }
        }
    }
    if go_sum_bytes.is_none() {
        if let Some(root_dir) = ctx.workspace.root_dir.as_deref() {
            let p = Path::new(root_dir).join("go.sum");
            if let Ok(bytes) = fs::read(p) {
                go_sum_bytes = Some(bytes);
            }
        }
    }

    let mod_path = if let Some(bytes) = go_mod_bytes {
        fs::write(stage_root.join("go.mod"), &bytes).map_err(|e| {
            Diagnostic::project_config(
                "E-GO-TOOLCHAIN",
                format!("failed to stage go.mod: {e}"),
                "check temporary directory permissions",
            )
        })?;
        let text = String::from_utf8_lossy(&bytes);
        extract_go_mod_module_path(&text)
            .or_else(|| ctx.workspace.module_path.clone())
            .unwrap_or_else(|| "utiny.local/app".to_owned())
    } else {
        let mp = ctx
            .workspace
            .module_path
            .clone()
            .unwrap_or_else(|| "utiny.local/app".to_owned());
        let go_ver = go_version_directive(ctx.workspace.language_standard.as_deref());
        let content = format!("module {mp}\n\ngo {go_ver}\n");
        fs::write(stage_root.join("go.mod"), content.as_bytes()).map_err(|e| {
            Diagnostic::project_config(
                "E-GO-TOOLCHAIN",
                format!("failed to write synthetic go.mod: {e}"),
                "check temporary directory permissions",
            )
        })?;
        mp
    };
    if let Some(bytes) = go_sum_bytes {
        let _ = fs::write(stage_root.join("go.sum"), bytes);
    }

    all_go_files.sort();
    all_go_files.dedup();
    Ok(StagedWorkspace {
        sources,
        all_go_files,
        module_path: mod_path,
    })
}

fn determine_entry_module_id(ctx: &BridgeCompileContext<'_>) -> Option<String> {
    if let Some(entry) = ctx.workspace.entry_module.as_deref() {
        return Some(entry.to_owned());
    }
    let mut main_candidates = Vec::new();
    for m in &ctx.workspace.modules {
        let mut has_pkg_main = false;
        let mut has_fn_main = false;
        for rel in &m.files {
            if !rel.ends_with(".go") {
                continue;
            }
            if let Some(cap) = ctx
                .workspace
                .snapshot
                .files
                .iter()
                .find(|f| f.logical_path == *rel)
            {
                if let Ok(src) = std::str::from_utf8(&cap.bytes) {
                    if src.lines().any(|l| {
                        let t = l.trim();
                        t == "package main" || t.starts_with("package main ")
                    }) {
                        has_pkg_main = true;
                    }
                    if src.contains("func main(") {
                        has_fn_main = true;
                    }
                }
            }
        }
        if has_pkg_main && has_fn_main {
            main_candidates.push((pkg_dir_for_files(&m.files) != ".", m.module_id.clone()));
        }
    }
    main_candidates.sort();
    main_candidates.into_iter().next().map(|(_, id)| id)
}

struct GoBuildEnv<'a> {
    go_info: &'a HostGoInfo,
    goos: &'a str,
    goarch: &'a str,
    stage_root: &'a Path,
    pkg_arg: &'a str,
    sources: &'a BTreeMap<String, String>,
}

fn run_analyzer(
    analyzer_bin: &Path,
    env: &GoBuildEnv<'_>,
    module_path: &str,
    pkg_dir: &str,
    all_go_files: &[String],
    module_files: &[String],
    ptr_width: u8,
) -> Result<GoAnalysisResult, String> {
    let payload = serde_json::json!({
        "goBin": env.go_info.bin.to_string_lossy(),
        "root": env.stage_root.to_string_lossy(),
        "modulePath": module_path,
        "pkgDir": pkg_dir,
        "allGoFiles": all_go_files,
        "moduleFiles": module_files,
        "ptrWidth": ptr_width,
    });
    let cmd = sanitized_go_command(&env.go_info.bin);
    // Replace executable with analyzer binary while preserving sanitized env.
    let mut acmd = Command::new(analyzer_bin);
    acmd.env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .current_dir(env.stage_root)
        .env("GOOS", env.goos)
        .env("GOARCH", env.goarch);
    for (k, v) in cmd.get_envs() {
        if let Some(val) = v {
            acmd.env(k, val);
        }
    }
    let mut child = acmd
        .spawn()
        .map_err(|e| format!("failed to spawn Go analyzer: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let bytes = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
        let _ = stdin.write_all(&bytes);
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("failed to wait on Go analyzer: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "Go analyzer failed (status {}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let json_val: Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("invalid Go analyzer JSON output: {e}"))?;
    Ok(GoAnalysisResult::from_json(&json_val))
}

fn go_build_command(
    go_info: &HostGoInfo,
    stage_root: &Path,
    goos: &str,
    goarch: &str,
    enable_cgo: bool,
) -> Command {
    let mut cmd = sanitized_go_command(&go_info.bin);
    cmd.current_dir(stage_root)
        .env("GOOS", goos)
        .env("GOARCH", goarch);
    if enable_cgo {
        cmd.env("CGO_ENABLED", "1");
    }
    cmd
}

fn check_with_go_build_json(
    env: &GoBuildEnv<'_>,
    has_cgo: bool,
    bag: &mut DiagnosticBag,
    limits: utiny_base::diagnostic::DiagnosticLimits,
) {
    let tmp_out = env.stage_root.join(".utiny-check-discard");
    let mut cmd = go_build_command(env.go_info, env.stage_root, env.goos, env.goarch, has_cgo);
    let res = cmd
        .args(["build", "-json", "-trimpath", "-buildvcs=false", "-o"])
        .arg(&tmp_out)
        .arg(env.pkg_arg)
        .output();
    let _ = fs::remove_file(&tmp_out);
    match res {
        Ok(out) if !out.status.success() => {
            let parsed = parse_go_build_output(
                &String::from_utf8_lossy(&out.stdout),
                &String::from_utf8_lossy(&out.stderr),
                env.stage_root,
                env.sources,
                false,
                limits,
            );
            bag.merge(parsed);
        }
        Err(e) => {
            bag.push_boxed(Diagnostic::project_config(
                "E-GO-TOOLCHAIN",
                format!("failed to invoke `go build`: {e}"),
                "ensure `go` is installed and accessible",
            ));
        }
        Ok(_) => {}
    }
}

fn run_go_vet(env: &GoBuildEnv<'_>, has_cgo: bool, bag: &mut DiagnosticBag) {
    let mut cmd = go_build_command(env.go_info, env.stage_root, env.goos, env.goarch, has_cgo);
    if let Ok(out) = cmd.args(["vet", "-json", env.pkg_arg]).output() {
        parse_go_vet_json(
            &String::from_utf8_lossy(&out.stdout),
            env.stage_root,
            env.sources,
            bag,
        );
    }
}

pub fn compile_go_bridge(ctx: &BridgeCompileContext<'_>) -> BridgeCompileOutput {
    let source_digest = compute_source_digest(ctx);

    let go_info = match discover_go_toolchain() {
        Ok(info) => info,
        Err(msg) => {
            return fail_output(
                ctx,
                source_digest,
                Diagnostic::project_config(
                    "E-GO-TOOLCHAIN",
                    msg,
                    "install Go 1.22+ or set UTINY_GO to a valid `go` executable",
                ),
            );
        }
    };

    let (goos, goarch) = match map_target_triple(ctx.target_triple) {
        Ok(pair) => pair,
        Err(msg) => {
            return fail_output(
                ctx,
                source_digest,
                Diagnostic::project_config(
                    "E-ABI-TARGET-UNSUPPORTED",
                    msg,
                    "supported Go native targets are x86_64-unknown-linux-gnu, aarch64-unknown-linux-gnu, aarch64-apple-darwin, and x86_64-apple-darwin",
                ),
            );
        }
    };
    let widths = match TargetIntWidths::from_triple(ctx.target_triple) {
        Some(w) => w,
        None => {
            return fail_output(
                ctx,
                source_digest,
                Diagnostic::project_config(
                    "E-ABI-TARGET-UNSUPPORTED",
                    format!("unsupported target triple `{}`", ctx.target_triple),
                    "use a supported utiny.abi.v1 native target triple",
                ),
            );
        }
    };

    if matches!(
        ctx.build_kind,
        BridgeBuildKind::LlvmIr | BridgeBuildKind::Object
    ) {
        return fail_output(
            ctx,
            source_digest,
            Diagnostic::project_config(
                "E-NATIVE-EMIT-UNSUPPORTED",
                "Go native bridge does not emit LLVM IR or standalone relocatable objects",
                "use --emit exe, --emit staticlib, or --emit cdylib for Go targets",
            ),
        );
    }

    let stage = match TempDirGuard::new("stage") {
        Ok(s) => s,
        Err(e) => {
            return fail_output(
                ctx,
                source_digest,
                Diagnostic::project_config(
                    "E-GO-TOOLCHAIN",
                    format!("failed to create Go staging directory: {e}"),
                    "check temporary directory permissions",
                ),
            );
        }
    };

    let StagedWorkspace {
        sources,
        all_go_files,
        module_path,
    } = match stage_workspace(ctx, stage.path()) {
        Ok(v) => v,
        Err(diag) => return fail_output(ctx, source_digest, diag),
    };

    let pkg_dir = pkg_dir_for_files(&ctx.module.files);
    let pkg_arg = go_pkg_arg(&pkg_dir);
    let build_env = GoBuildEnv {
        go_info: &go_info,
        goos,
        goarch,
        stage_root: stage.path(),
        pkg_arg: &pkg_arg,
        sources: &sources,
    };

    let analyzer_bin = match ensure_analyzer_binary(
        &go_info.bin,
        &go_info.version,
        &go_info.host_os,
        &go_info.host_arch,
    ) {
        Ok(b) => b,
        Err(msg) => {
            return fail_output(
                ctx,
                source_digest,
                Diagnostic::project_config(
                    "E-GO-TOOLCHAIN",
                    msg,
                    "ensure the Go toolchain can compile standard library tools",
                ),
            );
        }
    };

    let analysis = match run_analyzer(
        &analyzer_bin,
        &build_env,
        &module_path,
        &pkg_dir,
        &all_go_files,
        &ctx.module.files,
        widths.pointer_width,
    ) {
        Ok(a) => a,
        Err(msg) => {
            return fail_output(
                ctx,
                source_digest,
                Diagnostic::project_config(
                    "E-GO-TOOLCHAIN",
                    msg,
                    "check Go toolchain installation and source encoding",
                ),
            );
        }
    };

    let mut sorted_mod_ids: Vec<&str> = ctx
        .workspace
        .modules
        .iter()
        .map(|m| m.module_id.as_str())
        .collect();
    sorted_mod_ids.sort();
    let owns_unassigned = sorted_mod_ids.first().copied() == Some(ctx.module.module_id.as_str());

    let mut bag = DiagnosticBag::new(ctx.limits);
    ingest_analyzer_diagnostics(
        &analysis.diagnostics,
        stage.path(),
        &sources,
        &ctx.module.files,
        owns_unassigned,
        &all_go_files,
        &mut bag,
    );

    let include_implicit_exports = ctx.is_mixed
        || matches!(
            ctx.build_kind,
            BridgeBuildKind::StaticLib | BridgeBuildKind::SharedLib
        )
        || ctx.workspace.modules.len() == 1;
    let skip_cgo_exports = analysis.package_name != "main";
    let abi_surface = analysis.build_abi_surface(
        &ctx.module.module_id,
        &ctx.module.language_profile,
        widths,
        stage.path(),
        include_implicit_exports,
        skip_cgo_exports,
    );
    let interface_digest = compute_interface_digest(&abi_surface, &source_digest);

    // Delegate cgo packages to `go build -json` + `go vet -json` for full typechecking.
    let is_cross = goos != go_info.host_os || goarch != go_info.host_arch;
    let needs_cgo_build = analysis.has_cgo
        || ctx.is_mixed
        || matches!(
            ctx.build_kind,
            BridgeBuildKind::StaticLib | BridgeBuildKind::SharedLib
        );
    if is_cross && needs_cgo_build && ctx.build_kind != BridgeBuildKind::CheckOnly {
        bag.push_boxed(Diagnostic::project_config(
            "E-ABI-TARGET-UNSUPPORTED",
            format!(
                "cross-target Go cgo build ({goos}/{goarch}) is unsupported on host {}/{}",
                go_info.host_os, go_info.host_arch
            ),
            "build cgo / mixed / staticlib / cdylib targets on a matching host architecture",
        ));
    }

    if analysis.has_cgo && !bag.has_errors() && !is_cross {
        check_with_go_build_json(&build_env, true, &mut bag, ctx.limits);
        if !bag.has_errors() {
            run_go_vet(&build_env, true, &mut bag);
        }
    } else if ctx.build_kind == BridgeBuildKind::CheckOnly
        && analysis.has_ext_deps
        && !bag.has_errors()
        && !is_cross
    {
        run_go_vet(&build_env, false, &mut bag);
    }

    let mut artifacts = Vec::new();
    let mut extra_link_libs = Vec::new();
    let mut extra_link_args = Vec::new();

    if !bag.has_errors() && ctx.build_kind != BridgeBuildKind::CheckOnly {
        match ctx.build_kind {
            BridgeBuildKind::CheckOnly | BridgeBuildKind::LlvmIr | BridgeBuildKind::Object => {}
            BridgeBuildKind::Executable if !ctx.is_mixed => {
                let entry_id = determine_entry_module_id(ctx);
                let is_entry = match entry_id.as_deref() {
                    Some(id) => id == ctx.module.module_id,
                    None => owns_unassigned,
                };
                if is_entry {
                    if !analysis.has_entry_main {
                        bag.push_boxed(Diagnostic::user_source_with_span(
                            "E-GO1-ENTRY",
                            "bind",
                            "executable Go build requires `package main` defining `func main()`",
                            utiny_base::source::SourceSpan {
                                file: ctx.module.files.first().cloned().unwrap_or_default(),
                                start: 0,
                                end: 0,
                            },
                            "define `package main` and `func main()` with no parameters or results",
                        ));
                    } else {
                        let out_bin = stage.path().join(".utiny-out.bin");
                        let mut cmd = go_build_command(
                            &go_info,
                            stage.path(),
                            goos,
                            goarch,
                            analysis.has_cgo,
                        );
                        match cmd
                            .args(["build", "-trimpath", "-buildvcs=false", "-o"])
                            .arg(&out_bin)
                            .arg(&pkg_arg)
                            .output()
                        {
                            Ok(out) if out.status.success() => match fs::read(&out_bin) {
                                Ok(bytes) => {
                                    artifacts.push(BridgeArtifact::LinkedBinary { bytes });
                                }
                                Err(e) => {
                                    bag.push_boxed(Diagnostic::project_config(
                                        "E-GO-COMPILE",
                                        format!("failed to read built Go executable: {e}"),
                                        "check temporary directory permissions",
                                    ));
                                }
                            },
                            Ok(out) => {
                                bag.merge(parse_go_build_output(
                                    &String::from_utf8_lossy(&out.stdout),
                                    &String::from_utf8_lossy(&out.stderr),
                                    stage.path(),
                                    &sources,
                                    false,
                                    ctx.limits,
                                ));
                            }
                            Err(e) => {
                                bag.push_boxed(Diagnostic::project_config(
                                    "E-GO-TOOLCHAIN",
                                    format!("failed to execute `go build`: {e}"),
                                    "ensure `go` is installed and accessible",
                                ));
                            }
                        }
                    }
                }
            }
            BridgeBuildKind::Executable
            | BridgeBuildKind::StaticLib
            | BridgeBuildKind::SharedLib => {
                if !ctx.is_mixed && ctx.workspace.modules.len() > 1 {
                    let valid_entry = determine_entry_module_id(ctx)
                        .filter(|id| ctx.workspace.modules.iter().any(|m| m.module_id == *id));
                    match valid_entry {
                        None => {
                            if owns_unassigned {
                                bag.push_boxed(Diagnostic::user_source_with_span(
                                    "E-GO1-PACKAGE",
                                    "bind",
                                    "multi-module pure Go staticlib/cdylib requires a single entry module",
                                    utiny_base::source::SourceSpan {
                                        file: ctx.module.files.first().cloned().unwrap_or_default(),
                                        start: 0,
                                        end: 0,
                                    },
                                    "set `entry_module` in project.json or provide a single `package main` entry module",
                                ));
                            }
                            return BridgeCompileOutput {
                                module_id: ctx.module.module_id.clone(),
                                source_digest,
                                interface_digest,
                                ssa_modules: Vec::new(),
                                artifacts,
                                abi_surface,
                                extra_link_libs,
                                extra_link_args,
                                diagnostics: bag,
                            };
                        }
                        Some(entry_id) if entry_id != ctx.module.module_id => {
                            return BridgeCompileOutput {
                                module_id: ctx.module.module_id.clone(),
                                source_digest,
                                interface_digest,
                                ssa_modules: Vec::new(),
                                artifacts,
                                abi_surface,
                                extra_link_libs,
                                extra_link_args,
                                diagnostics: bag,
                            };
                        }
                        Some(_) => {}
                    }
                }

                let build_pkg_arg = if analysis.package_name == "main" && analysis.has_cgo {
                    pkg_arg.clone()
                } else if analysis.package_name == "main" {
                    let stub_dir = if pkg_dir == "." || pkg_dir.is_empty() {
                        stage.path().to_path_buf()
                    } else {
                        stage.path().join(&pkg_dir)
                    };
                    let mut created = false;
                    let mut last_err: Option<std::io::Error> = None;
                    for attempt in 0..1024u32 {
                        let candidate = if attempt == 0 {
                            "_utiny_cgo_stub.go".to_owned()
                        } else {
                            format!("_utiny_cgo_stub_{attempt}.go")
                        };
                        let rel_key = if pkg_dir == "." || pkg_dir.is_empty() {
                            candidate.clone()
                        } else {
                            format!("{pkg_dir}/{candidate}")
                        };
                        if sources.contains_key(&rel_key) {
                            continue;
                        }
                        let stub_path = stub_dir.join(&candidate);
                        match fs::OpenOptions::new()
                            .write(true)
                            .create_new(true)
                            .open(&stub_path)
                        {
                            Ok(mut f) => {
                                if let Err(e) = f.write_all(b"package main\n\nimport \"C\"\n") {
                                    last_err = Some(e);
                                } else {
                                    created = true;
                                }
                                break;
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                            Err(e) => {
                                last_err = Some(e);
                                break;
                            }
                        }
                    }
                    if !created {
                        let err_msg = last_err.map(|e| e.to_string()).unwrap_or_else(|| {
                            "no non-colliding stub filename available".to_owned()
                        });
                        return fail_output(
                            ctx,
                            source_digest,
                            Diagnostic::project_config(
                                "E-GO-TOOLCHAIN",
                                format!("failed to write cgo stub: {err_msg}"),
                                "check temporary directory permissions",
                            ),
                        );
                    }
                    pkg_arg.clone()
                } else {
                    let target_import = if pkg_dir == "." {
                        module_path.clone()
                    } else {
                        format!("{module_path}/{pkg_dir}")
                    };
                    let bridge_dir = stage.path().join("__utiny_cgo_bridge");
                    if let Err(e) = fs::create_dir_all(&bridge_dir) {
                        return fail_output(
                            ctx,
                            source_digest,
                            Diagnostic::project_config(
                                "E-GO-TOOLCHAIN",
                                format!("failed to create cgo bridge dir: {e}"),
                                "check temporary directory permissions",
                            ),
                        );
                    }
                    let bridge_src =
                        synthesize_cgo_bridge(&target_import, &analysis.exports, widths);
                    if let Err(e) = fs::write(bridge_dir.join("bridge.go"), bridge_src.as_bytes()) {
                        return fail_output(
                            ctx,
                            source_digest,
                            Diagnostic::project_config(
                                "E-GO-TOOLCHAIN",
                                format!("failed to write cgo bridge wrapper: {e}"),
                                "check temporary directory permissions",
                            ),
                        );
                    }
                    "./__utiny_cgo_bridge".to_owned()
                };

                let pure_shared = !ctx.is_mixed && ctx.build_kind == BridgeBuildKind::SharedLib;
                let mode_flag = if pure_shared {
                    "-buildmode=c-shared"
                } else {
                    "-buildmode=c-archive"
                };
                let ext = if pure_shared {
                    if goos == "darwin" { "dylib" } else { "so" }
                } else {
                    "a"
                };
                let out_file = stage.path().join(format!(".utiny-go-bridge.{ext}"));
                let mut cmd = go_build_command(&go_info, stage.path(), goos, goarch, true);
                match cmd
                    .args(["build", "-trimpath", "-buildvcs=false", mode_flag, "-o"])
                    .arg(&out_file)
                    .arg(&build_pkg_arg)
                    .output()
                {
                    Ok(out) if out.status.success() => match fs::read(&out_file) {
                        Ok(bytes) => {
                            if pure_shared {
                                artifacts.push(BridgeArtifact::LinkedBinary { bytes });
                            } else {
                                let safe_name = ctx
                                    .module
                                    .module_id
                                    .chars()
                                    .map(|c| {
                                        if c.is_ascii_alphanumeric() || c == '_' {
                                            c
                                        } else {
                                            '_'
                                        }
                                    })
                                    .collect::<String>();
                                artifacts.push(BridgeArtifact::StaticArchive {
                                    name: format!("libutiny_go_{safe_name}.a"),
                                    bytes,
                                });
                                let (libs, args) = go_c_extra_link_flags(goos);
                                extra_link_libs = libs;
                                extra_link_args = args;
                            }
                        }
                        Err(e) => {
                            bag.push_boxed(Diagnostic::project_config(
                                "E-GO-COMPILE",
                                format!("failed to read built Go artifact: {e}"),
                                "check temporary directory permissions",
                            ));
                        }
                    },
                    Ok(out) => {
                        bag.merge(parse_go_build_output(
                            &String::from_utf8_lossy(&out.stdout),
                            &String::from_utf8_lossy(&out.stderr),
                            stage.path(),
                            &sources,
                            false,
                            ctx.limits,
                        ));
                    }
                    Err(e) => {
                        bag.push_boxed(Diagnostic::project_config(
                            "E-GO-TOOLCHAIN",
                            format!("failed to execute `go build`: {e}"),
                            "ensure `go` is installed and accessible",
                        ));
                    }
                }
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

#[cfg(test)]
mod tests {
    use crate::compiler::{TempDirGuard, go_c_extra_link_flags};

    #[test]
    fn temp_dir_guard_creates_private_mode_0700_dir() {
        let g = TempDirGuard::new("privacy-test").expect("create temp dir");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let meta = std::fs::symlink_metadata(g.path()).expect("stat temp dir");
            assert!(meta.is_dir() && !meta.file_type().is_symlink());
            assert_eq!(
                meta.permissions().mode() & 0o077,
                0,
                "TempDirGuard must be mode 0700, got {:o}",
                meta.permissions().mode() & 0o777
            );
        }
        let path = g.path().to_path_buf();
        drop(g);
        assert!(!path.exists());
    }

    #[test]
    fn temp_dir_guard_never_deletes_existing_dirs() {
        let g1 = TempDirGuard::new("unique").expect("first dir");
        let sentinel = g1.path().join("keep.txt");
        std::fs::write(&sentinel, b"ok").expect("write sentinel");
        let g2 = TempDirGuard::new("unique").expect("second dir");
        assert_ne!(g1.path(), g2.path());
        assert!(sentinel.is_file());
    }

    #[test]
    fn extra_link_flags_are_gated_by_goos() {
        let (lin_libs, lin_args) = go_c_extra_link_flags("linux");
        assert_eq!(lin_libs, vec!["pthread", "m", "dl", "resolv"]);
        assert!(lin_args.is_empty());

        let (mac_libs, mac_args) = go_c_extra_link_flags("darwin");
        assert!(mac_libs.is_empty());
        assert_eq!(
            mac_args,
            vec!["-framework", "CoreFoundation", "-framework", "Security"]
        );
    }
}

//! Thin upstream `go` toolchain bridge compiler (`CompilationMode::NativeBridge`).

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use serde_json::Value;
use utiny_abi::TargetSpec;
use utiny_base::diagnostic::Diagnostic;
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::hash::Sha256Builder;
use utiny_base::source::digest_bytes;
use utiny_base::workspace_model::validate_logical_path;
use utiny_bridge_kit::{
    TargetIntWidths, TempDirGuard, empty_bridge_output, sanitized_command_with_env, stage_file,
};
use utiny_frontend_spi::spi::{
    BridgeAbiSurface, BridgeArtifact, BridgeBuildKind, BridgeCompileContext, BridgeCompileOutput,
};

use crate::abi::{GoAnalysisResult, ensure_analyzer_binary, synthesize_cgo_bridge};
use crate::diagnostics::{ingest_analyzer_diagnostics, parse_go_build_output, parse_go_vet_json};

#[derive(Debug, Clone)]
struct HostGoInfo {
    bin: PathBuf,
    version: String,
    host_os: String,
    host_arch: String,
}

static HOST_GO_CACHE: OnceLock<Result<HostGoInfo, String>> = OnceLock::new();

pub(crate) fn sanitized_go_command(go_bin: &Path) -> Command {
    let mut cmd = sanitized_command_with_env(
        go_bin,
        &[
            "GOCACHE",
            "GOMODCACHE",
            "GOPATH",
            "GOROOT",
            "GONOSUMDB",
            "GOSUMDB",
            "CC",
            "CXX",
            "AR",
        ],
        "/usr/local/go/bin:/usr/local/bin:/usr/bin:/bin",
    );
    cmd.env("GOWORK", "off")
        .env("GOTOOLCHAIN", "local")
        .env("GOPROXY", "off")
        .env("CGO_ENABLED", "0");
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

fn is_internal_go_dir(dir: &str) -> bool {
    dir == "internal"
        || dir.starts_with("internal/")
        || dir.ends_with("/internal")
        || dir.contains("/internal/")
}

fn pkg_dir_for_files(files: &[String]) -> String {
    let mut dirs: Vec<String> = Vec::new();
    for f in files {
        if f.ends_with(".go") {
            let norm = f.replace('\\', "/");
            let parent = Path::new(&norm)
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            let clean = parent.trim_matches('/');
            let dir = if clean.is_empty() || clean == "." {
                ".".to_owned()
            } else {
                clean.to_owned()
            };
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
    }
    if dirs.is_empty() {
        return ".".to_owned();
    }
    dirs.sort();
    let non_internal: Vec<&String> = dirs.iter().filter(|d| !is_internal_go_dir(d)).collect();
    let candidates: Vec<&String> = if non_internal.is_empty() {
        dirs.iter().collect()
    } else {
        non_internal
    };
    candidates
        .into_iter()
        .min_by_key(|d| {
            let depth = if d.as_str() == "." {
                0
            } else {
                d.split('/').count()
            };
            (depth, d.as_str())
        })
        .cloned()
        .unwrap_or_else(|| ".".to_owned())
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
    empty_bridge_output(
        ctx,
        source_digest,
        String::new(),
        BridgeAbiSurface {
            module_id: ctx.module.module_id.clone(),
            language_profile: ctx.module.language_profile.clone(),
            ..BridgeAbiSurface::default()
        },
        bag,
    )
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
        stage_file(
            stage_root,
            &cap.logical_path,
            &cap.bytes,
            "E-GO-TOOLCHAIN",
            "check temporary directory permissions",
        )?;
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
    let widths = match TargetIntWidths::from_spec_triple(ctx.target_triple) {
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

    let stage = match TempDirGuard::new("go-stage") {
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
        widths.ptr_bytes(),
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

    if !bag.has_errors() && ctx.build_kind != BridgeBuildKind::CheckOnly && ctx.lto {
        bag.push_boxed(Diagnostic::project_config(
            "E-NATIVE-TOOLCHAIN-FAILED",
            "Go bridge produces native Go archives/binaries and cannot participate in LLVM-18 --lto",
            "build without --lto when a workspace includes Go modules",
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
    use crate::compiler::{go_c_extra_link_flags, pkg_dir_for_files};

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

    #[test]
    fn test_v2_w6_go_pkg_dir_prefers_non_internal_package() {
        // capture.rs sorts module files lexicographically, so `internal/...` sorts before `pkg/...`.
        assert_eq!(
            pkg_dir_for_files(&[
                "internal/inspector/inspector.go".to_owned(),
                "internal/model/model.go".to_owned(),
                "pkg/facade.go".to_owned(),
            ]),
            "pkg"
        );
        assert_eq!(
            pkg_dir_for_files(&["internal/model/model.go".to_owned(), "facade.go".to_owned(),]),
            "."
        );
        assert_eq!(
            pkg_dir_for_files(&[
                "api/facade.go".to_owned(),
                "internal/inspector/inspector.go".to_owned(),
                "internal/model/model.go".to_owned(),
            ]),
            "api"
        );
        assert_eq!(
            pkg_dir_for_files(&["internal/model/model.go".to_owned()]),
            "internal/model"
        );
        assert_eq!(
            pkg_dir_for_files(&[
                "internal/model/model.go".to_owned(),
                "internal/sub/helper.go".to_owned(),
                "pkg/api/deep/impl.go".to_owned(),
                "pkg/api/facade.go".to_owned(),
            ]),
            "pkg/api"
        );
        assert_eq!(pkg_dir_for_files(&["internal/a.go".to_owned()]), "internal");
        assert_eq!(
            pkg_dir_for_files(&[
                "a/internal/helper.go".to_owned(),
                "pkg/facade.go".to_owned()
            ]),
            "pkg"
        );
        assert_eq!(
            pkg_dir_for_files(&[
                "a/internal/b/helper.go".to_owned(),
                "pkg/facade.go".to_owned(),
            ]),
            "pkg"
        );
        assert_eq!(
            pkg_dir_for_files(&["internal_foo/a.go".to_owned(), "zpkg/b.go".to_owned()]),
            "internal_foo"
        );
        assert_eq!(
            pkg_dir_for_files(&[
                "internal\\model\\m.go".to_owned(),
                "pkg\\facade.go".to_owned(),
            ]),
            "pkg"
        );
    }

    fn go_ws(
        root_dir: Option<String>,
        mod_id: &str,
        files: Vec<(&str, &str)>,
        lang_std: Option<&str>,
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
            utiny_base::source::Snapshot::from_files("go1/0.3", "native", cap_files).unwrap();
        utiny_base::workspace_model::WorkspaceSnapshot {
            snapshot,
            discovery: utiny_base::workspace_model::DiscoveryMode::Explicit,
            module_path: None,
            modules: vec![utiny_base::workspace_model::ModuleSnapshot {
                module_id: mod_id.to_owned(),
                language_profile: "go1/0.3".to_owned(),
                dir: None,
                files: rels,
                include_dirs: Vec::new(),
                defines: Default::default(),
            }],
            headers: Vec::new(),
            include_dirs: Vec::new(),
            defines: Default::default(),
            stdlib: true,
            entry_module: None,
            forced_includes: Vec::new(),
            language_standard: lang_std.map(ToOwned::to_owned),
            freestanding: false,
            unsigned_char: false,
            short_wchar: false,
            undefs: Vec::new(),
            codegen_flags: Vec::new(),
            root_dir,
        }
    }

    #[test]
    fn test_v2_w7_cov_go_helpers_and_toolchain_probes() {
        use crate::compiler::{
            extract_go_mod_module_path, go_c_extra_link_flags, go_version_directive,
            map_target_triple, probe_go_binary,
        };
        use std::path::Path;
        use utiny_bridge_kit::TempDirGuard;

        assert_eq!(
            map_target_triple("x86_64-unknown-linux-gnu").unwrap(),
            ("linux", "amd64")
        );
        assert_eq!(
            map_target_triple("aarch64-unknown-linux-gnu").unwrap(),
            ("linux", "arm64")
        );
        assert_eq!(
            map_target_triple("aarch64-apple-darwin").unwrap(),
            ("darwin", "arm64")
        );
        assert!(map_target_triple("x86_64-apple-darwin").is_err());
        assert!(map_target_triple("wasm32-unknown-unknown").is_err());
        assert!(map_target_triple("riscv64-unknown-linux-gnu").is_err());
        assert!(map_target_triple("not-a-triple").is_err());

        let (other_libs, other_args) = go_c_extra_link_flags("freebsd");
        assert_eq!(other_libs, vec!["pthread", "m"]);
        assert!(other_args.is_empty());

        assert_eq!(
            extract_go_mod_module_path("// comment\nmodule \"example.com/foo\" // inline\n")
                .as_deref(),
            Some("example.com/foo")
        );
        assert_eq!(extract_go_mod_module_path("go 1.24\n"), None);
        assert_eq!(go_version_directive(Some("go1.22")), "1.22");
        assert_eq!(go_version_directive(Some("go1.27")), "1.24");
        assert_eq!(go_version_directive(None), "1.24");

        // Fake `go` scripts exercise probe error branches deterministically.
        assert!(probe_go_binary(Path::new("/nonexistent/utiny-fake-go")).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir = TempDirGuard::new("go-probe").unwrap();
            let make_script = |name: &str, body: &str| {
                let p = dir.join(name);
                std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
                let mut perms = std::fs::metadata(&p).unwrap().permissions();
                perms.set_mode(0o755);
                std::fs::set_permissions(&p, perms).unwrap();
                p
            };
            let fail_ver = make_script("fail_ver", "exit 1");
            assert!(probe_go_binary(&fail_ver).is_err());
            let bad_ver = make_script("bad_ver", "echo 'not go'");
            assert!(probe_go_binary(&bad_ver).is_err());
            let fail_env = make_script(
                "fail_env",
                "if [ \"$1\" = version ]; then echo 'go version go1.24.0 linux/amd64'; else exit 1; fi",
            );
            assert!(probe_go_binary(&fail_env).is_err());
            let empty_env = make_script(
                "empty_env",
                "if [ \"$1\" = version ]; then echo 'go version go1.24.0 linux/amd64'; else echo ''; fi",
            );
            assert!(probe_go_binary(&empty_env).is_err());
        }
    }

    #[test]
    fn test_v2_w7_cov_go_bridge_compile_modes_and_errors() {
        use crate::compiler::{compile_go_bridge, determine_entry_module_id};
        use utiny_base::diagnostic::DiagnosticLimits;
        use utiny_bridge_kit::TempDirGuard;
        use utiny_frontend_spi::spi::{BridgeBuildKind, BridgeCompileContext};

        fn make_go_ctx<'a>(
            ws: &'a utiny_base::workspace_model::WorkspaceSnapshot,
            triple: &'a str,
            kind: BridgeBuildKind,
            lto: bool,
            is_mixed: bool,
            deps: &'a std::collections::BTreeMap<String, String>,
        ) -> BridgeCompileContext<'a> {
            BridgeCompileContext {
                workspace: ws,
                module: &ws.modules[0],
                target_triple: triple,
                sysroot: None,
                freestanding: false,
                opt_level: 0,
                debug: false,
                pic: false,
                lto,
                build_kind: kind,
                link_dirs: &[],
                link_libs: &[],
                sanitizers: &[],
                snapshot_id: &ws.snapshot.id,
                dep_interfaces: deps,
                shared_state: None,
                is_mixed,
                limits: DiagnosticLimits::default(),
            }
        }
        let deps = std::collections::BTreeMap::new();
        let make_ctx =
            |ws, triple, kind, lto, is_mixed| make_go_ctx(ws, triple, kind, lto, is_mixed, &deps);

        let disk = TempDirGuard::new("go-w7c-disk").unwrap();
        std::fs::write(disk.join("go.mod"), "module example.com/w7c\n\ngo 1.24\n").unwrap();
        std::fs::write(disk.join("go.sum"), "").unwrap();

        let ws_lib = go_ws(
            Some(disk.path().to_string_lossy().into_owned()),
            "w7c",
            vec![(
                "lib.go",
                "package w7c\n\nfunc Add(a int, b int) int { return a + b }\n",
            )],
            Some("go1.22"),
        );
        // Unsupported target triple and unsupported emit kinds.
        let bad_target = compile_go_bridge(&make_ctx(
            &ws_lib,
            "wasm32-unknown-unknown",
            BridgeBuildKind::CheckOnly,
            false,
            false,
        ));
        assert!(
            bad_target
                .diagnostics
                .items()
                .iter()
                .any(|d| d.code == "E-ABI-TARGET-UNSUPPORTED")
        );

        for kind in [BridgeBuildKind::LlvmIr, BridgeBuildKind::Object] {
            let out = compile_go_bridge(&make_ctx(
                &ws_lib,
                "x86_64-unknown-linux-gnu",
                kind,
                false,
                false,
            ));
            assert!(
                out.diagnostics
                    .items()
                    .iter()
                    .any(|d| d.code == "E-NATIVE-EMIT-UNSUPPORTED")
            );
        }

        // Executable on library package fails E-GO1-ENTRY.
        let no_main = compile_go_bridge(&make_ctx(
            &ws_lib,
            "x86_64-unknown-linux-gnu",
            BridgeBuildKind::Executable,
            false,
            false,
        ));
        assert!(
            no_main
                .diagnostics
                .items()
                .iter()
                .any(|d| d.code == "E-GO1-ENTRY")
        );

        // --lto rejected for non-check Go build.
        let lto_err = compile_go_bridge(&make_ctx(
            &ws_lib,
            "x86_64-unknown-linux-gnu",
            BridgeBuildKind::StaticLib,
            true,
            false,
        ));
        assert!(
            lto_err
                .diagnostics
                .items()
                .iter()
                .any(|d| d.code == "E-NATIVE-TOOLCHAIN-FAILED")
        );

        // Cross-target cgo/staticlib rejected on host != target.
        let cross_err = compile_go_bridge(&make_ctx(
            &ws_lib,
            "aarch64-unknown-linux-gnu",
            BridgeBuildKind::StaticLib,
            false,
            false,
        ));
        assert!(
            cross_err
                .diagnostics
                .items()
                .iter()
                .any(|d| d.code == "E-ABI-TARGET-UNSUPPORTED")
        );

        // Pure Go library with synthesized cgo bridge -> StaticLib (also exercises go.mod/go.sum staging from disk).
        let stat = compile_go_bridge(&make_ctx(
            &ws_lib,
            "x86_64-unknown-linux-gnu",
            BridgeBuildKind::StaticLib,
            false,
            false,
        ));
        assert!(
            !stat.diagnostics.has_errors() && stat.artifacts.len() == 1,
            "go staticlib failed: {:?}",
            stat.diagnostics.items()
        );

        // Executable + CheckOnly on package main with go.mod/go.sum in snapshot.
        let ws_main = go_ws(
            None,
            "app",
            vec![
                ("go.mod", "module example.com/app\n\ngo 1.24\n"),
                ("go.sum", ""),
                (
                    "main.go",
                    "package main\n\nimport \"fmt\"\n\nfunc main() { fmt.Println(\"ok\") }\n",
                ),
            ],
            None,
        );
        assert_eq!(
            determine_entry_module_id(&make_ctx(
                &ws_main,
                "x86_64-unknown-linux-gnu",
                BridgeBuildKind::CheckOnly,
                false,
                false,
            ))
            .as_deref(),
            Some("app")
        );
        let exe = compile_go_bridge(&make_ctx(
            &ws_main,
            "x86_64-unknown-linux-gnu",
            BridgeBuildKind::Executable,
            false,
            false,
        ));
        assert!(
            !exe.diagnostics.has_errors() && exe.artifacts.len() == 1,
            "go exe failed: {:?}",
            exe.diagnostics.items()
        );

        // Multi-module non-mixed StaticLib without entry module fails E-GO1-PACKAGE.
        let mut ws_multi = go_ws(
            None,
            "a",
            vec![
                ("a/a.go", "package a\nfunc A() int { return 1 }\n"),
                ("b/b.go", "package b\nfunc B() int { return 2 }\n"),
            ],
            None,
        );
        ws_multi.modules = vec![
            utiny_base::workspace_model::ModuleSnapshot {
                module_id: "a".to_owned(),
                language_profile: "go1/0.3".to_owned(),
                dir: Some("a".to_owned()),
                files: vec!["a/a.go".to_owned()],
                include_dirs: Vec::new(),
                defines: Default::default(),
            },
            utiny_base::workspace_model::ModuleSnapshot {
                module_id: "b".to_owned(),
                language_profile: "go1/0.3".to_owned(),
                dir: Some("b".to_owned()),
                files: vec!["b/b.go".to_owned()],
                include_dirs: Vec::new(),
                defines: Default::default(),
            },
        ];
        let multi_err = compile_go_bridge(&make_go_ctx(
            &ws_multi,
            "x86_64-unknown-linux-gnu",
            BridgeBuildKind::StaticLib,
            false,
            false,
            &deps,
        ));
        assert!(
            multi_err
                .diagnostics
                .items()
                .iter()
                .any(|d| d.code == "E-GO1-PACKAGE")
        );

        // With entry_module = "b", compiling module "a" returns early with no artifacts.
        ws_multi.entry_module = Some("b".to_owned());
        let non_entry = compile_go_bridge(&make_go_ctx(
            &ws_multi,
            "x86_64-unknown-linux-gnu",
            BridgeBuildKind::StaticLib,
            false,
            false,
            &deps,
        ));
        assert!(!non_entry.diagnostics.has_errors() && non_entry.artifacts.is_empty());
    }
}

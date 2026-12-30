//! Executable discovery, staging directories, atomic writes, and sysroot linker-script guards.

use std::env;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_base::diagnostic::{DiagnosticLimits, DiagnosticResult};
use utiny_base::diagnostic_bag::DiagnosticBag;

use crate::spi::{backend_codegen_error, backend_config_error};

use super::{LinkInput, ToolchainConfig};

const STDERR_CLIP_CHARS: usize = 512;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn strip_ld_block_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some(end) = after.find("*/") {
            out.push(' ');
            rest = &after[end + 2..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn contains_prefixed_token(text: &str, pfx: &str) -> bool {
    let step = pfx.chars().next().map_or(1, char::len_utf8);
    let mut search_from = 0;
    while let Some(rel) = text[search_from..].find(pfx) {
        let idx = search_from + rel;
        let at_boundary = idx == 0
            || text[..idx]
                .chars()
                .next_back()
                .is_some_and(|ch| ch.is_ascii_whitespace() || matches!(ch, '(' | ',' | ';' | '"'));
        if at_boundary {
            return true;
        }
        search_from = idx + step;
    }
    false
}

/// Detects Debian/Ubuntu-style cross sysroots whose GNU `ld` scripts (`libm.so` / `libc.so`)
/// already embed the sysroot prefix verbatim (e.g. `/usr/aarch64-linux-gnu/lib/libm.so.6`).
/// Passing `--sysroot=<dir>` to a GNU cross-GCC linker in that layout double-prefixes paths.
pub(super) fn sysroot_has_self_prefixed_ld_script(sysroot: &Path) -> bool {
    if !sysroot.is_absolute() || sysroot.parent().is_none() {
        return false;
    }
    let raw = sysroot.to_string_lossy();
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return false;
    }
    let mut prefixes = Vec::with_capacity(2);
    prefixes.push(format!("{trimmed}/"));
    if let Ok(canon) = std::fs::canonicalize(sysroot) {
        if canon.parent().is_none() {
            return false;
        }
        let c_raw = canon.to_string_lossy();
        let c_trimmed = c_raw.trim_end_matches('/');
        if !c_trimmed.is_empty() {
            let c_pfx = format!("{c_trimmed}/");
            if !prefixes.contains(&c_pfx) {
                prefixes.push(c_pfx);
            }
        }
    }
    for rel in [
        "lib/libm.so",
        "lib/libc.so",
        "usr/lib/libm.so",
        "usr/lib/libc.so",
    ] {
        let cand = sysroot.join(rel);
        let Ok(meta) = std::fs::metadata(&cand) else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 || meta.len() > 4096 {
            continue;
        }
        let Ok(bytes) = std::fs::read(&cand) else {
            continue;
        };
        if bytes.starts_with(b"\x7fELF") {
            continue;
        }
        let Ok(text) = std::str::from_utf8(&bytes) else {
            continue;
        };
        let stripped = strip_ld_block_comments(text);
        if (stripped.contains("GROUP") || stripped.contains("INPUT"))
            && prefixes
                .iter()
                .any(|pfx| contains_prefixed_token(&stripped, pfx))
        {
            return true;
        }
    }
    false
}

pub(super) struct TempFileGuard {
    pub(super) path: PathBuf,
    armed: bool,
}

impl TempFileGuard {
    pub(super) fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    pub(super) fn disarm(mut self) {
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

pub(super) struct StageDir {
    dir: Option<PathBuf>,
    pub(super) paths: Vec<PathBuf>,
}

impl StageDir {
    pub(super) fn stage_named_files(files: &[(String, &[u8])]) -> DiagnosticResult<Self> {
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

    pub(super) fn stage_inputs(
        inputs: &[LinkInput],
    ) -> DiagnosticResult<(Self, Vec<PathBuf>, Vec<PathBuf>)> {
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

pub(super) fn resolve_lto_tool(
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

pub(super) fn single_bag(diag: Box<utiny_base::diagnostic::Diagnostic>) -> DiagnosticBag {
    let mut bag = DiagnosticBag::new(DiagnosticLimits::default());
    bag.push(*diag);
    bag
}

pub(super) fn ensure_parent_dir(out_path: &Path) -> DiagnosticResult<()> {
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

pub(super) fn temp_sibling_path(out_path: &Path) -> PathBuf {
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

pub(super) fn atomic_write_file(
    out_path: &Path,
    bytes: &[u8],
    executable: bool,
) -> DiagnosticResult<()> {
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

pub(super) fn resolve_cc(config: &ToolchainConfig) -> DiagnosticResult<PathBuf> {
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

pub(super) fn resolve_explicit(explicit: &Path, role: &str) -> DiagnosticResult<PathBuf> {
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

pub(super) fn ensure_executable(path: &Path) -> DiagnosticResult<()> {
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

pub(super) fn normalize_triple(raw: &str) -> &str {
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

pub(super) fn clip_stderr(bytes: &[u8]) -> String {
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

    use super::{resolve_lto_tool_with_path, sanitize_staged_name};
    use crate::toolchain::{HostToolchain, ToolchainCmd, ToolchainOutput, ToolchainPort};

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
        let resolved = resolve_lto_tool_with_path(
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

    #[test]
    fn test_v2_w8_8d_cov_resolve_errors_and_atomic_write() {
        use crate::toolchain::{
            StageDir, atomic_write_file, ensure_executable, ensure_parent_dir, resolve_explicit,
        };
        let dir = std::env::temp_dir().join(format!("utiny-w8d-res-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");

        // ensure_executable: missing, directory, non-executable regular file.
        assert!(ensure_executable(&dir.join("missing_tool")).is_err());
        assert!(ensure_executable(&dir).is_err());
        let plain = dir.join("plain_file");
        std::fs::write(&plain, "not exec").expect("write plain");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&plain).unwrap().permissions();
            perms.set_mode(0o644);
            std::fs::set_permissions(&plain, perms).unwrap();
            assert!(ensure_executable(&plain).is_err());
        }

        // resolve_explicit: missing bare program and explicit path.
        assert!(
            resolve_explicit(std::path::Path::new("utiny-nonexistent-cc-xyz"), "compiler").is_err()
        );
        assert!(resolve_explicit(&plain, "linker").is_err());

        // resolve_lto_tool_with_path: missing returns E-NATIVE-TOOLCHAIN-FAILED.
        let miss = resolve_lto_tool_with_path(
            &None,
            &dir.join("clang-99"),
            "clang version 99.0.0",
            "utiny-no-such-lto-tool",
            Some(dir.as_os_str()),
        );
        assert_eq!(miss.unwrap_err().code, "E-NATIVE-TOOLCHAIN-FAILED");

        // atomic_write_file: executable chmod success and blocker parent error.
        let out_exec = dir.join("bin/out_exec");
        atomic_write_file(&out_exec, b"#!/bin/sh\n", true).expect("atomic write exec");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&out_exec).unwrap().permissions().mode();
            assert_ne!(mode & 0o111, 0, "expected executable bit set");
        }
        assert!(atomic_write_file(&plain.join("child"), b"x", false).is_err());
        assert!(ensure_parent_dir(&plain.join("sub/file")).is_err());

        // StageDir drop removes staged directory.
        let staged_path = dir.join("staged");
        std::fs::create_dir_all(&staged_path).expect("mkdir staged");
        drop(StageDir {
            dir: Some(staged_path.clone()),
            paths: Vec::new(),
        });
        assert!(!staged_path.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! Private temporary directory guards, symlink/ownership/mode validation, and
//! safe logical-path file staging shared by native bridge compilers.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use utiny_base::diagnostic::Diagnostic;
use utiny_base::workspace_model::validate_logical_path;

use crate::abi::bridge_error;

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Creates a unique mode-`0700` (on Unix) directory inside `base` without ever
/// deleting or reusing a pre-existing path.
pub fn create_unique_private_dir(base: &Path, prefix: &str) -> io::Result<PathBuf> {
    let pid = std::process::id();
    for _ in 0..64 {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("utiny-bridge-{prefix}-{pid}-{nanos:x}-{seq}"));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&dir) {
            Ok(()) => return fs::canonicalize(&dir),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("failed to allocate unique private temp directory for `{prefix}`"),
    ))
}

/// RAII guard for a private mode-`0700` temporary staging directory.
pub struct TempDirGuard(PathBuf);

impl TempDirGuard {
    /// Creates a unique private directory under `std::env::temp_dir()`.
    pub fn new(tag: &str) -> io::Result<Self> {
        Self::new_in(&env::temp_dir(), tag)
    }

    /// Creates a unique private directory under `base`.
    pub fn new_in(base: &Path, tag: &str) -> io::Result<Self> {
        create_unique_private_dir(base, tag).map(Self)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn join<P: AsRef<Path>>(&self, path: P) -> PathBuf {
        self.0.join(path)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Returns the current effective UID on Unix hosts when discoverable without
/// `unsafe` FFI calls.
#[cfg(unix)]
pub fn current_effective_uid() -> Option<u32> {
    if let Ok(status) = fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("Uid:") {
                if let Some(euid) = rest.split_whitespace().nth(1) {
                    if let Ok(uid) = euid.parse::<u32>() {
                        return Some(uid);
                    }
                }
            }
        }
    }
    if let Some(home) = env::var_os("HOME").filter(|v| !v.is_empty()) {
        let p = Path::new(&home);
        if p.is_absolute() {
            use std::os::unix::fs::MetadataExt;
            if let Ok(meta) = fs::symlink_metadata(p) {
                return Some(meta.uid());
            }
        }
    }
    None
}

#[cfg(not(unix))]
pub fn current_effective_uid() -> Option<u32> {
    None
}

/// Verifies `dir` is a real directory (never a symlink), has zero group/world
/// permission bits on Unix, and matches `expected_uid` when provided.
pub fn validate_private_dir(dir: &Path, expected_uid: Option<u32>) -> Result<(), String> {
    let meta = fs::symlink_metadata(dir)
        .map_err(|e| format!("failed to stat private dir `{}`: {e}", dir.display()))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(format!(
            "refusing unsafe cache path `{}` (not a real directory)",
            dir.display()
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (meta.mode() & 0o077) != 0 {
            return Err(format!(
                "refusing unsafe cache dir `{}` (mode {:o} is group/world accessible)",
                dir.display(),
                meta.mode() & 0o777
            ));
        }
        if let Some(uid) = expected_uid {
            if meta.uid() != uid {
                return Err(format!(
                    "refusing unsafe cache dir `{}` (owned by uid {}, expected {uid})",
                    dir.display(),
                    meta.uid()
                ));
            }
        }
    }
    #[cfg(not(unix))]
    let _ = expected_uid;
    Ok(())
}

/// Ensures a parent/base directory exists (created mode `0700` when absent),
/// is a real non-symlink directory, and matches `expected_uid` when provided.
/// Unlike [`ensure_private_dir_for_uid`], pre-existing shared base dirs such
/// as `$HOME` or `$XDG_CACHE_HOME` are not required to be `0700`.
pub fn ensure_base_dir(dir: &Path, expected_uid: Option<u32>) -> Result<(), String> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => {
            return Err(format!(
                "failed to create cache base dir `{}`: {e}",
                dir.display()
            ));
        }
    }
    let meta = fs::symlink_metadata(dir)
        .map_err(|e| format!("failed to stat cache base dir `{}`: {e}", dir.display()))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(format!(
            "refusing unsafe cache base path `{}` (not a real directory)",
            dir.display()
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Some(uid) = expected_uid {
            if meta.uid() != uid {
                return Err(format!(
                    "refusing unsafe cache base dir `{}` (owned by uid {}, expected {uid})",
                    dir.display(),
                    meta.uid()
                ));
            }
        }
    }
    #[cfg(not(unix))]
    let _ = expected_uid;
    Ok(())
}

/// Ensures `path` exists with mode `0700` on Unix, is not a symlink, and is
/// owned by the current effective UID when known.
pub fn ensure_private_dir(path: &Path) -> Result<(), String> {
    ensure_private_dir_for_uid(path, current_effective_uid())
}

/// Ensures `path` exists with mode `0700` on Unix, is not a symlink, and
/// matches `expected_uid` when provided.
pub fn ensure_private_dir_for_uid(path: &Path, expected_uid: Option<u32>) -> Result<(), String> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => {
            return Err(format!(
                "failed to create private cache dir `{}`: {e}",
                path.display()
            ));
        }
    }
    validate_private_dir(path, expected_uid)
}

/// Ensures `parent/name` exists as a private mode-`0700` non-symlink directory
/// owned by `expected_uid` when provided.
pub fn ensure_private_subdir(
    parent: &Path,
    name: &str,
    expected_uid: Option<u32>,
) -> Result<PathBuf, String> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\\') {
        return Err(format!(
            "refusing unsafe subdir name `{name}` under `{}`",
            parent.display()
        ));
    }
    let dir = parent.join(name);
    ensure_private_dir_for_uid(&dir, expected_uid)?;
    Ok(dir)
}

/// Validates `logical_path` against traversal and stages `bytes` below `stage_root`.
pub fn stage_file(
    stage_root: &Path,
    logical_path: &str,
    bytes: &[u8],
    err_code: &str,
    help: &str,
) -> Result<(), Box<Diagnostic>> {
    validate_logical_path(logical_path)?;
    let rel_path = Path::new(logical_path);
    let mut cur = stage_root.to_path_buf();
    let mut components = rel_path.components().peekable();
    while let Some(comp) = components.next() {
        cur.push(comp);
        if components.peek().is_some() {
            match fs::symlink_metadata(&cur) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() || !meta.is_dir() {
                        return Err(bridge_error(
                            err_code,
                            format!(
                                "refusing unsafe staged directory `{}` for `{logical_path}`",
                                cur.display()
                            ),
                            help,
                        ));
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    fs::create_dir(&cur).map_err(|err| {
                        bridge_error(
                            err_code,
                            format!(
                                "failed to create staged directory for `{logical_path}`: {err}"
                            ),
                            help,
                        )
                    })?;
                }
                Err(e) => {
                    return Err(bridge_error(
                        err_code,
                        format!(
                            "failed to stat staged directory `{}` for `{logical_path}`: {e}",
                            cur.display()
                        ),
                        help,
                    ));
                }
            }
        }
    }
    if let Ok(meta) = fs::symlink_metadata(&cur) {
        if meta.file_type().is_symlink() {
            return Err(bridge_error(
                err_code,
                format!("refusing to overwrite symlink destination `{logical_path}`"),
                help,
            ));
        }
    }
    fs::write(&cur, bytes).map_err(|e| {
        bridge_error(
            err_code,
            format!("failed to stage `{logical_path}`: {e}"),
            help,
        )
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::{PermissionsExt, symlink};

    use crate::temp::{
        TempDirGuard, create_unique_private_dir, current_effective_uid, ensure_base_dir,
        ensure_private_dir, ensure_private_dir_for_uid, ensure_private_subdir, stage_file,
        validate_private_dir,
    };

    #[test]
    fn test_v2_w5_p2_temp_guard_lifecycle_and_uid() {
        let guard = TempDirGuard::new("w5-p2-guard").expect("create temp guard");
        let root = guard.path().to_path_buf();
        assert!(root.is_dir());
        assert_eq!(guard.join("sub.c"), root.join("sub.c"));

        #[cfg(unix)]
        {
            let mode = fs::symlink_metadata(&root)
                .expect("stat")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o700);
            assert!(current_effective_uid().is_some());
        }

        let nested_guard = TempDirGuard::new_in(&root, "nested").expect("nested guard");
        let nested_path = nested_guard.path().to_path_buf();
        assert!(nested_path.is_dir());
        drop(nested_guard);
        assert!(!nested_path.exists());

        let missing_parent = root.join("does-not-exist/child");
        assert!(create_unique_private_dir(&missing_parent, "fail").is_err());

        drop(guard);
        assert!(!root.exists());
    }

    #[test]
    fn test_v2_w5_p2_private_dir_and_subdir_validation() {
        let guard = TempDirGuard::new("w5-p2-priv").expect("temp guard");
        let root = guard.path();

        // Missing path rejected.
        assert!(validate_private_dir(&root.join("missing"), None).is_err());

        // Regular file rejected as base or private dir.
        let regular = root.join("file.txt");
        fs::write(&regular, b"x").expect("write file");
        assert!(validate_private_dir(&regular, None).is_err());
        assert!(ensure_base_dir(&regular, None).is_err());
        assert!(ensure_base_dir(&regular.join("child"), None).is_err());
        assert!(ensure_private_dir_for_uid(&regular.join("child"), None).is_err());

        // ensure_base_dir creates missing dir and accepts a shared 0o755 directory.
        let shared = root.join("shared");
        ensure_base_dir(&shared, None).expect("create shared base");
        #[cfg(unix)]
        {
            fs::set_permissions(&shared, fs::Permissions::from_mode(0o755)).expect("chmod 755");
            ensure_base_dir(&shared, current_effective_uid()).expect("0o755 base allowed");
            let wrong_uid = current_effective_uid().map(|u| u.wrapping_add(1));
            assert!(ensure_base_dir(&shared, wrong_uid).is_err());
            assert!(validate_private_dir(&shared, None).is_err());
        }

        // ensure_private_dir & ensure_private_subdir enforce single-component names and 0o700.
        let priv_dir = root.join("private");
        ensure_private_dir(&priv_dir).expect("create private dir");
        validate_private_dir(&priv_dir, current_effective_uid()).expect("validate private dir");

        for bad_name in ["", ".", "..", "a/b", "a\\b"] {
            assert!(
                ensure_private_subdir(root, bad_name, None).is_err(),
                "expected subdir rejection for {bad_name:?}"
            );
        }
        let sub = ensure_private_subdir(root, "cache-v1", current_effective_uid())
            .expect("create valid subdir");
        assert!(sub.is_dir());
        #[cfg(unix)]
        {
            let mode = fs::symlink_metadata(&sub)
                .expect("stat")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o700);
            let wrong_uid = current_effective_uid().map(|u| u.wrapping_add(1));
            assert!(validate_private_dir(&sub, wrong_uid).is_err());

            let link = root.join("link-dir");
            symlink(&sub, &link).expect("create symlink");
            assert!(validate_private_dir(&link, None).is_err());
            assert!(ensure_base_dir(&link, None).is_err());
            assert!(ensure_private_subdir(root, "link-dir", None).is_err());
        }
    }

    #[test]
    fn test_v2_w5_p2_stage_file_security_and_errors() {
        let guard = TempDirGuard::new("w5-p2-stage").expect("temp guard");
        let root = guard.path();

        // Happy path creates intermediate directories and writes bytes.
        stage_file(
            root,
            "src/nested/main.c",
            b"int main(void){return 0;}\n",
            "E-STAGE",
            "help",
        )
        .expect("stage nested file");
        assert_eq!(
            fs::read(root.join("src/nested/main.c")).expect("read staged"),
            b"int main(void){return 0;}\n"
        );

        // Path traversal and absolute path rejected.
        for bad in ["../escape.c", "/etc/passwd", "a/../../escape.c"] {
            assert!(
                stage_file(root, bad, b"x", "E-STAGE", "help").is_err(),
                "expected stage_file rejection for {bad:?}"
            );
        }

        // File occupying intermediate directory slot rejected.
        fs::write(root.join("blocker"), b"x").expect("write blocker");
        assert!(stage_file(root, "blocker/file.c", b"x", "E-STAGE", "help").is_err());

        // Writing over an existing directory fails cleanly.
        fs::create_dir(root.join("adir")).expect("mkdir adir");
        assert!(stage_file(root, "adir", b"x", "E-STAGE", "help").is_err());

        #[cfg(unix)]
        {
            let outside = TempDirGuard::new("w5-p2-outside").expect("outside guard");
            let sym_dir = root.join("symdir");
            symlink(outside.path(), &sym_dir).expect("symlink dir");
            assert!(stage_file(root, "symdir/evil.c", b"x", "E-STAGE", "help").is_err());

            let target_file = outside.path().join("victim.c");
            fs::write(&target_file, b"keep").expect("write victim");
            let sym_file = root.join("sym.c");
            symlink(&target_file, &sym_file).expect("symlink file");
            assert!(stage_file(root, "sym.c", b"overwrite", "E-STAGE", "help").is_err());
            assert_eq!(fs::read(&target_file).expect("read victim"), b"keep");
        }
    }
}

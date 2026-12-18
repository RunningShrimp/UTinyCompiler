use sha2::{Digest, Sha256};

use crate::diagnostic::{Diagnostic, DiagnosticResult};

#[derive(Debug, Clone)]
pub struct CapturedFile {
    pub logical_path: String,
    pub bytes: Vec<u8>,
    pub digest: String,
}

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub id: String,
    pub files: Vec<CapturedFile>,
    pub diagnostics: Vec<Diagnostic>,
}

impl Snapshot {
    pub fn from_files(
        language_profile: &str,
        target: &str,
        mut files: Vec<CapturedFile>,
    ) -> DiagnosticResult<Self> {
        files.sort_by(|left, right| {
            left.logical_path
                .as_bytes()
                .cmp(right.logical_path.as_bytes())
        });

        let mut hasher = Sha256::new();
        encode(&mut hasher, "utiny.snapshot.v1");
        encode(&mut hasher, language_profile);
        encode(&mut hasher, target);
        for file in &files {
            encode(&mut hasher, &file.logical_path);
            encode(&mut hasher, &file.digest);
        }

        let id = format!("sha256:{:x}", hasher.finalize());
        let diagnostics = files
            .iter()
            .filter(|file| std::str::from_utf8(&file.bytes).is_err())
            .map(|file| {
                *Diagnostic::project_config(
                    "E-INPUT-UTF8",
                    format!("source file is not valid UTF-8: {}", file.logical_path),
                    "save the listed source files as UTF-8 and retry",
                )
            })
            .collect();

        Ok(Self {
            id,
            files,
            diagnostics,
        })
    }
}

pub fn digest_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("sha256:{:x}", hasher.finalize())
}

fn encode(hasher: &mut Sha256, value: &str) {
    let bytes = value.as_bytes();
    hasher.update((bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
}

/// Identity of the running compiler executable. Every cache key MUST mix this
/// in (W5-U, SPEC-INC-001 AC-INC-05) so that entries produced by different
/// compiler builds never hit each other. Computed at most once per process.
pub fn compiler_identity() -> String {
    static IDENTITY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    IDENTITY.get_or_init(compute_compiler_identity).clone()
}

/// Uncached form of [`compiler_identity`]. If the executable cannot be stat'ed
/// the identity is unique to this process, so nothing can be hit.
pub fn compute_compiler_identity() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|path| executable_identity(&path).ok())
        .unwrap_or_else(|| {
            format!(
                "exe-unreadable:{}:{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |since| since.as_nanos())
            )
        })
}

/// Length and modification time of the executable at `path`: one `stat`, no
/// file read, the same trade-off as ccache's default `compiler_check = mtime`.
/// A rebuilt or replaced executable always gets a new identity. Hashing the
/// whole file instead costs about 750 ms per process start in a debug build
/// and grows with the binary.
pub fn executable_identity(path: &std::path::Path) -> std::io::Result<String> {
    let metadata = std::fs::metadata(path)?;
    let mtime = metadata
        .modified()?
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    Ok(format!("exe:{}:{mtime}", metadata.len()))
}

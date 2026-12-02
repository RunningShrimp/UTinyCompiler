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

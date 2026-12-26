//! Pure source file snapshots, typed source IDs, spans, and line indices.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::diagnostic::{Diagnostic, DiagnosticLocation, DiagnosticResult};
use crate::hash::{sha256_prefixed, sha256_write_field};

/// Typed index referencing a source file within a compilation unit table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SourceId(pub u32);

/// Byte-offset span within a logical source file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SourceSpan {
    pub file: String,
    pub start: usize,
    pub end: usize,
}

/// Concise alias used by v2/v3 narrow-waist APIs.
pub type Span = SourceSpan;

/// Precomputed line-start byte offsets for O(log N) byte-to-line/column lookup.
#[derive(Debug, Clone)]
pub struct LineIndex {
    line_starts: Vec<usize>,
    source_len: usize,
}

impl LineIndex {
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(source: &str) -> Self {
        let mut line_starts = vec![0];
        for (idx, b) in source.bytes().enumerate() {
            if b == b'\n' {
                line_starts.push(idx + 1);
            }
        }
        Self {
            line_starts,
            source_len: source.len(),
        }
    }

    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }

    pub fn line_col(&self, source: &str, byte_offset: usize) -> (usize, usize) {
        let clamped = clamp_to_char_boundary(source, byte_offset.min(self.source_len));
        let line_idx = match self.line_starts.binary_search(&clamped) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        };
        let line_start = self.line_starts[line_idx];
        let col = source
            .get(line_start..clamped)
            .map(|s| s.chars().count())
            .unwrap_or(0);
        (line_idx + 1, col + 1)
    }

    pub fn location(&self, source: &str, start: usize, end: usize) -> DiagnosticLocation {
        let end_norm = end.max(start);
        let (line, column) = self.line_col(source, start);
        let (end_line, end_column) = self.line_col(source, end_norm);
        DiagnosticLocation {
            line,
            column,
            end_line,
            end_column,
        }
    }

    pub fn line_text<'a>(&self, source: &'a str, line_1based: usize) -> Option<&'a str> {
        if line_1based == 0 || line_1based > self.line_starts.len() {
            return None;
        }
        let start = self.line_starts[line_1based - 1];
        let end = if line_1based < self.line_starts.len() {
            self.line_starts[line_1based]
        } else {
            source.len()
        };
        let slice = source.get(start..end)?;
        Some(slice.trim_end_matches(&['\r', '\n'][..]))
    }
}

fn clamp_to_char_boundary(source: &str, mut offset: usize) -> usize {
    if offset > source.len() {
        offset = source.len();
    }
    while offset > 0 && !source.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

/// Captured immutable contents of one logical source or header file.
#[derive(Debug, Clone)]
pub struct CapturedFile {
    pub logical_path: String,
    pub bytes: Vec<u8>,
    pub digest: String,
}

/// Deterministic immutable snapshot of all inputs for a compilation.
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
        sha256_write_field(&mut hasher, "utiny.snapshot.v1");
        sha256_write_field(&mut hasher, language_profile);
        sha256_write_field(&mut hasher, target);
        for file in &files {
            sha256_write_field(&mut hasher, &file.logical_path);
            sha256_write_field(&mut hasher, &file.digest);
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

/// Returns the canonical `"sha256:<64-hex>"` digest of `bytes`.
pub fn digest_bytes(bytes: &[u8]) -> String {
    sha256_prefixed(bytes)
}

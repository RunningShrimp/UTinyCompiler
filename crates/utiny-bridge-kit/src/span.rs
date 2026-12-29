//! UTF-8-safe line/column to byte-offset mapping, span clamping, and reported
//! file path normalization shared across bridge diagnostic parsers.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use utiny_base::source::SourceSpan;

/// Floors `idx` to a valid UTF-8 char boundary in `src`.
pub fn floor_char_boundary(src: &str, idx: usize) -> usize {
    let mut i = idx.min(src.len());
    while i > 0 && !src.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Ceils `idx` to a valid UTF-8 char boundary in `src`.
pub fn ceil_char_boundary(src: &str, idx: usize) -> usize {
    let mut i = idx.min(src.len());
    while i < src.len() && !src.is_char_boundary(i) {
        i += 1;
    }
    i
}

/// Advances from `start` to the next UTF-8 char boundary in `src`.
pub fn next_char_boundary(src: &str, start: usize) -> usize {
    let mut end = start.saturating_add(1).min(src.len());
    while end < src.len() && !src.is_char_boundary(end) {
        end += 1;
    }
    end
}

/// Converts a 1-based line number and 1-based UTF-8 byte column (as emitted by
/// Go `token.Position` and `clang++`) into a valid UTF-8 byte offset in `src`.
pub fn line_col_to_byte_1based(src: &str, line: usize, col: usize) -> usize {
    if line == 0 {
        return 0;
    }
    let mut cur_line = 1usize;
    let mut line_start = 0usize;
    for (idx, b) in src.bytes().enumerate() {
        if cur_line == line {
            line_start = idx;
            break;
        }
        if b == b'\n' {
            cur_line += 1;
            line_start = idx + 1;
        }
    }
    if cur_line < line {
        return src.len();
    }
    let tail = &src[line_start..];
    let line_end = tail.find('\n').map_or(src.len(), |off| line_start + off);
    if col <= 1 {
        return line_start;
    }
    let raw = line_start + (col - 1).min(line_end - line_start);
    let pos = floor_char_boundary(src, raw);
    pos.max(line_start)
}

/// Converts a 1-based line number and 0-based UTF-8 byte column offset (as
/// emitted by CPython's `ast` module) into a valid UTF-8 byte offset in `src`.
pub fn line_col_to_byte_0based(src: &str, line: Option<u64>, col: Option<u64>) -> usize {
    let target_line = usize::try_from(line.unwrap_or(1).max(1)).unwrap_or(usize::MAX);
    let col_off = usize::try_from(col.unwrap_or(0)).unwrap_or(usize::MAX);
    let mut line_start = 0usize;
    let mut cur_line = 1usize;
    let bytes = src.as_bytes();
    while cur_line < target_line && line_start < bytes.len() {
        match bytes[line_start..].iter().position(|&b| b == b'\n') {
            Some(rel) => {
                line_start += rel + 1;
                cur_line += 1;
            }
            None => return src.len(),
        }
    }
    let line_end = bytes[line_start..]
        .iter()
        .position(|&b| b == b'\n')
        .map_or(bytes.len(), |rel| line_start + rel);
    let raw = line_start.saturating_add(col_off).min(line_end);
    floor_char_boundary(src, raw)
}

/// Clamps `(start, end)` to valid UTF-8 char boundaries in `src`, expanding an
/// empty span to cover one Unicode scalar value when not at EOF.
pub fn clamp_span(src: &str, start: usize, end: usize) -> (usize, usize) {
    let s = floor_char_boundary(src, start);
    let mut e = ceil_char_boundary(src, end.max(s));
    if e == s && s < src.len() {
        e = next_char_boundary(src, s);
    }
    (s, e)
}

/// Builds a clamped `SourceSpan` from `sources`, preserving `(start, end)` when
/// the file text is absent.
pub fn clamp_source_span(
    file: String,
    start: usize,
    end: usize,
    sources: &BTreeMap<String, String>,
) -> SourceSpan {
    let (s, e) = match sources.get(&file) {
        Some(src) => clamp_span(src, start, end),
        None => (start, end.max(start)),
    };
    SourceSpan {
        file,
        start: s,
        end: e,
    }
}

/// Maps 1-based `(line, col)` in `file_contents[&file]` to a clamped `SourceSpan`.
pub fn line_col_to_span(
    file: String,
    line: usize,
    col: usize,
    file_contents: &BTreeMap<String, String>,
) -> SourceSpan {
    let Some(src) = file_contents.get(&file) else {
        return SourceSpan {
            file,
            start: 0,
            end: 0,
        };
    };
    let pos = line_col_to_byte_1based(src, line, col);
    let (start, end) = clamp_span(src, pos, pos);
    SourceSpan { file, start, end }
}

/// Maps 1-based `(line_1based, col_1based)` in `src` to a `SourceSpan` covering
/// the ASCII identifier token or single UTF-8 scalar at that position.
pub fn token_span_at_line_col(
    file: String,
    src: &str,
    line_1based: usize,
    col_1based: usize,
) -> SourceSpan {
    if line_1based == 0 {
        return SourceSpan {
            file,
            start: 0,
            end: 0,
        };
    }
    let start = line_col_to_byte_1based(src, line_1based, col_1based);
    let bytes = src.as_bytes();
    let mut end = start;
    if end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
        while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
            end += 1;
        }
    } else if end < bytes.len() && bytes[end] != b'\n' {
        end = next_char_boundary(src, end);
    }
    SourceSpan { file, start, end }
}

/// Converts a reported tool file path to a workspace-relative slash path,
/// stripping `stage_root` (direct or canonicalized) when present.
pub fn normalize_reported_file(raw: &str, stage_root: &Path) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let path = Path::new(trimmed);
    if let Ok(rel) = path.strip_prefix(stage_root) {
        return rel.to_string_lossy().replace('\\', "/");
    }
    if let Ok(canon_stage) = fs::canonicalize(stage_root) {
        if let Ok(canon_file) = fs::canonicalize(path) {
            if let Ok(rel) = canon_file.strip_prefix(&canon_stage) {
                return rel.to_string_lossy().replace('\\', "/");
            }
        }
    }
    trimmed.trim_start_matches("./").replace('\\', "/")
}

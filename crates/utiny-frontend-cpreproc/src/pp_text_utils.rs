//! Shared text-level helpers for the C preprocessor: string/char literal
//! skipping, macro argument parsing, `defined()` resolution and comment
//! stripping/splicing.

use super::*;

/// Replaces every standalone `__COUNTER__` word in `text` with successive
/// counter values (GNU builtin: evaluated even inside `##` paste operands).
pub(crate) fn replace_counter_words(text: &str, counter: &mut u32) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let s = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let w = &text[s..i];
            if w == "__COUNTER__" {
                out.push_str(&counter.to_string());
                *counter += 1;
            } else {
                out.push_str(w);
            }
            continue;
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

/// Skip one string/char literal whose opening quote is at `bytes[i]`,
/// returning the index just past the closing quote.
pub(crate) fn skip_quoted(bytes: &[u8], mut i: usize) -> usize {
    let quote = bytes[i];
    i += 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        let closed = bytes[i] == quote;
        i += 1;
        if closed {
            break;
        }
    }
    i
}

pub(crate) fn parse_macro_args(input: &str, mut i: usize) -> Option<(Vec<String>, usize)> {
    let bytes = input.as_bytes();
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut depth = 0_usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let s = i;
            i = skip_quoted(bytes, i);
            cur.push_str(&input[s..i]);
            continue;
        }
        match b {
            b'(' => {
                depth += 1;
                cur.push('(');
            }
            b')' if depth == 0 => {
                if !cur.trim().is_empty() || !args.is_empty() {
                    args.push(cur.trim().to_owned());
                }
                return Some((args, i + 1));
            }
            b')' => {
                depth -= 1;
                cur.push(')');
            }
            b',' if depth == 0 => {
                args.push(cur.trim().to_owned());
                cur.clear();
            }
            _ => cur.push(b as char),
        }
        i += 1;
    }
    None
}

pub(crate) fn resolve_defined_ops(raw: &str, macros: &BTreeMap<String, MacroDef>) -> String {
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &raw[start..i];
            if word == "defined" {
                let mut j = i;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                let has_paren = j < bytes.len() && bytes[j] == b'(';
                if has_paren {
                    j += 1;
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                }
                let id_start = j;
                while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                    j += 1;
                }
                let name = &raw[id_start..j];
                if has_paren {
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < bytes.len() && bytes[j] == b')' {
                        j += 1;
                    }
                }
                out.push(if macros.contains_key(name) { '1' } else { '0' });
                i = j;
                continue;
            }
            out.push_str(word);
        } else {
            out.push(bytes[i] as char);
            i += 1;
        }
    }
    out
}

/// True when `line` opens a block comment outside string/char literals with
/// no closing `*/` on the same line. Normal comments are blanked by
/// [`strip_comments_and_splice`], so a surviving opener belongs to a kept
/// "fallthrough" marker comment.
pub(crate) fn opens_kept_comment(line: &str) -> bool {
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'"' || b[i] == b'\'' {
            let quote = b[i];
            i += 1;
            while i < b.len() && b[i] != quote {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            i += 1;
            continue;
        }
        if b[i] == b'/' && b.get(i + 1) == Some(&b'/') {
            return false;
        }
        if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
            let rest = &b[i + 2..];
            let mut k = 0;
            while k + 1 < rest.len() {
                if rest[k] == b'*' && rest[k + 1] == b'/' {
                    return false;
                }
                k += 1;
            }
            return true;
        }
        i += 1;
    }
    false
}
pub(crate) fn strip_comments_and_splice(src: &str) -> String {
    // 1. Line splicing: remove `\\\n` and `\\\r\n`
    let mut spliced = String::with_capacity(src.len());
    let bytes = src.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && bytes.get(i + 1) == Some(&b'\n') {
            i += 2;
            continue;
        }
        if bytes[i] == b'\\' && bytes.get(i + 1) == Some(&b'\r') && bytes.get(i + 2) == Some(&b'\n')
        {
            i += 3;
            continue;
        }
        if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
            spliced.push('\n');
            i += 2;
            continue;
        }
        spliced.push(bytes[i] as char);
        i += 1;
    }

    // 2. Strip // and /* */ comments preserving newlines outside string/char literals
    let mut out = String::with_capacity(spliced.len());
    let b = spliced.as_bytes();
    let mut j = 0;
    while j < b.len() {
        if b[j] == b'"' || b[j] == b'\'' {
            let q = b[j];
            out.push(q as char);
            j += 1;
            while j < b.len() {
                if b[j] == b'\\' && j + 1 < b.len() {
                    out.push('\\');
                    out.push(b[j + 1] as char);
                    j += 2;
                    continue;
                }
                out.push(b[j] as char);
                let c = b[j];
                j += 1;
                if c == q {
                    break;
                }
            }
            continue;
        }
        if b[j] == b'/' && b.get(j + 1) == Some(&b'/') {
            let start = j;
            j += 2;
            while j < b.len() && b[j] != b'\n' {
                j += 1;
            }
            let comment = &spliced[start..j];
            if comment.to_ascii_lowercase().contains("fallthrough") {
                out.push_str(comment);
            } else {
                for _ in start..j {
                    out.push(' ');
                }
            }
            continue;
        }
        if b[j] == b'/' && b.get(j + 1) == Some(&b'*') {
            let start = j;
            j += 2;
            while j < b.len() {
                if b[j] == b'*' && b.get(j + 1) == Some(&b'/') {
                    j += 2;
                    break;
                }
                j += 1;
            }
            let comment = &spliced[start..j];
            if comment.to_ascii_lowercase().contains("fallthrough") {
                out.push_str(comment);
            } else {
                for &ch in &b[start..j] {
                    if ch == b'\n' {
                        out.push('\n');
                    } else {
                        out.push(' ');
                    }
                }
            }
            continue;
        }
        out.push(b[j] as char);
        j += 1;
    }
    out
}

pub(crate) fn split_first_word(s: &str) -> (&str, &str) {
    let end = s
        .bytes()
        .position(|b| !(b.is_ascii_alphanumeric() || b == b'_'))
        .unwrap_or(s.len());
    (&s[..end], &s[end..])
}

pub(crate) fn normalize_rel_path(path: &Path) -> String {
    let mut parts: Vec<String> = Vec::new();
    for comp in path.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                parts.pop();
            }
            std::path::Component::Normal(s) => {
                parts.push(s.to_string_lossy().into_owned());
            }
            _ => {}
        }
    }
    parts.join("/")
}

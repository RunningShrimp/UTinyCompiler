//! Lexical `#include` scanner, `extern "C"` ABI surface extractor, ABI-CC-10
//! unwind boundary validator, and conservative intra-procedural use-after-move
//! detector for C++ bridge translation units.

use std::collections::{BTreeMap, BTreeSet};

use utiny_base::diagnostic::{Diagnostic, RelatedSpan, SourceSpan};
use utiny_base::source::Snapshot;
use utiny_frontend_spi::spi::{BridgeAbiFunc, BridgeAbiSurface, BridgeAbiType};

#[derive(Debug, Clone, PartialEq, Eq)]
enum TokKind {
    Ident(String),
    Str(String),
    Punct(char),
}

#[derive(Debug, Clone)]
struct Tok {
    kind: TokKind,
    start: usize,
    end: usize,
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn try_scan_raw_string(bytes: &[u8], src: &str, start: usize) -> Option<(String, usize)> {
    let mut j = start;
    // Optional encoding prefix: u8, u, U, L.
    if bytes.get(j) == Some(&b'u') && bytes.get(j + 1) == Some(&b'8') {
        j += 2;
    } else if matches!(bytes.get(j), Some(b'u' | b'U' | b'L')) {
        j += 1;
    }
    if bytes.get(j) != Some(&b'R') || bytes.get(j + 1) != Some(&b'"') {
        return None;
    }
    j += 2;
    let delim_start = j;
    while j < bytes.len() && bytes[j] != b'(' {
        if bytes[j] == b'\n' || bytes[j] == b'\\' || bytes[j].is_ascii_whitespace() {
            return None;
        }
        j += 1;
    }
    if j >= bytes.len() {
        return None;
    }
    let delim = &bytes[delim_start..j];
    j += 1;
    let content_start = j;
    while j < bytes.len() {
        if bytes[j] == b')'
            && bytes.len() > j + 1 + delim.len()
            && &bytes[j + 1..j + 1 + delim.len()] == delim
            && bytes[j + 1 + delim.len()] == b'"'
        {
            let content = src[content_start..j].to_owned();
            return Some((content, j + 2 + delim.len()));
        }
        j += 1;
    }
    Some((src[content_start..].to_owned(), bytes.len()))
}

fn try_scan_quoted_string(bytes: &[u8], src: &str, start: usize) -> Option<(String, usize)> {
    let mut j = start;
    if bytes.get(j) == Some(&b'u') && bytes.get(j + 1) == Some(&b'8') {
        j += 2;
    } else if matches!(bytes.get(j), Some(b'u' | b'U' | b'L')) {
        j += 1;
    }
    if bytes.get(j) != Some(&b'"') {
        return None;
    }
    j += 1;
    let mut val = String::new();
    while j < bytes.len() {
        let ch = src[j..].chars().next()?;
        if ch == '\\' {
            j += 1;
            if j < bytes.len() {
                let esc = src[j..].chars().next()?;
                val.push(match esc {
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    '\\' => '\\',
                    '"' => '"',
                    '\'' => '\'',
                    '0' => '\0',
                    other => other,
                });
                j += esc.len_utf8();
            }
            continue;
        }
        if ch == '"' {
            return Some((val, j + 1));
        }
        val.push(ch);
        j += ch.len_utf8();
    }
    Some((val, bytes.len()))
}

fn skip_char_literal(bytes: &[u8], start: usize) -> usize {
    let mut j = start;
    if bytes.get(j) == Some(&b'u') && bytes.get(j + 1) == Some(&b'8') {
        j += 2;
    } else if matches!(bytes.get(j), Some(b'u' | b'U' | b'L')) {
        j += 1;
    }
    if bytes.get(j) != Some(&b'\'') {
        return start;
    }
    j += 1;
    while j < bytes.len() {
        if bytes[j] == b'\\' {
            j = (j + 2).min(bytes.len());
            continue;
        }
        if bytes[j] == b'\'' {
            return j + 1;
        }
        j += 1;
    }
    bytes.len()
}

/// Tokenizes C++ source skipping comments, string/raw-string/char literals, and
/// preprocessor directive lines (other than collecting them via `extract_cpp_includes`).
fn lex_cpp(src: &str) -> Vec<Tok> {
    let bytes = src.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    let mut at_line_start = true;
    let mut out = Vec::new();

    while i < n {
        let b = bytes[i];
        if b == b'\n' {
            at_line_start = true;
            i += 1;
            continue;
        }
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < n && bytes[i + 1] == b'/' {
            i = skip_line_comment(bytes, i + 2);
            continue;
        }
        if b == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < n && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    at_line_start = true;
                }
                i += 1;
            }
            i = (i + 2).min(n);
            continue;
        }
        if at_line_start && b == b'#' {
            i = skip_directive_line(bytes, i + 1);
            continue;
        }
        if let Some((val, end)) = try_scan_raw_string(bytes, src, i) {
            out.push(Tok {
                kind: TokKind::Str(val),
                start: i,
                end,
            });
            i = end;
            at_line_start = false;
            continue;
        }
        if let Some((val, end)) = try_scan_quoted_string(bytes, src, i) {
            out.push(Tok {
                kind: TokKind::Str(val),
                start: i,
                end,
            });
            i = end;
            at_line_start = false;
            continue;
        }
        let after_ch = skip_char_literal(bytes, i);
        if after_ch > i {
            i = after_ch;
            at_line_start = false;
            continue;
        }
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < n && is_ident_continue(bytes[i]) {
                i += 1;
            }
            out.push(Tok {
                kind: TokKind::Ident(src[start..i].to_owned()),
                start,
                end: i,
            });
            at_line_start = false;
            continue;
        }
        // Skip digit sequences cleanly so `0x10`, `1'000`, `42u` do not emit spurious idents.
        if b.is_ascii_digit() {
            i += 1;
            while i < n && (is_ident_continue(bytes[i]) || bytes[i] == b'\'') {
                i += 1;
            }
            at_line_start = false;
            continue;
        }
        if b >= 0x80 {
            let ch = src[i..].chars().next().unwrap_or('\0');
            i += ch.len_utf8().max(1);
            at_line_start = false;
            continue;
        }
        out.push(Tok {
            kind: TokKind::Punct(b as char),
            start: i,
            end: i + 1,
        });
        i += 1;
        at_line_start = false;
    }

    out
}

fn line_continuation_len(bytes: &[u8], i: usize) -> usize {
    if bytes.get(i) == Some(&b'\\') {
        if bytes.get(i + 1) == Some(&b'\n') {
            return 2;
        }
        if bytes.get(i + 1) == Some(&b'\r') && bytes.get(i + 2) == Some(&b'\n') {
            return 3;
        }
    }
    0
}

fn skip_line_comment(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        let cont = line_continuation_len(bytes, i);
        if cont > 0 {
            i += cont;
            continue;
        }
        if bytes[i] == b'\n' {
            break;
        }
        i += 1;
    }
    i
}

fn skip_directive_line(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        let cont = line_continuation_len(bytes, i);
        if cont > 0 {
            i += cont;
            continue;
        }
        if bytes[i] == b'\n' {
            break;
        }
        i += 1;
    }
    i
}

fn skip_hws_and_cont(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        if bytes[i] == b' ' || bytes[i] == b'\t' || bytes[i] == b'\r' {
            i += 1;
            continue;
        }
        let cont = line_continuation_len(bytes, i);
        if cont > 0 {
            i += cont;
            continue;
        }
        break;
    }
    i
}

/// Offline, zero-subprocess scanner for C++ `#include "..."` / `#include <...>` directives,
/// ignoring `//`, `/* ... */`, normal strings, and raw string literals.
pub fn extract_cpp_includes(src: &str) -> Vec<(String, bool)> {
    let bytes = src.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    let mut at_line_start = true;
    let mut out = Vec::new();

    while i < n {
        let b = bytes[i];
        if b == b'\n' {
            at_line_start = true;
            i += 1;
            continue;
        }
        if b == b' ' || b == b'\t' || b == b'\r' {
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < n && bytes[i + 1] == b'/' {
            i = skip_line_comment(bytes, i + 2);
            continue;
        }
        if b == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < n && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    at_line_start = true;
                }
                i += 1;
            }
            i = (i + 2).min(n);
            continue;
        }
        if at_line_start && b == b'#' {
            let j = skip_hws_and_cont(bytes, i + 1);
            if src[j..].starts_with("include") {
                let after_kw = j + "include".len();
                let next_ok = bytes.get(after_kw).is_some_and(|c| {
                    *c == b' ' || *c == b'\t' || *c == b'"' || *c == b'<' || *c == b'\\'
                });
                if next_ok {
                    let k = skip_hws_and_cont(bytes, after_kw);
                    let quote_pair = match bytes.get(k) {
                        Some(b'"') => Some((b'"', false)),
                        Some(b'<') => Some((b'>', true)),
                        _ => None,
                    };
                    if let Some((close, is_system)) = quote_pair {
                        let mut end = k + 1;
                        let mut inc = String::new();
                        while end < n && bytes[end] != close && bytes[end] != b'\n' {
                            let cont = line_continuation_len(bytes, end);
                            if cont > 0 {
                                end += cont;
                                continue;
                            }
                            let ch = src[end..].chars().next().unwrap_or('\0');
                            inc.push(ch);
                            end += ch.len_utf8().max(1);
                        }
                        if end < n && bytes[end] == close && !inc.trim().is_empty() {
                            out.push((inc.trim().to_owned(), is_system));
                        }
                    }
                }
            }
            i = skip_directive_line(bytes, i + 1);
            continue;
        }
        if let Some((_, end)) = try_scan_raw_string(bytes, src, i) {
            i = end;
            at_line_start = false;
            continue;
        }
        if let Some((_, end)) = try_scan_quoted_string(bytes, src, i) {
            i = end;
            at_line_start = false;
            continue;
        }
        let after_ch = skip_char_literal(bytes, i);
        if after_ch > i {
            i = after_ch;
            at_line_start = false;
            continue;
        }
        if is_ident_start(b) {
            i += 1;
            while i < n && is_ident_continue(bytes[i]) {
                i += 1;
            }
            at_line_start = false;
            continue;
        }
        let ch = src[i..].chars().next().unwrap_or('\0');
        i += ch.len_utf8().max(1);
        at_line_start = false;
    }

    out
}

#[derive(Clone, Copy)]
struct TargetIntWidths {
    ptr_is_32: bool,
    long_is_32: bool,
}

fn target_int_widths(target_triple: &str) -> TargetIntWidths {
    let lower = target_triple.to_ascii_lowercase();
    if let Some(spec) = utiny_abi::TargetSpec::from_triple(target_triple) {
        let ptr_is_32 = spec.pointer_width == 4;
        return TargetIntWidths {
            ptr_is_32,
            long_is_32: ptr_is_32 || lower.contains("windows") || lower.contains("mingw"),
        };
    }
    let arch = lower.split('-').next().unwrap_or("");
    let ptr_is_32 = matches!(
        arch,
        "wasm32" | "i686" | "i586" | "i486" | "i386" | "arm" | "armv7" | "riscv32"
    ) || arch.starts_with("wasm32")
        || arch.starts_with("riscv32");
    let is_windows =
        lower.contains("-windows-") || lower.ends_with("-windows") || lower.contains("mingw");
    TargetIntWidths {
        ptr_is_32,
        long_is_32: ptr_is_32 || is_windows,
    }
}

fn is_punct(tok: Option<&Tok>, ch: char) -> bool {
    matches!(tok.map(|t| &t.kind), Some(TokKind::Punct(c)) if *c == ch)
}

fn is_ident(tok: Option<&Tok>, name: &str) -> bool {
    matches!(tok.map(|t| &t.kind), Some(TokKind::Ident(s)) if s == name)
}

fn skip_balanced(toks: &[Tok], start: usize, open: char, close: char) -> usize {
    let mut depth = 0usize;
    let mut i = start;
    while i < toks.len() {
        if is_punct(toks.get(i), open) {
            depth += 1;
        } else if is_punct(toks.get(i), close) {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return i + 1;
            }
        }
        i += 1;
    }
    toks.len()
}

fn map_cpp_type_tokens(
    toks: &[Tok],
    target_triple: &str,
    is_return: bool,
) -> Option<BridgeAbiType> {
    if toks.is_empty() {
        return None;
    }
    let mut has_ptr = false;
    let mut idents: Vec<&str> = Vec::new();
    let mut i = 0usize;
    while i < toks.len() {
        match &toks[i].kind {
            TokKind::Punct('*') | TokKind::Punct('&') => has_ptr = true,
            TokKind::Punct(':') if is_punct(toks.get(i + 1), ':') => {
                // Skip `std::` / `::` namespace qualifier prefix.
                if idents.last().copied() == Some("std") {
                    idents.pop();
                }
                i += 1;
            }
            TokKind::Punct('<') => {
                i = skip_balanced(toks, i, '<', '>');
                continue;
            }
            TokKind::Ident(id) => {
                if matches!(
                    id.as_str(),
                    "const"
                        | "volatile"
                        | "restrict"
                        | "__restrict"
                        | "__restrict__"
                        | "inline"
                        | "constexpr"
                        | "consteval"
                        | "static"
                        | "extern"
                        | "struct"
                        | "class"
                        | "enum"
                        | "typename"
                        | "noexcept"
                ) {
                    i += 1;
                    continue;
                }
                idents.push(id.as_str());
            }
            _ => {}
        }
        i += 1;
    }
    if has_ptr {
        return Some(BridgeAbiType {
            key: "ptr".to_owned(),
            c_spelling: "void *".to_owned(),
        });
    }
    if idents.is_empty() {
        return None;
    }
    let widths = target_int_widths(target_triple);
    let joined = idents.join(" ");
    let (key, c_spelling) = match joined.as_str() {
        "void" => {
            if is_return {
                return None;
            }
            return Some(BridgeAbiType {
                key: "void".to_owned(),
                c_spelling: "void".to_owned(),
            });
        }
        "bool" => ("i1", "bool"),
        "char" => ("i8", "char"),
        "signed char" | "int8_t" => ("i8", "int8_t"),
        "unsigned char" | "uint8_t" => ("i8", "uint8_t"),
        "short" | "short int" | "signed short" | "signed short int" | "int16_t" => {
            ("i16", "int16_t")
        }
        "unsigned short" | "unsigned short int" | "uint16_t" => ("i16", "uint16_t"),
        "int" | "signed" | "signed int" | "int32_t" => ("i32", "int32_t"),
        "unsigned" | "unsigned int" | "uint32_t" => ("i32", "uint32_t"),
        "long" | "long int" | "signed long" | "signed long int" => {
            if widths.long_is_32 {
                ("i32", "int32_t")
            } else {
                ("i64", "int64_t")
            }
        }
        "unsigned long" | "unsigned long int" => {
            if widths.long_is_32 {
                ("i32", "uint32_t")
            } else {
                ("i64", "uint64_t")
            }
        }
        "long long" | "long long int" | "signed long long" | "signed long long int" | "int64_t" => {
            ("i64", "int64_t")
        }
        "unsigned long long" | "unsigned long long int" | "uint64_t" => ("i64", "uint64_t"),
        "size_t" | "uintptr_t" => {
            if widths.ptr_is_32 {
                ("i32", "uint32_t")
            } else {
                ("i64", "uint64_t")
            }
        }
        "ssize_t" | "ptrdiff_t" | "intptr_t" => {
            if widths.ptr_is_32 {
                ("i32", "int32_t")
            } else {
                ("i64", "int64_t")
            }
        }
        "float" => ("f32", "float"),
        "double" => ("f64", "double"),
        other => {
            return Some(BridgeAbiType {
                key: other.to_owned(),
                c_spelling: other.to_owned(),
            });
        }
    };
    Some(BridgeAbiType {
        key: key.to_owned(),
        c_spelling: c_spelling.to_owned(),
    })
}

fn parse_cpp_params(toks: &[Tok], target_triple: &str) -> Vec<BridgeAbiType> {
    let trimmed = toks;
    if trimmed.is_empty() || (trimmed.len() == 1 && is_ident(trimmed.first(), "void")) {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut angle = 0usize;
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut brace = 0usize;
    for i in 0..=trimmed.len() {
        let sep = i == trimmed.len()
            || (angle == 0
                && paren == 0
                && bracket == 0
                && brace == 0
                && is_punct(trimmed.get(i), ','));
        if !sep {
            if let Some(t) = trimmed.get(i) {
                match t.kind {
                    TokKind::Punct('<') => angle += 1,
                    TokKind::Punct('>') => angle = angle.saturating_sub(1),
                    TokKind::Punct('(') => paren += 1,
                    TokKind::Punct(')') => paren = paren.saturating_sub(1),
                    TokKind::Punct('[') => bracket += 1,
                    TokKind::Punct(']') => bracket = bracket.saturating_sub(1),
                    TokKind::Punct('{') => brace += 1,
                    TokKind::Punct('}') => brace = brace.saturating_sub(1),
                    _ => {}
                }
            }
            continue;
        }
        let mut slice = &trimmed[start..i];
        start = i + 1;
        if slice.is_empty() || slice.iter().all(|t| is_punct(Some(t), '.')) {
            continue;
        }
        // Drop default argument `= ...`.
        if let Some(eq_idx) = slice.iter().position(|t| is_punct(Some(t), '=')) {
            slice = &slice[..eq_idx];
        }
        // Drop trailing parameter name if it is not a type keyword.
        if slice.len() >= 2 {
            if let Some(TokKind::Ident(last)) = slice.last().map(|t| &t.kind) {
                let is_type_kw = matches!(
                    last.as_str(),
                    "void"
                        | "bool"
                        | "char"
                        | "wchar_t"
                        | "char8_t"
                        | "char16_t"
                        | "char32_t"
                        | "auto"
                        | "short"
                        | "int"
                        | "long"
                        | "signed"
                        | "unsigned"
                        | "float"
                        | "double"
                        | "const"
                        | "volatile"
                        | "int8_t"
                        | "uint8_t"
                        | "int16_t"
                        | "uint16_t"
                        | "int32_t"
                        | "uint32_t"
                        | "int64_t"
                        | "uint64_t"
                        | "size_t"
                        | "ssize_t"
                        | "ptrdiff_t"
                        | "intptr_t"
                        | "uintptr_t"
                );
                let prev_is_colons = slice.len() >= 2 && is_punct(slice.get(slice.len() - 2), ':');
                if !is_type_kw && !prev_is_colons {
                    slice = &slice[..slice.len() - 1];
                }
            }
        }
        if let Some(ty) = map_cpp_type_tokens(slice, target_triple, false) {
            out.push(ty);
        }
    }
    out
}

#[derive(Default)]
struct CppItemAttrs {
    is_static: bool,
    is_hidden: bool,
    is_weak: bool,
}

fn consume_attrs(toks: &[Tok], mut idx: usize, attrs: &mut CppItemAttrs) -> usize {
    loop {
        if is_ident(toks.get(idx), "__attribute__") && is_punct(toks.get(idx + 1), '(') {
            let end = skip_balanced(toks, idx + 1, '(', ')');
            let inner = &toks[idx + 2..end.saturating_sub(1)];
            for win in inner.windows(3) {
                if is_ident(Some(&win[0]), "visibility")
                    && is_punct(Some(&win[1]), '(')
                    && matches!(&win[2].kind, TokKind::Str(v) if v == "hidden")
                {
                    attrs.is_hidden = true;
                }
            }
            if inner.iter().any(|t| is_ident(Some(t), "weak")) {
                attrs.is_weak = true;
            }
            idx = end;
            continue;
        }
        if is_punct(toks.get(idx), '[') && is_punct(toks.get(idx + 1), '[') {
            let end = skip_balanced(toks, idx, '[', ']');
            let inner = &toks[idx + 2..end.saturating_sub(2)];
            for win in inner.windows(6) {
                if is_ident(Some(&win[0]), "gnu")
                    && is_punct(Some(&win[1]), ':')
                    && is_punct(Some(&win[2]), ':')
                    && is_ident(Some(&win[3]), "visibility")
                    && is_punct(Some(&win[4]), '(')
                    && matches!(&win[5].kind, TokKind::Str(v) if v == "hidden")
                {
                    attrs.is_hidden = true;
                }
            }
            for win in inner.windows(4) {
                if is_ident(Some(&win[0]), "gnu")
                    && is_punct(Some(&win[1]), ':')
                    && is_punct(Some(&win[2]), ':')
                    && is_ident(Some(&win[3]), "weak")
                {
                    attrs.is_weak = true;
                }
            }
            idx = end;
            continue;
        }
        if is_ident(toks.get(idx), "static") {
            attrs.is_static = true;
            idx += 1;
            continue;
        }
        if is_ident(toks.get(idx), "inline")
            || is_ident(toks.get(idx), "constexpr")
            || is_ident(toks.get(idx), "consteval")
            || is_ident(toks.get(idx), "extern")
        {
            idx += 1;
            continue;
        }
        break;
    }
    idx
}

fn check_unwind_in_export(
    file: &str,
    symbol: &str,
    export_span: &SourceSpan,
    body_toks: &[Tok],
    starts_in_try: bool,
    diags: &mut Vec<Diagnostic>,
) {
    let mut brace_depth = 0usize;
    let mut try_depths: Vec<usize> = Vec::new();
    let mut pending_try = starts_in_try;

    for tok in body_toks {
        if is_ident(Some(tok), "try") {
            pending_try = true;
            continue;
        }
        if is_punct(Some(tok), '{') {
            brace_depth += 1;
            if pending_try {
                try_depths.push(brace_depth);
                pending_try = false;
            }
            continue;
        }
        if is_punct(Some(tok), '}') {
            if try_depths.last().copied() == Some(brace_depth) {
                try_depths.pop();
            }
            brace_depth = brace_depth.saturating_sub(1);
            continue;
        }
        if is_ident(Some(tok), "throw") && try_depths.is_empty() {
            let mut diag = Diagnostic::user_source_with_span(
                "E-ABI-UNWIND-UNSUPPORTED",
                "link",
                format!(
                    "ABI-CC-10: exception `throw` escapes C ABI export `{symbol}` without a surrounding `try`/`catch` handler"
                ),
                SourceSpan {
                    file: file.to_owned(),
                    start: tok.start,
                    end: tok.end,
                },
                "wrap the body in `try { ... } catch (...) { ... }` and translate errors into a C return code",
            );
            diag.related.push(RelatedSpan::new(
                export_span.file.clone(),
                export_span.start,
                export_span.end,
                format!("export `{symbol}` declared here"),
            ));
            diags.push(*diag);
            return;
        }
    }
}

struct AbiScanState<'a> {
    target_triple: &'a str,
    exports: &'a mut Vec<BridgeAbiFunc>,
    imports: &'a mut Vec<BridgeAbiFunc>,
    has_entry_main: &'a mut bool,
    diags: &'a mut Vec<Diagnostic>,
}

fn has_paren_before_delim(toks: &[Tok]) -> bool {
    for t in toks.iter().take(12) {
        if is_punct(Some(t), '(') {
            return true;
        }
        if is_punct(Some(t), '{') || is_punct(Some(t), ';') || is_punct(Some(t), '}') {
            return false;
        }
    }
    false
}

fn parse_c_linkage_item(
    file: &str,
    toks: &[Tok],
    start: usize,
    state: &mut AbiScanState<'_>,
) -> Option<usize> {
    let mut attrs = CppItemAttrs::default();
    let sig_start = consume_attrs(toks, start, &mut attrs);
    if sig_start >= toks.len() {
        return None;
    }
    // Skip typedef / using / tag-only struct/class/union/enum declarations inside `extern "C" { ... }`.
    let is_tag_kw = matches!(
        toks.get(sig_start).map(|t| &t.kind),
        Some(TokKind::Ident(id))
            if matches!(id.as_str(), "struct" | "class" | "union" | "enum")
    );
    if is_ident(toks.get(sig_start), "typedef")
        || is_ident(toks.get(sig_start), "using")
        || (is_tag_kw && !has_paren_before_delim(&toks[sig_start..]))
    {
        return None;
    }

    // Find top-level `(` of the function parameter list before `;`, `{`, `}`, or `=`.
    let mut paren_idx = None;
    let mut i = sig_start;
    while i < toks.len() {
        if is_punct(toks.get(i), ';')
            || is_punct(toks.get(i), '{')
            || is_punct(toks.get(i), '}')
            || is_punct(toks.get(i), '=')
        {
            break;
        }
        if is_ident(toks.get(i), "__attribute__") && is_punct(toks.get(i + 1), '(') {
            i = skip_balanced(toks, i + 1, '(', ')');
            continue;
        }
        if is_punct(toks.get(i), '[') && is_punct(toks.get(i + 1), '[') {
            i = skip_balanced(toks, i, '[', ']');
            continue;
        }
        if is_punct(toks.get(i), '(') {
            paren_idx = Some(i);
            break;
        }
        i += 1;
    }
    let paren = paren_idx?;
    if paren <= sig_start {
        return None;
    }
    let TokKind::Ident(name) = &toks[paren - 1].kind else {
        return None;
    };
    let name_tok = &toks[paren - 1];
    let ret_toks = &toks[sig_start..paren - 1];
    if ret_toks.is_empty() {
        return None;
    }
    let ret = map_cpp_type_tokens(ret_toks, state.target_triple, true);
    let params_end = skip_balanced(toks, paren, '(', ')');
    let params = parse_cpp_params(
        &toks[paren + 1..params_end.saturating_sub(1)],
        state.target_triple,
    );

    let mut cursor = params_end;
    let mut starts_in_try = false;
    while cursor < toks.len() {
        if is_ident(toks.get(cursor), "noexcept") {
            cursor += 1;
            if is_punct(toks.get(cursor), '(') {
                cursor = skip_balanced(toks, cursor, '(', ')');
            }
            continue;
        }
        if is_ident(toks.get(cursor), "try") {
            starts_in_try = true;
            cursor += 1;
            continue;
        }
        if (is_ident(toks.get(cursor), "__attribute__") && is_punct(toks.get(cursor + 1), '('))
            || (is_punct(toks.get(cursor), '[') && is_punct(toks.get(cursor + 1), '['))
        {
            cursor = consume_attrs(toks, cursor, &mut attrs);
            continue;
        }
        break;
    }

    let source = SourceSpan {
        file: file.to_owned(),
        start: name_tok.start,
        end: name_tok.end,
    };

    if is_punct(toks.get(cursor), ';') {
        if name == "main" {
            *state.has_entry_main = true;
        }
        if !attrs.is_static {
            state.imports.push(BridgeAbiFunc {
                symbol: name.clone(),
                params,
                ret,
                is_exported: false,
                is_hidden: attrs.is_hidden,
                is_weak: attrs.is_weak,
                source: Some(source),
            });
        }
        return Some(cursor + 1);
    }

    if is_punct(toks.get(cursor), '{') {
        let mut body_end = skip_balanced(toks, cursor, '{', '}');
        let body_toks = if starts_in_try {
            while is_ident(toks.get(body_end), "catch") {
                body_end += 1;
                if is_punct(toks.get(body_end), '(') {
                    body_end = skip_balanced(toks, body_end, '(', ')');
                }
                if is_punct(toks.get(body_end), '{') {
                    body_end = skip_balanced(toks, body_end, '{', '}');
                } else {
                    break;
                }
            }
            &toks[cursor..body_end]
        } else {
            &toks[cursor + 1..body_end.saturating_sub(1)]
        };
        if name == "main" {
            *state.has_entry_main = true;
        }
        let is_hidden = attrs.is_static || attrs.is_hidden;
        if !is_hidden {
            check_unwind_in_export(file, name, &source, body_toks, starts_in_try, state.diags);
        }
        state.exports.push(BridgeAbiFunc {
            symbol: name.clone(),
            params,
            ret,
            is_exported: !attrs.is_static,
            is_hidden,
            is_weak: attrs.is_weak,
            source: Some(source),
        });
        return Some(body_end);
    }

    None
}

fn is_member_or_ns_prefix(toks: &[Tok], i: usize) -> bool {
    if i == 0 {
        return false;
    }
    if is_punct(toks.get(i - 1), '.') || is_punct(toks.get(i - 1), '>') {
        return true;
    }
    is_punct(toks.get(i - 1), ':')
        && i >= 3
        && is_punct(toks.get(i - 2), ':')
        && matches!(toks.get(i - 3).map(|t| &t.kind), Some(TokKind::Ident(_)))
}

fn scan_file_use_after_move(file: &str, toks: &[Tok], diags: &mut Vec<Diagnostic>) {
    let mut moved: BTreeMap<String, SourceSpan> = BTreeMap::new();
    let mut clear_at_semi = false;
    let mut ctrl_awaiting_paren = false;
    let mut paren_depth = 0usize;
    let mut ternary_depth = 0usize;
    let mut i = 0usize;

    while i < toks.len() {
        let tok = &toks[i];
        if is_punct(Some(tok), '(') {
            paren_depth += 1;
            i += 1;
            continue;
        }
        if is_punct(Some(tok), ')') {
            paren_depth = paren_depth.saturating_sub(1);
            if paren_depth == 0 && ctrl_awaiting_paren {
                ctrl_awaiting_paren = false;
                clear_at_semi = true;
            }
            i += 1;
            continue;
        }
        if is_punct(Some(tok), '{') || is_punct(Some(tok), '}') {
            moved.clear();
            clear_at_semi = false;
            ctrl_awaiting_paren = false;
            ternary_depth = 0;
            i += 1;
            continue;
        }
        if is_punct(Some(tok), ';') {
            if paren_depth == 0 && clear_at_semi {
                moved.clear();
                clear_at_semi = false;
            }
            if paren_depth == 0 {
                ternary_depth = 0;
            }
            i += 1;
            continue;
        }
        if let TokKind::Ident(kw) = &tok.kind {
            if matches!(kw.as_str(), "if" | "for" | "while" | "switch" | "catch") {
                moved.clear();
                clear_at_semi = false;
                ctrl_awaiting_paren = true;
                i += 1;
                continue;
            }
            if matches!(kw.as_str(), "else" | "do" | "try") {
                moved.clear();
                clear_at_semi = true;
                ctrl_awaiting_paren = false;
                i += 1;
                continue;
            }
            if matches!(kw.as_str(), "case" | "default") {
                moved.clear();
                clear_at_semi = false;
                ctrl_awaiting_paren = false;
                i += 1;
                continue;
            }
            if matches!(
                kw.as_str(),
                "return" | "throw" | "goto" | "break" | "continue"
            ) {
                clear_at_semi = true;
                i += 1;
                continue;
            }
        }
        if is_punct(Some(tok), '?') {
            moved.clear();
            ternary_depth += 1;
            i += 1;
            continue;
        }
        if is_punct(Some(tok), ':')
            && ternary_depth > 0
            && !is_punct(toks.get(i + 1), ':')
            && (i == 0 || !is_punct(toks.get(i - 1), ':'))
        {
            moved.clear();
            ternary_depth -= 1;
            clear_at_semi = true;
            i += 1;
            continue;
        }

        // Self-reassignment or reassignment: `ident = ...` (single `=`, not member/qualified).
        if let TokKind::Ident(lhs) = &tok.kind {
            let prev_is_member = is_member_or_ns_prefix(toks, i);
            if !prev_is_member && is_punct(toks.get(i + 1), '=') && !is_punct(toks.get(i + 2), '=')
            {
                let is_self_move = is_ident(toks.get(i + 2), "std")
                    && is_punct(toks.get(i + 3), ':')
                    && is_punct(toks.get(i + 4), ':')
                    && is_ident(toks.get(i + 5), "move")
                    && is_punct(toks.get(i + 6), '(')
                    && is_ident(toks.get(i + 7), lhs)
                    && is_punct(toks.get(i + 8), ')');
                moved.remove(lhs);
                if is_self_move {
                    i += 9;
                    continue;
                }
                i += 2;
                continue;
            }
        }

        // Detect `std::move(ident)` (skipping member/namespace-prefixed forms like `obj.std::move`).
        if !is_member_or_ns_prefix(toks, i)
            && is_ident(Some(tok), "std")
            && is_punct(toks.get(i + 1), ':')
            && is_punct(toks.get(i + 2), ':')
            && is_ident(toks.get(i + 3), "move")
            && is_punct(toks.get(i + 4), '(')
        {
            if let Some(TokKind::Ident(var)) = toks.get(i + 5).map(|t| &t.kind) {
                if is_punct(toks.get(i + 6), ')') {
                    moved.insert(
                        var.clone(),
                        SourceSpan {
                            file: file.to_owned(),
                            start: tok.start,
                            end: toks[i + 6].end,
                        },
                    );
                    i += 7;
                    continue;
                }
            }
        }

        // Check member / subscript access on moved-from local variable.
        if let TokKind::Ident(var) = &tok.kind {
            if let Some(move_span) = moved.get(var) {
                let prev_is_member = is_member_or_ns_prefix(toks, i);
                let is_member_use = is_punct(toks.get(i + 1), '.')
                    || (is_punct(toks.get(i + 1), '-') && is_punct(toks.get(i + 2), '>'))
                    || is_punct(toks.get(i + 1), '[');
                let is_reinit_method = is_punct(toks.get(i + 1), '.')
                    && matches!(
                        toks.get(i + 2).map(|t| &t.kind),
                        Some(TokKind::Ident(m))
                            if matches!(m.as_str(), "clear" | "assign" | "swap" | "reset")
                    );
                if !prev_is_member && is_member_use {
                    if is_reinit_method {
                        moved.remove(var);
                    } else {
                        let mut diag = Diagnostic::user_source_with_span(
                            "W-CPP-USE-AFTER-MOVE",
                            "type_check",
                            format!("use of variable `{var}` after `std::move`"),
                            SourceSpan {
                                file: file.to_owned(),
                                start: tok.start,
                                end: tok.end,
                            },
                            "avoid accessing moved-from objects without reassigning them first",
                        );
                        diag.severity = "warning".to_owned();
                        diag.related.push(RelatedSpan::new(
                            move_span.file.clone(),
                            move_span.start,
                            move_span.end,
                            format!("`{var}` moved here"),
                        ));
                        diags.push(*diag);
                        // Report once per moved lifetime to avoid noisy cascades.
                        moved.remove(var);
                    }
                }
            }
        }
        i += 1;
    }
}

fn match_namespace_open(toks: &[Tok], start: usize) -> Option<usize> {
    if !is_ident(toks.get(start), "namespace") {
        return None;
    }
    let mut k = start + 1;
    while k < toks.len() {
        if is_ident(toks.get(k), "__attribute__") && is_punct(toks.get(k + 1), '(') {
            k = skip_balanced(toks, k + 1, '(', ')');
            continue;
        }
        if is_punct(toks.get(k), '[') && is_punct(toks.get(k + 1), '[') {
            k = skip_balanced(toks, k, '[', ']');
            continue;
        }
        if matches!(toks.get(k).map(|t| &t.kind), Some(TokKind::Ident(_)))
            || is_punct(toks.get(k), ':')
        {
            k += 1;
            continue;
        }
        if is_punct(toks.get(k), '{') {
            return Some(k + 1);
        }
        return None;
    }
    None
}

fn scan_file_abi(
    file: &str,
    src: &str,
    target_triple: &str,
    exports: &mut Vec<BridgeAbiFunc>,
    imports: &mut Vec<BridgeAbiFunc>,
    has_entry_main: &mut bool,
    diags: &mut Vec<Diagnostic>,
) {
    let toks = lex_cpp(src);
    scan_file_use_after_move(file, &toks, diags);

    let mut state = AbiScanState {
        target_triple,
        exports,
        imports,
        has_entry_main,
        diags,
    };
    let mut c_linkage_stack: Vec<bool> = Vec::new();
    let mut i = 0usize;
    while i < toks.len() {
        let in_c_linkage = c_linkage_stack.last().copied().unwrap_or(false);

        if is_ident(toks.get(i), "extern") {
            if let Some(TokKind::Str(abi)) = toks.get(i + 1).map(|t| &t.kind) {
                if abi == "C" {
                    if is_punct(toks.get(i + 2), '{') {
                        c_linkage_stack.push(true);
                        i += 3;
                        continue;
                    }
                    if let Some(next) = parse_c_linkage_item(file, &toks, i + 2, &mut state) {
                        i = next;
                        continue;
                    }
                } else if abi == "C++" && is_punct(toks.get(i + 2), '{') {
                    c_linkage_stack.push(false);
                    i += 3;
                    continue;
                }
            }
        }
        if let Some(after_open) = match_namespace_open(&toks, i) {
            c_linkage_stack.push(in_c_linkage);
            i = after_open;
            continue;
        }
        if is_punct(toks.get(i), '}') {
            c_linkage_stack.pop();
            i += 1;
            continue;
        }
        if in_c_linkage {
            if let Some(next) = parse_c_linkage_item(file, &toks, i, &mut state) {
                i = next;
                continue;
            }
            if is_punct(toks.get(i), '{') {
                i = skip_balanced(&toks, i, '{', '}');
                continue;
            }
            i += 1;
            continue;
        }
        if c_linkage_stack.is_empty()
            && is_ident(toks.get(i), "main")
            && is_punct(toks.get(i + 1), '(')
            && i > 0
            && (is_ident(toks.get(i - 1), "int") || is_ident(toks.get(i - 1), "auto"))
        {
            *state.has_entry_main = true;
        }
        if is_punct(toks.get(i), '{') {
            i = skip_balanced(&toks, i, '{', '}');
            continue;
        }
        i += 1;
    }
}

/// Extracts the `utiny.abi.v1` `extern "C"` export/import surface plus ABI-CC-10
/// unwind-boundary and conservative use-after-move diagnostics for C++ module files.
pub fn extract_abi_surface_and_checks(
    module_id: &str,
    language_profile: &str,
    snapshot: &Snapshot,
    files: &[String],
    target_triple: &str,
) -> (BridgeAbiSurface, Vec<Diagnostic>) {
    let file_set: BTreeSet<&str> = files.iter().map(String::as_str).collect();
    let mut exports = Vec::new();
    let mut imports = Vec::new();
    let mut diags = Vec::new();
    let mut has_entry_main = false;

    for captured in &snapshot.files {
        if !file_set.contains(captured.logical_path.as_str()) {
            continue;
        }
        let Ok(src) = std::str::from_utf8(&captured.bytes) else {
            continue;
        };
        scan_file_abi(
            &captured.logical_path,
            src,
            target_triple,
            &mut exports,
            &mut imports,
            &mut has_entry_main,
            &mut diags,
        );
    }

    exports.sort_by(|a, b| a.symbol.cmp(&b.symbol));
    imports.sort_by(|a, b| a.symbol.cmp(&b.symbol));

    (
        BridgeAbiSurface {
            module_id: module_id.to_owned(),
            language_profile: language_profile.to_owned(),
            exports,
            imports,
            has_entry_main,
        },
        diags,
    )
}

#[cfg(test)]
mod tests {
    use crate::abi::{extract_abi_surface_and_checks, extract_cpp_includes};
    use utiny_base::source::{CapturedFile, Snapshot, digest_bytes};

    fn snap(file: &str, src: &str) -> Snapshot {
        Snapshot {
            id: "test".to_owned(),
            files: vec![CapturedFile {
                logical_path: file.to_owned(),
                bytes: src.as_bytes().to_vec(),
                digest: digest_bytes(src.as_bytes()),
            }],
            diagnostics: Vec::new(),
        }
    }

    #[test]
    fn extracts_includes_ignoring_comments_and_raw_strings() {
        let src = r##"
// #include "commented.hpp"
/* #include <block.hpp> */
const char* r = R"raw(
#include "raw_fake.hpp"
)raw";
#include "local.hpp"
#include <vector>
"##;
        assert_eq!(
            extract_cpp_includes(src),
            vec![("local.hpp".to_owned(), false), ("vector".to_owned(), true),]
        );
    }

    #[test]
    fn extracts_exports_imports_unwind_and_use_after_move() {
        let src = r#"
extern "C" int ext_imp(long a, const char* b);
extern "C" {
    int ok_exp(int x) { return x + 1; }
    static int hidden_fn(void) { return 0; }
    int bad_throw(void) { throw 1; }
    int safe_throw(void) { try { throw 1; } catch (...) { return 2; } }
}
int main() {
    std::string a = "hi";
    std::string b = std::move(a);
    return (int)(a.size() + b.size());
}
"#;
        let s = snap("src/mod.cpp", src);
        let (surf, diags) = extract_abi_surface_and_checks(
            "m",
            "cpp",
            &s,
            &["src/mod.cpp".to_owned()],
            "x86_64-unknown-linux-gnu",
        );
        assert!(surf.has_entry_main);
        assert_eq!(surf.imports.len(), 1);
        assert_eq!(surf.imports[0].symbol, "ext_imp");
        assert_eq!(surf.imports[0].params[0].key, "i64");
        assert_eq!(surf.imports[0].params[1].key, "ptr");
        assert!(diags.iter().any(|d| d.code == "E-ABI-UNWIND-UNSUPPORTED"));
        assert!(diags.iter().any(|d| d.code == "W-CPP-USE-AFTER-MOVE"));
    }
    #[test]
    fn namespace_extern_c_nesting_and_non_extern_c_bodies() {
        let src = r#"
namespace plain_ns {
    int cpp_only(void) { throw 1; }
}
namespace ns_a {
    extern "C" int ns_throw(void) { throw 1; }
    extern "C" int ns_clean(int x) { return x; }
}
extern "C" {
    namespace ns_b {
        int block_ns_throw(void) { throw 2; }
        int block_ns_clean(int x) { return x; }
    }
    extern "C" {
        int nested_throw(void) { throw 3; }
        int nested_clean(int x) { return x; }
    }
    struct Helper {
        int method(void) { throw 4; }
    };
}
"#;
        let s = snap("src/ns.cpp", src);
        let (surf, diags) = extract_abi_surface_and_checks(
            "m",
            "cpp",
            &s,
            &["src/ns.cpp".to_owned()],
            "x86_64-unknown-linux-gnu",
        );
        let exp_syms: Vec<&str> = surf.exports.iter().map(|e| e.symbol.as_str()).collect();
        for sym in [
            "ns_throw",
            "ns_clean",
            "block_ns_throw",
            "block_ns_clean",
            "nested_throw",
            "nested_clean",
        ] {
            assert!(
                exp_syms.contains(&sym),
                "expected export `{sym}`, got {exp_syms:?}"
            );
        }
        assert!(!exp_syms.contains(&"cpp_only"), "got {exp_syms:?}");
        assert!(!exp_syms.contains(&"method"), "got {exp_syms:?}");

        let unwind_diags: Vec<&str> = diags
            .iter()
            .filter(|d| d.code == "E-ABI-UNWIND-UNSUPPORTED")
            .map(|d| d.message.as_str())
            .collect();
        assert_eq!(
            unwind_diags.len(),
            3,
            "expected exactly 3 unwind diagnostics, got {unwind_diags:?}"
        );
        assert!(unwind_diags.iter().any(|m| m.contains("ns_throw")));
        assert!(unwind_diags.iter().any(|m| m.contains("block_ns_throw")));
        assert!(unwind_diags.iter().any(|m| m.contains("nested_throw")));
    }

    #[test]
    fn function_try_block_catch_throw_is_rejected() {
        let src = r#"
extern "C" int bad_fn_try(void) try {
    return 1;
} catch (...) {
    throw 2;
}
extern "C" int safe_fn_try(void) try {
    throw 1;
} catch (...) {
    return 0;
}
"#;
        let s = snap("src/fntry.cpp", src);
        let (_, diags) = extract_abi_surface_and_checks(
            "m",
            "cpp",
            &s,
            &["src/fntry.cpp".to_owned()],
            "x86_64-unknown-linux-gnu",
        );
        let unwind_diags: Vec<&str> = diags
            .iter()
            .filter(|d| d.code == "E-ABI-UNWIND-UNSUPPORTED")
            .map(|d| d.message.as_str())
            .collect();
        assert_eq!(unwind_diags.len(), 1, "got {unwind_diags:?}");
        assert!(unwind_diags[0].contains("bad_fn_try"));
    }

    #[test]
    fn abi_p2_mingw_includes_uam_attrs_and_params() {
        let src = r#"
const char* r_macro = MY_R"(hello";
#include "after_macro.hpp"
// line comment \
#include "in_cont_comment.hpp"
#\
include "cont_inc.hpp"
#include "ok_inc.hpp"
extern "C" [[gnu::visibility("hidden")]] int hidden_throw(void) { throw 9; }
extern "C" [[gnu::weak]] int weak_fn(long x) { return (int)x; }
extern "C" const unsigned long long int * __attribute__((visibility("default"))) wide_fn(const wchar_t, const char8_t, const char16_t, const char32_t, const auto, S s = S{1, 2}, int y = 0);
int use_ok(int cond) {
    std::string a = "hi";
    if (cond) sink(std::move(a));
    return (int)a.size();
}
int ternary_ok(int cond) {
    std::string a = "hi";
    return cond ? sink(std::move(a)) : (int)a.size();
}
int member_move_ok() {
    std::string a = "hi";
    obj.std::move(a);
    return (int)a.size();
}
"#;
        let incs = extract_cpp_includes(src);
        assert_eq!(
            incs,
            vec![
                ("after_macro.hpp".to_owned(), false),
                ("cont_inc.hpp".to_owned(), false),
                ("ok_inc.hpp".to_owned(), false),
            ],
            "unexpected includes: {incs:?}"
        );

        let s = snap("src/p2.cpp", src);
        let (surf, diags) = extract_abi_surface_and_checks(
            "m",
            "cpp",
            &s,
            &["src/p2.cpp".to_owned()],
            "x86_64-w64-mingw32",
        );
        let hidden = surf
            .exports
            .iter()
            .find(|e| e.symbol == "hidden_throw")
            .expect("hidden_throw export");
        assert!(hidden.is_hidden, "expected [[gnu::visibility(\"hidden\")]]");
        assert!(
            !diags.iter().any(|d| d.code == "E-ABI-UNWIND-UNSUPPORTED"),
            "hidden export should skip unwind check: {diags:?}"
        );

        let weak = surf
            .exports
            .iter()
            .find(|e| e.symbol == "weak_fn")
            .expect("weak_fn export");
        assert!(weak.is_weak, "expected [[gnu::weak]]");
        assert_eq!(
            weak.params[0].key, "i32",
            "mingw32 is LLP64 so long must be i32"
        );

        let wide = surf
            .imports
            .iter()
            .find(|i| i.symbol == "wide_fn")
            .expect("wide_fn import");
        assert_eq!(wide.params.len(), 7, "got params: {:?}", wide.params);
        assert_eq!(wide.params[0].key, "wchar_t");
        assert_eq!(wide.params[1].key, "char8_t");
        assert_eq!(wide.params[2].key, "char16_t");
        assert_eq!(wide.params[3].key, "char32_t");
        assert_eq!(wide.params[4].key, "auto");

        assert!(
            !diags.iter().any(|d| d.code == "W-CPP-USE-AFTER-MOVE"),
            "expected zero false-positive W-CPP-USE-AFTER-MOVE, got {diags:?}"
        );
    }
}

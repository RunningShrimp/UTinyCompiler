//! Lexical `#include` scanner, `extern "C"` ABI surface extractor, ABI-CC-10
//! unwind boundary validator, and conservative intra-procedural use-after-move
//! detector for C++ bridge translation units.

use std::collections::{BTreeMap, BTreeSet};

use utiny_base::diagnostic::{Diagnostic, RelatedSpan, SourceSpan};
use utiny_base::source::{CapturedFile, Snapshot};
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

fn match_directive_kw(bytes: &[u8], i: usize, kw: &[u8]) -> Option<usize> {
    let end = i + kw.len();
    if bytes.get(i..end) != Some(kw) {
        return None;
    }
    if bytes.get(end).is_some_and(|b| is_ident_continue(*b)) {
        return None;
    }
    Some(end)
}

/// Tokenizes C++ source skipping comments, string/raw-string/char literals, and
/// preprocessor directive lines (other than recording whether `#pragma pack` appears).
fn lex_cpp_with_pragma(src: &str) -> (Vec<Tok>, bool) {
    let bytes = src.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    let mut at_line_start = true;
    let mut has_pragma_pack = false;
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
            let j = skip_hws_and_cont(bytes, i + 1);
            if let Some(after_pragma) = match_directive_kw(bytes, j, b"pragma") {
                let k = skip_hws_and_cont(bytes, after_pragma);
                if match_directive_kw(bytes, k, b"pack").is_some() {
                    has_pragma_pack = true;
                }
            }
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

    (out, has_pragma_pack)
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

use utiny_bridge_kit::TargetIntWidths;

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

#[derive(Debug, Clone)]
struct CStructDef {
    packed: bool,
    fields: Vec<Vec<Tok>>,
}

fn classify_gnu_attr(toks: &[Tok]) -> (bool, bool) {
    if toks.len() < 4 || !is_punct(toks.get(1), '(') || !is_punct(toks.last(), ')') {
        return (false, true);
    }
    let mut inner = &toks[2..toks.len() - 1];
    if inner.len() >= 2
        && is_punct(inner.first(), '(')
        && is_punct(inner.last(), ')')
        && skip_balanced(inner, 0, '(', ')') == inner.len()
    {
        inner = &inner[1..inner.len() - 1];
    }
    let mut has_packed = false;
    let mut has_unsupported = false;
    let mut start = 0usize;
    let mut depth = 0usize;
    for idx in 0..=inner.len() {
        let is_sep = idx == inner.len() || (depth == 0 && is_punct(inner.get(idx), ','));
        if !is_sep {
            if is_punct(inner.get(idx), '(') {
                depth += 1;
            } else if is_punct(inner.get(idx), ')') {
                if depth == 0 {
                    return (false, true);
                }
                depth -= 1;
            }
            continue;
        }
        let item = &inner[start..idx];
        start = idx + 1;
        if item.is_empty() {
            continue;
        }
        match &item[0].kind {
            TokKind::Ident(attr) => match attr.as_str() {
                "packed" | "__packed__" if item.len() == 1 => has_packed = true,
                "visibility"
                | "__visibility__"
                | "deprecated"
                | "__deprecated__"
                | "unused"
                | "__unused__"
                | "warn_unused_result"
                | "__warn_unused_result__" => {}
                _ => has_unsupported = true,
            },
            _ => has_unsupported = true,
        }
    }
    if depth != 0 {
        has_unsupported = true;
    }
    (has_packed, has_unsupported)
}

fn is_pragma_pack_str(s: &str) -> bool {
    s.trim_start()
        .strip_prefix("pack")
        .is_some_and(|rest| rest.is_empty() || !is_ident_continue(rest.as_bytes()[0]))
}

fn is_single_colon(toks: &[Tok], idx: usize) -> bool {
    is_punct(toks.get(idx), ':')
        && (!is_punct(toks.get(idx + 1), ':') || is_punct(toks.get(idx + 2), ':'))
}

fn is_alignas_tok(tok: Option<&Tok>) -> bool {
    is_ident(tok, "alignas") || is_ident(tok, "_Alignas")
}

fn skip_alignas(toks: &[Tok], idx: usize) -> usize {
    if is_punct(toks.get(idx + 1), '(') {
        skip_balanced(toks, idx + 1, '(', ')')
    } else {
        idx + 1
    }
}

fn is_tag_def_tail(toks: &[Tok], cursor: usize) -> bool {
    if is_punct(toks.get(cursor), '{') || is_single_colon(toks, cursor) {
        return true;
    }
    is_ident(toks.get(cursor), "final")
        && (is_punct(toks.get(cursor + 1), '{')
            || is_single_colon(toks, cursor + 1)
            || is_punct(toks.get(cursor + 1), '[')
            || is_ident(toks.get(cursor + 1), "__attribute__")
            || is_alignas_tok(toks.get(cursor + 1)))
}

fn parse_c_struct_fields(body: &[Tok]) -> Option<Vec<Vec<Tok>>> {
    if body.is_empty() {
        return None;
    }
    let mut fields = Vec::new();
    let mut start = 0usize;
    for i in 0..=body.len() {
        let is_semi = i == body.len() || is_punct(body.get(i), ';');
        if !is_semi {
            continue;
        }
        let decl = &body[start..i];
        start = i + 1;
        if decl.is_empty() {
            continue;
        }
        // Bail out conservatively on C++ constructs, bitfields, arrays, nested aggregates,
        // function pointers, or templates so we never fabricate an inaccurate ABI key.
        if decl.iter().any(|t| {
            matches!(
                &t.kind,
                TokKind::Punct(':' | '(' | ')' | '[' | ']' | '{' | '}' | '=' | '<' | '>')
            ) || matches!(
                &t.kind,
                TokKind::Ident(id)
                    if matches!(
                        id.as_str(),
                        "public"
                            | "private"
                            | "protected"
                            | "virtual"
                            | "static"
                            | "constexpr"
                            | "template"
                            | "typedef"
                            | "using"
                            | "friend"
                            | "operator"
                            | "alignas"
                            | "mutable"
                    )
            )
        }) {
            return None;
        }
        // Split multi-declarator fields (`float x, y;` or `int *a, *b;`).
        let parts: Vec<&[Tok]> = decl.split(|t| is_punct(Some(t), ',')).collect();
        let first = parts[0];
        if first.len() < 2 {
            return None;
        }
        let last_is_ident = matches!(first.last().map(|t| &t.kind), Some(TokKind::Ident(_)));
        if !last_is_ident {
            return None;
        }
        // Base type tokens end before the first declarator's leading `*`/`&` and field name.
        let name_idx = first.len() - 1;
        let mut base_end = name_idx;
        while base_end > 0
            && (is_punct(first.get(base_end - 1), '*') || is_punct(first.get(base_end - 1), '&'))
        {
            base_end -= 1;
        }
        let base_toks = &first[..base_end];
        if base_toks.is_empty() {
            return None;
        }
        let first_is_ptr = base_end < name_idx;
        let mut first_field = base_toks.to_vec();
        if first_is_ptr {
            first_field.push(first[base_end].clone());
        }
        fields.push(first_field);

        for extra in &parts[1..] {
            if extra.is_empty() || !matches!(extra.last().map(|t| &t.kind), Some(TokKind::Ident(_)))
            {
                return None;
            }
            let extra_is_ptr = extra[..extra.len() - 1]
                .iter()
                .any(|t| is_punct(Some(t), '*') || is_punct(Some(t), '&'));
            let mut f_toks = base_toks.to_vec();
            if extra_is_ptr {
                f_toks.push(Tok {
                    kind: TokKind::Punct('*'),
                    start: extra[0].start,
                    end: extra[0].end,
                });
            }
            fields.push(f_toks);
        }
    }
    if fields.is_empty() {
        None
    } else {
        Some(fields)
    }
}

fn insert_struct_def(
    name: String,
    def: Option<CStructDef>,
    out: &mut BTreeMap<String, Option<CStructDef>>,
) {
    match out.get(&name) {
        None => {
            out.insert(name, def);
        }
        Some(Some(existing)) => match def {
            Some(new_def)
                if existing.packed == new_def.packed
                    && existing.fields.len() == new_def.fields.len()
                    && existing
                        .fields
                        .iter()
                        .zip(new_def.fields.iter())
                        .all(|(a, b)| {
                            a.len() == b.len()
                                && a.iter().zip(b.iter()).all(|(x, y)| x.kind == y.kind)
                        }) => {}
            _ => {
                // Conflicting or unrepresentable redefinition: poison entry (fail-closed).
                out.insert(name, None);
            }
        },
        Some(None) => {}
    }
}

fn collect_c_struct_defs(
    toks: &[Tok],
    file_has_pragma_pack: bool,
    out: &mut BTreeMap<String, Option<CStructDef>>,
) {
    let has_pragma_pack = file_has_pragma_pack
        || toks.windows(3).any(|w| {
            is_ident(Some(&w[0]), "_Pragma")
                && is_punct(Some(&w[1]), '(')
                && matches!(&w[2].kind, TokKind::Str(s) if is_pragma_pack_str(s))
        });
    let mut i = 0usize;
    let mut block_is_ns: Vec<bool> = Vec::new();
    let mut pending_typedef = false;
    let mut pending_unsupported = false;
    while i < toks.len() {
        if is_ident(toks.get(i), "template") {
            pending_typedef = false;
            pending_unsupported = false;
            // Skip template declarations so template structs never pollute the C ABI map.
            if let Some(semi) = toks[i..].iter().position(|t| is_punct(Some(t), ';')) {
                let before_brace = toks[i..i + semi]
                    .iter()
                    .position(|t| is_punct(Some(t), '{'));
                if let Some(br) = before_brace {
                    i = skip_balanced(toks, i + br, '{', '}');
                } else {
                    i += semi + 1;
                }
                continue;
            }
            break;
        }
        // Enter `extern "C" { ... }` and `namespace ... { ... }` blocks; structs inside a
        // namespace are poisoned so they cannot collide with global C ABI structs.
        if is_ident(toks.get(i), "extern")
            && matches!(toks.get(i + 1).map(|t| &t.kind), Some(TokKind::Str(_)))
            && is_punct(toks.get(i + 2), '{')
        {
            pending_typedef = false;
            pending_unsupported = false;
            block_is_ns.push(false);
            i += 3;
            continue;
        }
        if let Some(after_ns) = match_namespace_open(toks, i) {
            pending_typedef = false;
            pending_unsupported = false;
            block_is_ns.push(true);
            i = after_ns;
            continue;
        }
        if is_punct(toks.get(i), '}') {
            pending_typedef = false;
            pending_unsupported = false;
            block_is_ns.pop();
            i += 1;
            continue;
        }
        // Track struct-level modifiers that may precede `typedef` or `struct`.
        if is_alignas_tok(toks.get(i)) {
            pending_unsupported = true;
            i = skip_alignas(toks, i);
            continue;
        }
        if is_punct(toks.get(i), '[') && is_punct(toks.get(i + 1), '[') {
            pending_unsupported = true;
            i = skip_balanced(toks, i, '[', ']');
            continue;
        }
        if is_ident(toks.get(i), "__attribute__") && is_punct(toks.get(i + 1), '(') {
            let end = skip_balanced(toks, i + 1, '(', ')');
            let (p, u) = classify_gnu_attr(&toks[i..end]);
            // Pre-`struct` layout attributes are ambiguous across compilers; fail closed.
            pending_unsupported |= p || u;
            i = end;
            continue;
        }
        if is_ident(toks.get(i), "typedef") {
            pending_typedef = true;
            i += 1;
            continue;
        }
        // Poison `class`, `union`, and `enum` definitions so they cannot collide with `struct`.
        if is_ident(toks.get(i), "class")
            || is_ident(toks.get(i), "union")
            || is_ident(toks.get(i), "enum")
        {
            let is_enum = is_ident(toks.get(i), "enum");
            pending_typedef = false;
            pending_unsupported = false;
            let mut cursor = i + 1;
            if is_enum
                && (is_ident(toks.get(cursor), "class") || is_ident(toks.get(cursor), "struct"))
            {
                cursor += 1;
            }
            let mut tag_name: Option<String> = None;
            while cursor < toks.len() {
                if is_ident(toks.get(cursor), "__attribute__")
                    && is_punct(toks.get(cursor + 1), '(')
                {
                    cursor = skip_balanced(toks, cursor + 1, '(', ')');
                    continue;
                }
                if is_alignas_tok(toks.get(cursor)) {
                    cursor = skip_alignas(toks, cursor);
                    continue;
                }
                if is_punct(toks.get(cursor), '[') && is_punct(toks.get(cursor + 1), '[') {
                    cursor = skip_balanced(toks, cursor, '[', ']');
                    continue;
                }
                if tag_name.is_none() {
                    if let Some(TokKind::Ident(name)) = toks.get(cursor).map(|t| &t.kind) {
                        tag_name = Some(name.clone());
                        cursor += 1;
                        continue;
                    }
                }
                break;
            }
            if is_tag_def_tail(toks, cursor) {
                if let Some(tag) = tag_name {
                    insert_struct_def(tag, None, out);
                }
            }
            i = cursor;
            continue;
        }
        if !is_ident(toks.get(i), "struct") {
            pending_typedef = false;
            pending_unsupported = false;
            if is_punct(toks.get(i), '{') {
                i = skip_balanced(toks, i, '{', '}');
                continue;
            }
            i += 1;
            continue;
        }
        let is_typedef = pending_typedef;
        let in_ns = block_is_ns.iter().any(|ns| *ns);
        let mut unsupported_layout = has_pragma_pack || pending_unsupported || in_ns;
        pending_typedef = false;
        pending_unsupported = false;
        let mut cursor = i + 1;
        let mut packed = false;
        let mut tag_name: Option<String> = None;
        while cursor < toks.len() {
            if is_ident(toks.get(cursor), "__attribute__") && is_punct(toks.get(cursor + 1), '(') {
                let end = skip_balanced(toks, cursor + 1, '(', ')');
                let (p, u) = classify_gnu_attr(&toks[cursor..end]);
                packed |= p;
                unsupported_layout |= u;
                cursor = end;
                continue;
            }
            if is_alignas_tok(toks.get(cursor)) {
                unsupported_layout = true;
                cursor = skip_alignas(toks, cursor);
                continue;
            }
            if is_punct(toks.get(cursor), '[') && is_punct(toks.get(cursor + 1), '[') {
                unsupported_layout = true;
                cursor = skip_balanced(toks, cursor, '[', ']');
                continue;
            }
            if tag_name.is_none() {
                if let Some(TokKind::Ident(name)) = toks.get(cursor).map(|t| &t.kind) {
                    tag_name = Some(name.clone());
                    cursor += 1;
                    continue;
                }
            }
            break;
        }
        if !is_punct(toks.get(cursor), '{') {
            // Poison inherited or `final` struct definitions so they never reuse an earlier entry.
            if is_tag_def_tail(toks, cursor) {
                if let Some(tag) = tag_name {
                    insert_struct_def(tag, None, out);
                }
                i = cursor + 1;
                continue;
            }
            // Forward declaration or variable/signature usage.
            i = cursor;
            continue;
        }
        let body_end = skip_balanced(toks, cursor, '{', '}');
        let body = &toks[cursor + 1..body_end.saturating_sub(1)];
        let mut tail = body_end;
        let mut alias_name: Option<String> = None;
        let mut tail_ok = true;
        while tail < toks.len() && !is_punct(toks.get(tail), ';') {
            if is_ident(toks.get(tail), "__attribute__") && is_punct(toks.get(tail + 1), '(') {
                let end = skip_balanced(toks, tail + 1, '(', ')');
                let (p, u) = classify_gnu_attr(&toks[tail..end]);
                packed |= p;
                unsupported_layout |= u;
                tail = end;
                continue;
            }
            if is_alignas_tok(toks.get(tail)) {
                unsupported_layout = true;
                tail = skip_alignas(toks, tail);
                continue;
            }
            if is_punct(toks.get(tail), '[') && is_punct(toks.get(tail + 1), '[') {
                unsupported_layout = true;
                tail = skip_balanced(toks, tail, '[', ']');
                continue;
            }
            if is_typedef && alias_name.is_none() {
                if let Some(TokKind::Ident(name)) = toks.get(tail).map(|t| &t.kind) {
                    alias_name = Some(name.clone());
                    tail += 1;
                    continue;
                }
            }
            tail_ok = false;
            break;
        }
        let parsed = if tail_ok && !unsupported_layout {
            parse_c_struct_fields(body).map(|fields| CStructDef { packed, fields })
        } else {
            None
        };
        if let Some(tag) = tag_name {
            insert_struct_def(tag, parsed.clone(), out);
        }
        if let Some(alias) = alias_name {
            insert_struct_def(alias, parsed, out);
        }
        i = if tail < toks.len() && is_punct(toks.get(tail), ';') {
            tail + 1
        } else {
            body_end
        };
    }
}

fn resolve_struct_key(
    name: &str,
    structs: &BTreeMap<String, Option<CStructDef>>,
    target_triple: &str,
    depth: usize,
) -> Option<String> {
    if depth >= 8 {
        return None;
    }
    let def = structs.get(name)?.as_ref()?;
    let mut field_keys = Vec::with_capacity(def.fields.len());
    for field_toks in &def.fields {
        let ty =
            map_cpp_type_tokens_with_structs(field_toks, target_triple, false, structs, depth + 1)?;
        field_keys.push(ty.key);
    }
    let prefix = if def.packed { "packed:" } else { "" };
    Some(format!("{prefix}struct{{{}}}", field_keys.join(",")))
}

fn map_cpp_type_tokens_with_structs(
    toks: &[Tok],
    target_triple: &str,
    is_return: bool,
    structs: &BTreeMap<String, Option<CStructDef>>,
    depth: usize,
) -> Option<BridgeAbiType> {
    if toks.is_empty() {
        return None;
    }
    let mut has_ptr = false;
    let mut has_struct_kw = false;
    let mut has_non_struct_tag = false;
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
                if id == "struct" {
                    has_struct_kw = true;
                    i += 1;
                    continue;
                }
                if id == "class" || id == "enum" {
                    has_non_struct_tag = true;
                    i += 1;
                    continue;
                }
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
    let widths = TargetIntWidths::for_target(target_triple);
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
            if widths.long_is_32() {
                ("i32", "int32_t")
            } else {
                ("i64", "int64_t")
            }
        }
        "unsigned long" | "unsigned long int" => {
            if widths.long_is_32() {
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
            if widths.ptr_is_32() {
                ("i32", "uint32_t")
            } else {
                ("i64", "uint64_t")
            }
        }
        "ssize_t" | "ptrdiff_t" | "intptr_t" => {
            if widths.ptr_is_32() {
                ("i32", "int32_t")
            } else {
                ("i64", "int64_t")
            }
        }
        "float" => ("f32", "float"),
        "double" => ("f64", "double"),
        other => {
            if !has_non_struct_tag && idents.len() == 1 {
                if let Some(struct_key) = resolve_struct_key(other, structs, target_triple, depth) {
                    let spelling = if has_struct_kw {
                        format!("struct {other}")
                    } else {
                        other.to_owned()
                    };
                    return Some(BridgeAbiType {
                        key: struct_key,
                        c_spelling: spelling,
                    });
                }
            }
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

fn parse_cpp_params(
    toks: &[Tok],
    target_triple: &str,
    structs: &BTreeMap<String, Option<CStructDef>>,
) -> Vec<BridgeAbiType> {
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
                let prev_is_tag_kw = matches!(
                    slice.get(slice.len() - 2).map(|t| &t.kind),
                    Some(TokKind::Ident(kw)) if matches!(kw.as_str(), "struct" | "class" | "enum")
                );
                if !is_type_kw && !prev_is_colons && !prev_is_tag_kw {
                    slice = &slice[..slice.len() - 1];
                }
            }
        }
        if let Some(ty) = map_cpp_type_tokens_with_structs(slice, target_triple, false, structs, 0)
        {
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
    structs: &'a BTreeMap<String, Option<CStructDef>>,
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
    let ret =
        map_cpp_type_tokens_with_structs(ret_toks, state.target_triple, true, state.structs, 0);
    let params_end = skip_balanced(toks, paren, '(', ')');
    let params = parse_cpp_params(
        &toks[paren + 1..params_end.saturating_sub(1)],
        state.target_triple,
        state.structs,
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

fn scan_file_abi(file: &str, toks: &[Tok], state: &mut AbiScanState<'_>) {
    scan_file_use_after_move(file, toks, state.diags);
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
                    if let Some(next) = parse_c_linkage_item(file, toks, i + 2, state) {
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
        if let Some(after_open) = match_namespace_open(toks, i) {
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
            if let Some(next) = parse_c_linkage_item(file, toks, i, state) {
                i = next;
                continue;
            }
            if is_punct(toks.get(i), '{') {
                i = skip_balanced(toks, i, '{', '}');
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
            i = skip_balanced(toks, i, '{', '}');
            continue;
        }
        i += 1;
    }
}

/// Extracts the `utiny.abi.v1` `extern "C"` export/import surface plus ABI-CC-10
/// unwind-boundary and conservative use-after-move diagnostics for C++ module files.
#[cfg_attr(not(test), allow(dead_code))]
pub fn extract_abi_surface_and_checks(
    module_id: &str,
    language_profile: &str,
    snapshot: &Snapshot,
    files: &[String],
    target_triple: &str,
) -> (BridgeAbiSurface, Vec<Diagnostic>) {
    extract_abi_surface_and_checks_with_headers(
        module_id,
        language_profile,
        snapshot,
        &[],
        files,
        target_triple,
    )
}

/// Variant of [`extract_abi_surface_and_checks`] that also scans workspace headers
/// so plain C-layout struct parameters/returns resolve to structural `struct{...}` keys.
pub fn extract_abi_surface_and_checks_with_headers(
    module_id: &str,
    language_profile: &str,
    snapshot: &Snapshot,
    headers: &[CapturedFile],
    files: &[String],
    target_triple: &str,
) -> (BridgeAbiSurface, Vec<Diagnostic>) {
    let file_set: BTreeSet<&str> = files.iter().map(String::as_str).collect();
    let mut structs: BTreeMap<String, Option<CStructDef>> = BTreeMap::new();
    for hdr in headers {
        if let Ok(src) = std::str::from_utf8(&hdr.bytes) {
            let (toks, has_pragma_pack) = lex_cpp_with_pragma(src);
            collect_c_struct_defs(&toks, has_pragma_pack, &mut structs);
        }
    }

    let mut lexed_sources: Vec<(&str, Vec<Tok>)> = Vec::new();
    for captured in &snapshot.files {
        if !file_set.contains(captured.logical_path.as_str()) {
            continue;
        }
        let Ok(src) = std::str::from_utf8(&captured.bytes) else {
            continue;
        };
        let (toks, has_pragma_pack) = lex_cpp_with_pragma(src);
        collect_c_struct_defs(&toks, has_pragma_pack, &mut structs);
        lexed_sources.push((&captured.logical_path, toks));
    }

    let mut exports = Vec::new();
    let mut imports = Vec::new();
    let mut diags = Vec::new();
    let mut has_entry_main = false;

    for (logical_path, toks) in &lexed_sources {
        let mut state = AbiScanState {
            target_triple,
            structs: &structs,
            exports: &mut exports,
            imports: &mut imports,
            has_entry_main: &mut has_entry_main,
            diags: &mut diags,
        };
        scan_file_abi(logical_path, toks, &mut state);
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

    #[test]
    fn test_v2_w7c_structural_c_struct_abi_keys() {
        let hdr_src = r#"
struct Vec2 { float x, y; };
struct Stats { int count; int sum; double avg; };
typedef struct { const int *ptr; int len; } Slice;
struct Outer { struct Vec2 v; Slice s; };
struct __attribute__((packed)) Packed { char a; int b; };
struct WithBitfield { unsigned a : 3; unsigned b : 5; };
struct WithArray { int data[4]; };
struct WithMethod { int x; int get() const { return x; } };
struct Conflict { int x; };
"#;
        let cpp_src = r#"
struct Conflict { double x; };
extern "C" {
    struct Vec2 take_vec(struct Vec2);
    struct Stats make_stats(const int *p, int n);
    Slice use_outer(struct Outer o, struct Packed pk);
    struct WithBitfield f_bf(struct WithBitfield b);
    struct WithArray f_arr(struct WithArray a);
    struct WithMethod f_meth(struct WithMethod m);
    struct Conflict f_conf(struct Conflict c);
}
"#;
        let hdr = CapturedFile {
            logical_path: "include/abi.h".to_owned(),
            bytes: hdr_src.as_bytes().to_vec(),
            digest: "h".to_owned(),
        };
        let s = snap("src/lib.cpp", cpp_src);
        let (surf, diags) = super_extract_with_headers(&s, &[hdr]);
        assert!(diags.is_empty(), "unexpected diags: {diags:?}");
        let find = |sym: &str| {
            surf.imports
                .iter()
                .find(|f| f.symbol == sym)
                .unwrap_or_else(|| panic!("missing import {sym}"))
        };

        let tv = find("take_vec");
        assert_eq!(tv.params[0].key, "struct{f32,f32}");
        assert_eq!(tv.params[0].c_spelling, "struct Vec2");
        assert_eq!(tv.ret.as_ref().unwrap().key, "struct{f32,f32}");

        let ms = find("make_stats");
        assert_eq!(ms.ret.as_ref().unwrap().key, "struct{i32,i32,f64}");
        assert_eq!(ms.params[0].key, "ptr");

        let uo = find("use_outer");
        assert_eq!(uo.params[0].key, "struct{struct{f32,f32},struct{ptr,i32}}");
        assert_eq!(uo.params[1].key, "packed:struct{i8,i32}");
        assert_eq!(uo.ret.as_ref().unwrap().key, "struct{ptr,i32}");
        assert_eq!(uo.ret.as_ref().unwrap().c_spelling, "Slice");

        // Unrepresentable or conflicting structs fail closed to their nominal name.
        assert_eq!(find("f_bf").params[0].key, "WithBitfield");
        assert_eq!(find("f_arr").params[0].key, "WithArray");
        assert_eq!(find("f_meth").params[0].key, "WithMethod");
        assert_eq!(find("f_conf").params[0].key, "Conflict");
    }

    #[test]
    fn test_v2_w7c_fix_struct_layout_modifiers_fail_closed() {
        let hdr_src = r#"
[[nodiscard]] int benign_decl(void);
struct Vec2 { float x; float y; };
struct __attribute__((packed)) Pack1 { char a; int b; };
struct Pack2 { char a; int b; } __attribute__((packed));
alignas(16) struct Foo { int x; };
struct __attribute__((aligned(16))) Bar { int x; };
struct Baz { int x; } __attribute__((aligned(16)));
[[gnu::packed]] struct Q { char a; int b; };
struct alignas(16) AlignedMid { int x; };
struct FinalS final { int x; };
struct MixedPA { char a; int b; } __attribute__((packed, aligned(16)));
struct D { int x; };
struct DerivedRoot { int x; };
struct WithClass { int x; };
struct WithEnum { int x; };
struct NsShadow { int x; };
struct PlainAfterReset { int x; };
"#;
        let pack_hdr_src = r#"
#pragma pack(push, 1)
struct P { char a; int b; };
#pragma pack(pop)
"#;
        let pragma_op_hdr_src = r#"
_Pragma("pack(1)")
struct PragmaOp { char a; int b; };
"#;
        let cpp_src = r#"
struct D : B { int y; };
struct DerivedRoot : ::ns::B { int y; };
class WithClass { double y; };
enum WithEnum { A, B };
namespace inner_ns {
    struct NsOnly { double y; };
    struct NsShadow { double y; };
}
extern "C" {
    struct Vec2 f_vec(struct Vec2 v);
    struct Pack1 f_pack1(struct Pack1 p);
    struct Pack2 f_pack2(struct Pack2 p);
    struct Foo f_foo(struct Foo x);
    struct Bar f_bar(struct Bar x);
    struct Baz f_baz(struct Baz x);
    struct P f_p(struct P x);
    struct Q f_q(struct Q x);
    struct AlignedMid f_amid(struct AlignedMid x);
    struct FinalS f_final(struct FinalS x);
    struct MixedPA f_mixed(struct MixedPA x);
    struct D f_d(struct D x);
    struct DerivedRoot f_droot(struct DerivedRoot x);
    struct WithClass f_wclass(struct WithClass x);
    struct WithEnum f_wenum(struct WithEnum x);
    struct NsOnly f_nsonly(struct NsOnly x);
    struct NsShadow f_nsshadow(struct NsShadow x);
    struct PragmaOp f_pragma_op(struct PragmaOp x);
    struct PlainAfterReset f_plain(struct PlainAfterReset x);
}
"#;
        let hdrs = vec![
            CapturedFile {
                logical_path: "include/mod.h".to_owned(),
                bytes: hdr_src.as_bytes().to_vec(),
                digest: "h1".to_owned(),
            },
            CapturedFile {
                logical_path: "include/pack.h".to_owned(),
                bytes: pack_hdr_src.as_bytes().to_vec(),
                digest: "h2".to_owned(),
            },
            CapturedFile {
                logical_path: "include/pragma_op.h".to_owned(),
                bytes: pragma_op_hdr_src.as_bytes().to_vec(),
                digest: "h3".to_owned(),
            },
        ];
        let s = snap("src/lib.cpp", cpp_src);
        let (surf, diags) = super_extract_with_headers(&s, &hdrs);
        assert!(diags.is_empty(), "unexpected diags: {diags:?}");
        let key_of = |sym: &str| {
            surf.imports
                .iter()
                .find(|f| f.symbol == sym)
                .unwrap_or_else(|| panic!("missing import {sym}"))
                .params[0]
                .key
                .as_str()
        };

        // Valid plain and GNU-packed structs remain structural.
        assert_eq!(key_of("f_vec"), "struct{f32,f32}");
        assert_eq!(key_of("f_pack1"), "packed:struct{i8,i32}");
        assert_eq!(key_of("f_pack2"), "packed:struct{i8,i32}");
        assert_eq!(key_of("f_plain"), "struct{i32}");

        // All unsupported layout modifiers, pragma pack, inheritance, final, and collisions fail closed.
        assert_eq!(key_of("f_foo"), "Foo");
        assert_eq!(key_of("f_bar"), "Bar");
        assert_eq!(key_of("f_baz"), "Baz");
        assert_eq!(key_of("f_p"), "P");
        assert_eq!(key_of("f_q"), "Q");
        assert_eq!(key_of("f_amid"), "AlignedMid");
        assert_eq!(key_of("f_final"), "FinalS");
        assert_eq!(key_of("f_mixed"), "MixedPA");
        assert_eq!(key_of("f_d"), "D");
        assert_eq!(key_of("f_droot"), "DerivedRoot");
        assert_eq!(key_of("f_wclass"), "WithClass");
        assert_eq!(key_of("f_wenum"), "WithEnum");
        assert_eq!(key_of("f_nsonly"), "NsOnly");
        assert_eq!(key_of("f_nsshadow"), "NsShadow");
        assert_eq!(key_of("f_pragma_op"), "PragmaOp");
    }

    fn super_extract_with_headers(
        s: &Snapshot,
        headers: &[CapturedFile],
    ) -> (
        utiny_frontend_spi::spi::BridgeAbiSurface,
        Vec<utiny_base::diagnostic::Diagnostic>,
    ) {
        crate::abi::extract_abi_surface_and_checks_with_headers(
            "m",
            "cpp",
            s,
            headers,
            &["src/lib.cpp".to_owned()],
            "aarch64-unknown-linux-gnu",
        )
    }
}

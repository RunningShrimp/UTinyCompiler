//! Lexical ABI surface extractor and dependency scanner for Rust bridge units.

use std::collections::BTreeSet;

use utiny_base::source::{Snapshot, SourceSpan};
use utiny_frontend_spi::spi::{BridgeAbiFunc, BridgeAbiSurface, BridgeAbiType};

#[derive(Debug, Clone, PartialEq, Eq)]
enum TokKind {
    Ident(String),
    Str(String),
    Punct(char),
    Lifetime,
}

#[derive(Debug, Clone)]
struct Tok {
    kind: TokKind,
    start: usize,
    end: usize,
}

/// Tokenizes Rust source while skipping comments (including nested block comments),
/// string/raw-string/byte-string/C-string literals, char literals, and lifetimes.
fn lex_rust(src: &str) -> Vec<Tok> {
    let bytes = src.as_bytes();
    let n = bytes.len();
    let mut i = 0;
    let mut out = Vec::new();

    while i < n {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment.
        if b == b'/' && i + 1 < n && bytes[i + 1] == b'/' {
            while i < n && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Nested block comment.
        if b == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
            let mut depth = 1usize;
            i += 2;
            while i < n && depth > 0 {
                if bytes[i] == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && i + 1 < n && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        // Raw string literals: r"...", r#"..."#, br#"..."#, cr#"..."#.
        if let Some((val, end)) = try_scan_raw_string(bytes, src, i) {
            out.push(Tok {
                kind: TokKind::Str(val),
                start: i,
                end,
            });
            i = end;
            continue;
        }
        // Normal, byte, and C string literals: "...", b"...", c"...".
        if let Some((val, end)) = try_scan_quoted_string(bytes, src, i) {
            out.push(Tok {
                kind: TokKind::Str(val),
                start: i,
                end,
            });
            i = end;
            continue;
        }
        // Byte char literal: b'a', b'\n'.
        if b == b'b' && i + 1 < n && bytes[i + 1] == b'\'' {
            i = skip_char_literal(src, i + 1);
            continue;
        }
        // Char literal vs lifetime.
        if b == b'\'' {
            if let Some(end) = try_scan_char_literal(src, i) {
                i = end;
                continue;
            }
            let start = i;
            i += 1;
            while i < n && is_ident_continue(bytes[i]) {
                i += 1;
            }
            if i > start + 1 {
                out.push(Tok {
                    kind: TokKind::Lifetime,
                    start,
                    end: i,
                });
            }
            continue;
        }
        // Identifier or raw identifier `r#ident`.
        if b == b'r'
            && i + 1 < n
            && bytes[i + 1] == b'#'
            && i + 2 < n
            && is_ident_start(bytes[i + 2])
        {
            let start = i;
            let mut j = i + 2;
            while j < n && is_ident_continue(bytes[j]) {
                j += 1;
            }
            out.push(Tok {
                kind: TokKind::Ident(src[i + 2..j].to_owned()),
                start,
                end: j,
            });
            i = j;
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
            continue;
        }
        // Non-ASCII UTF-8 char (skip safely inside identifiers or symbols).
        if b >= 0x80 {
            let ch = src[i..].chars().next().unwrap_or('\0');
            i += ch.len_utf8().max(1);
            continue;
        }
        out.push(Tok {
            kind: TokKind::Punct(b as char),
            start: i,
            end: i + 1,
        });
        i += 1;
    }

    out
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn try_scan_raw_string(bytes: &[u8], src: &str, start: usize) -> Option<(String, usize)> {
    let mut j = start;
    if bytes.get(j) == Some(&b'b') || bytes.get(j) == Some(&b'c') {
        j += 1;
    }
    if bytes.get(j) != Some(&b'r') {
        return None;
    }
    j += 1;
    let mut hashes = 0usize;
    while bytes.get(j) == Some(&b'#') {
        hashes += 1;
        j += 1;
    }
    if bytes.get(j) != Some(&b'"') {
        return None;
    }
    j += 1;
    let content_start = j;
    while j < bytes.len() {
        if bytes[j] == b'"' {
            let mut matched = 0usize;
            while matched < hashes && bytes.get(j + 1 + matched) == Some(&b'#') {
                matched += 1;
            }
            if matched == hashes {
                let val = src[content_start..j].to_owned();
                return Some((val, j + 1 + hashes));
            }
        }
        j += 1;
    }
    Some((src[content_start..].to_owned(), bytes.len()))
}

fn try_scan_quoted_string(bytes: &[u8], src: &str, start: usize) -> Option<(String, usize)> {
    let mut j = start;
    if bytes.get(j) == Some(&b'b') || bytes.get(j) == Some(&b'c') {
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

fn try_scan_char_literal(src: &str, start: usize) -> Option<usize> {
    let bytes = src.as_bytes();
    let mut j = start + 1;
    if j >= bytes.len() {
        return None;
    }
    if bytes[j] == b'\\' {
        j += 1;
        if j >= bytes.len() {
            return None;
        }
        if bytes[j] == b'u' && bytes.get(j + 1) == Some(&b'{') {
            j += 2;
            while j < bytes.len() && bytes[j] != b'}' {
                j += 1;
            }
            if j >= bytes.len() {
                return None;
            }
            j += 1;
        } else if bytes[j] == b'x' {
            j = (j + 3).min(bytes.len());
        } else {
            let ch = src[j..].chars().next()?;
            j += ch.len_utf8();
        }
        if bytes.get(j) == Some(&b'\'') {
            return Some(j + 1);
        }
        return None;
    }
    let ch = src[j..].chars().next()?;
    let after = j + ch.len_utf8();
    if bytes.get(after) == Some(&b'\'') {
        return Some(after + 1);
    }
    None
}

fn skip_char_literal(src: &str, quote_pos: usize) -> usize {
    try_scan_char_literal(src, quote_pos).unwrap_or(quote_pos + 1)
}

#[derive(Default)]
struct ItemAttrs {
    no_mangle: bool,
    export_name: Option<String>,
    is_weak: bool,
    is_cfg_test: bool,
}

fn parse_attr(toks: &[Tok], mut idx: usize, attrs: &mut ItemAttrs) -> usize {
    // Expects toks[idx] == '#'.
    idx += 1;
    if is_punct(toks.get(idx), '!') {
        // Inner attribute `#![...]`: skip balanced bracket group without attaching.
        idx += 1;
        if is_punct(toks.get(idx), '[') {
            return skip_balanced(toks, idx, '[', ']');
        }
        return idx;
    }
    if !is_punct(toks.get(idx), '[') {
        return idx;
    }
    let end = skip_balanced(toks, idx, '[', ']');
    let inner = &toks[idx + 1..end.saturating_sub(1)];
    if inner.is_empty() {
        return end;
    }
    if (is_ident(inner.first(), "no_mangle") && inner.len() == 1)
        || (is_ident(inner.first(), "unsafe")
            && is_punct(inner.get(1), '(')
            && is_ident(inner.get(2), "no_mangle")
            && is_punct(inner.get(3), ')'))
    {
        attrs.no_mangle = true;
    } else if is_ident(inner.first(), "export_name") && is_punct(inner.get(1), '=') {
        if let Some(TokKind::Str(sym)) = inner.get(2).map(|t| &t.kind) {
            attrs.export_name = Some(sym.clone());
        }
    } else if is_ident(inner.first(), "linkage") && is_punct(inner.get(1), '=') {
        if let Some(TokKind::Str(mode)) = inner.get(2).map(|t| &t.kind) {
            if mode == "weak" {
                attrs.is_weak = true;
            }
        }
    } else if is_ident(inner.first(), "cfg")
        && is_punct(inner.get(1), '(')
        && inner.len() >= 4
        && is_ident(inner.get(2), "test")
        && is_punct(inner.get(3), ')')
    {
        attrs.is_cfg_test = true;
    }
    end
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

fn is_punct(tok: Option<&Tok>, ch: char) -> bool {
    matches!(tok.map(|t| &t.kind), Some(TokKind::Punct(c)) if *c == ch)
}

fn is_ident(tok: Option<&Tok>, name: &str) -> bool {
    matches!(tok.map(|t| &t.kind), Some(TokKind::Ident(s)) if s == name)
}

fn is_c_abi(abi: &str) -> bool {
    matches!(abi, "C" | "C-unwind")
}

/// Extracts the public `utiny.abi.v1` export/import surface across `files`.
pub fn extract_abi_surface(
    module_id: &str,
    language_profile: &str,
    snapshot: &Snapshot,
    files: &[String],
) -> BridgeAbiSurface {
    let file_set: BTreeSet<&str> = files.iter().map(String::as_str).collect();
    let mut exports = Vec::new();
    let mut imports = Vec::new();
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
            &mut exports,
            &mut imports,
            &mut has_entry_main,
        );
    }

    exports.sort_by(|a, b| a.symbol.cmp(&b.symbol));
    imports.sort_by(|a, b| a.symbol.cmp(&b.symbol));

    BridgeAbiSurface {
        module_id: module_id.to_owned(),
        language_profile: language_profile.to_owned(),
        exports,
        imports,
        has_entry_main,
    }
}

fn scan_file_abi(
    file: &str,
    src: &str,
    exports: &mut Vec<BridgeAbiFunc>,
    imports: &mut Vec<BridgeAbiFunc>,
    has_entry_main: &mut bool,
) {
    let toks = lex_rust(src);
    let mut i = 0;
    let mut brace_depth = 0usize;
    let mut attrs = ItemAttrs::default();

    while i < toks.len() {
        if brace_depth == 0 && is_punct(toks.get(i), '#') {
            let is_inner = is_punct(toks.get(i + 1), '!');
            i = parse_attr(&toks, i, &mut attrs);
            if is_inner {
                attrs = ItemAttrs::default();
            }
            continue;
        }

        if is_punct(toks.get(i), '{') {
            brace_depth += 1;
            attrs = ItemAttrs::default();
            i += 1;
            continue;
        }
        if is_punct(toks.get(i), '}') {
            brace_depth = brace_depth.saturating_sub(1);
            attrs = ItemAttrs::default();
            i += 1;
            continue;
        }
        if brace_depth != 0 {
            i += 1;
            continue;
        }

        // Top-level item: check `[unsafe] extern "C" { ... }` import block.
        let mut cursor = i;
        let is_pub_bare = is_ident(toks.get(cursor), "pub") && !is_punct(toks.get(cursor + 1), '(');
        if is_ident(toks.get(cursor), "pub") {
            cursor += 1;
            if is_punct(toks.get(cursor), '(') {
                cursor = skip_balanced(&toks, cursor, '(', ')');
            }
        }
        if is_ident(toks.get(cursor), "unsafe") {
            cursor += 1;
        }
        if is_ident(toks.get(cursor), "extern") {
            let abi_ok = match toks.get(cursor + 1).map(|t| &t.kind) {
                Some(TokKind::Str(abi)) => is_c_abi(abi),
                _ => false,
            };
            if abi_ok && is_punct(toks.get(cursor + 2), '{') {
                let block_end = skip_balanced(&toks, cursor + 2, '{', '}');
                if !attrs.is_cfg_test {
                    scan_extern_block(
                        file,
                        &toks[cursor + 3..block_end.saturating_sub(1)],
                        imports,
                    );
                }
                attrs = ItemAttrs::default();
                i = block_end;
                continue;
            }
            // Otherwise `[pub] [unsafe] extern "C" fn ...`.
            if abi_ok && is_ident(toks.get(cursor + 2), "fn") {
                let fn_start = toks[cursor + 2].start;
                if let Some((func, next_idx)) = parse_fn_sig(file, &toks, cursor + 2, fn_start) {
                    if func.symbol == "main" {
                        *has_entry_main = true;
                    }
                    let wants_export = attrs.no_mangle || attrs.export_name.is_some();
                    if is_pub_bare && wants_export && !attrs.is_cfg_test {
                        let symbol = attrs.export_name.clone().unwrap_or(func.symbol);
                        exports.push(BridgeAbiFunc {
                            symbol,
                            params: func.params,
                            ret: func.ret,
                            is_exported: true,
                            is_hidden: false,
                            is_weak: attrs.is_weak,
                            source: func.source,
                        });
                    }
                    attrs = ItemAttrs::default();
                    i = next_idx;
                    continue;
                }
            }
        }

        // Plain top-level `fn main(...)` (with optional visibility/unsafe/async/const).
        let mut main_cursor = cursor;
        while matches!(
            toks.get(main_cursor).map(|t| &t.kind),
            Some(TokKind::Ident(s)) if matches!(s.as_str(), "const" | "async" | "unsafe")
        ) {
            main_cursor += 1;
        }
        if is_ident(toks.get(main_cursor), "fn")
            && is_ident(toks.get(main_cursor + 1), "main")
            && is_punct(toks.get(main_cursor + 2), '(')
        {
            *has_entry_main = true;
        }

        // Reset pending attrs once we pass an item terminator or non-modifier token.
        if is_punct(toks.get(i), ';')
            || matches!(
                toks.get(i).map(|t| &t.kind),
                Some(TokKind::Ident(s))
                    if matches!(
                        s.as_str(),
                        "fn" | "struct" | "enum" | "trait" | "impl" | "mod" | "type" | "const" | "static" | "use"
                    )
            )
        {
            attrs = ItemAttrs::default();
        }
        i += 1;
    }
}

fn scan_extern_block(file: &str, toks: &[Tok], imports: &mut Vec<BridgeAbiFunc>) {
    let mut i = 0;
    let mut attrs = ItemAttrs::default();
    while i < toks.len() {
        if is_punct(toks.get(i), '#') {
            i = parse_attr(toks, i, &mut attrs);
            continue;
        }
        let mut cursor = i;
        if is_ident(toks.get(cursor), "pub") {
            cursor += 1;
            if is_punct(toks.get(cursor), '(') {
                cursor = skip_balanced(toks, cursor, '(', ')');
            }
        }
        if is_ident(toks.get(cursor), "safe") || is_ident(toks.get(cursor), "unsafe") {
            cursor += 1;
        }
        if is_ident(toks.get(cursor), "fn") {
            let fn_start = toks[cursor].start;
            if let Some((mut func, next_idx)) = parse_fn_sig(file, toks, cursor, fn_start) {
                if !attrs.is_cfg_test {
                    func.is_exported = false;
                    func.is_hidden = false;
                    imports.push(func);
                }
                attrs = ItemAttrs::default();
                i = next_idx;
                continue;
            }
        }
        if is_punct(toks.get(i), ';') {
            attrs = ItemAttrs::default();
        }
        i += 1;
    }
}

fn parse_fn_sig(
    file: &str,
    toks: &[Tok],
    fn_idx: usize,
    fn_start: usize,
) -> Option<(BridgeAbiFunc, usize)> {
    let name_tok = toks.get(fn_idx + 1)?;
    let TokKind::Ident(name) = &name_tok.kind else {
        return None;
    };
    let name_end = name_tok.end;
    let mut cursor = fn_idx + 2;
    if is_punct(toks.get(cursor), '<') {
        cursor = skip_balanced(toks, cursor, '<', '>');
    }
    if !is_punct(toks.get(cursor), '(') {
        return None;
    }
    let params_end = skip_balanced(toks, cursor, '(', ')');
    let params = parse_params(&toks[cursor + 1..params_end.saturating_sub(1)]);
    cursor = params_end;

    let mut ret = None;
    if is_punct(toks.get(cursor), '-') && is_punct(toks.get(cursor + 1), '>') {
        cursor += 2;
        let ret_start = cursor;
        let mut angle = 0usize;
        let mut paren = 0usize;
        let mut bracket = 0usize;
        while cursor < toks.len() {
            let stop = angle == 0
                && paren == 0
                && bracket == 0
                && (is_punct(toks.get(cursor), '{')
                    || is_punct(toks.get(cursor), ';')
                    || is_ident(toks.get(cursor), "where"));
            if stop {
                break;
            }
            match toks[cursor].kind {
                TokKind::Punct('<') => angle += 1,
                TokKind::Punct('>') => angle = angle.saturating_sub(1),
                TokKind::Punct('(') => paren += 1,
                TokKind::Punct(')') => paren = paren.saturating_sub(1),
                TokKind::Punct('[') => bracket += 1,
                TokKind::Punct(']') => bracket = bracket.saturating_sub(1),
                _ => {}
            }
            cursor += 1;
        }
        let ret_tokens = &toks[ret_start..cursor];
        let ret_str = tokens_to_type_string(ret_tokens);
        ret = map_rust_ret_type(&ret_str);
    }

    Some((
        BridgeAbiFunc {
            symbol: name.clone(),
            params,
            ret,
            is_exported: false,
            is_hidden: false,
            is_weak: false,
            source: Some(SourceSpan {
                file: file.to_owned(),
                start: fn_start,
                end: name_end,
            }),
        },
        cursor,
    ))
}

fn parse_params(toks: &[Tok]) -> Vec<BridgeAbiType> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut angle = 0usize;
    let mut paren = 0usize;
    let mut bracket = 0usize;

    for i in 0..=toks.len() {
        let is_sep = i == toks.len()
            || (angle == 0 && paren == 0 && bracket == 0 && is_punct(toks.get(i), ','));
        if !is_sep {
            if let Some(t) = toks.get(i) {
                match t.kind {
                    TokKind::Punct('<') => angle += 1,
                    TokKind::Punct('>') => angle = angle.saturating_sub(1),
                    TokKind::Punct('(') => paren += 1,
                    TokKind::Punct(')') => paren = paren.saturating_sub(1),
                    TokKind::Punct('[') => bracket += 1,
                    TokKind::Punct(']') => bracket = bracket.saturating_sub(1),
                    _ => {}
                }
            }
            continue;
        }
        let slice = &toks[start..i];
        start = i + 1;
        if slice.is_empty() {
            continue;
        }
        // Skip C variadic `...` marker.
        if slice.iter().all(|t| is_punct(Some(t), '.')) {
            continue;
        }
        // Find top-level `:` separating pattern from type.
        let mut colon = None;
        let mut a = 0usize;
        let mut p = 0usize;
        let mut b = 0usize;
        for (idx, t) in slice.iter().enumerate() {
            match t.kind {
                TokKind::Punct('<') => a += 1,
                TokKind::Punct('>') => a = a.saturating_sub(1),
                TokKind::Punct('(') => p += 1,
                TokKind::Punct(')') => p = p.saturating_sub(1),
                TokKind::Punct('[') => b += 1,
                TokKind::Punct(']') => b = b.saturating_sub(1),
                TokKind::Punct(':') if a == 0 && p == 0 && b == 0 => {
                    // Skip `::` path separator.
                    if is_punct(slice.get(idx + 1), ':')
                        || (idx > 0 && is_punct(slice.get(idx - 1), ':'))
                    {
                        continue;
                    }
                    colon = Some(idx);
                    break;
                }
                _ => {}
            }
        }
        if let Some(cidx) = colon {
            let ty_str = tokens_to_type_string(&slice[cidx + 1..]);
            if let Some(mapped) = map_rust_type(&ty_str) {
                out.push(mapped);
            }
        }
    }
    out
}

fn tokens_to_type_string(toks: &[Tok]) -> String {
    let mut s = String::new();
    for (idx, t) in toks.iter().enumerate() {
        if idx > 0 {
            let prev = &toks[idx - 1].kind;
            let need_space = matches!(
                (prev, &t.kind),
                (TokKind::Ident(_), TokKind::Ident(_))
                    | (TokKind::Ident(_), TokKind::Str(_))
                    | (TokKind::Str(_), TokKind::Ident(_))
                    | (TokKind::Lifetime, TokKind::Ident(_))
            );
            if need_space {
                s.push(' ');
            }
        }
        match &t.kind {
            TokKind::Ident(id) => s.push_str(id),
            TokKind::Str(lit) => {
                s.push('"');
                s.push_str(lit);
                s.push('"');
            }
            TokKind::Punct(c) => s.push(*c),
            TokKind::Lifetime => s.push('\''),
        }
    }
    s
}

fn strip_ffi_prefixes(raw: &str) -> &str {
    let mut s = raw.trim();
    if let Some(stripped) = s.strip_prefix("::") {
        s = stripped;
    }
    for prefix in [
        "core::ffi::",
        "std::ffi::",
        "core::os::raw::",
        "std::os::raw::",
        "libc::",
    ] {
        if let Some(stripped) = s.strip_prefix(prefix) {
            return stripped;
        }
    }
    s
}

fn map_rust_ret_type(raw: &str) -> Option<BridgeAbiType> {
    let s = raw.trim();
    if s.is_empty() || s == "()" {
        return None;
    }
    map_rust_type(s)
}

/// Maps a Rust FFI type spelling to the canonical `utiny.abi.v1` key and C spelling.
pub fn map_rust_type(raw: &str) -> Option<BridgeAbiType> {
    let s = raw.trim();
    if s.is_empty() || s == "()" {
        return None;
    }
    if s.starts_with("*const")
        || s.starts_with("*mut")
        || s.starts_with("extern \"C\" fn")
        || s.starts_with("extern \"C-unwind\" fn")
        || s.starts_with("unsafe extern \"C\" fn")
        || s.starts_with("unsafe extern \"C-unwind\" fn")
        || (s.starts_with("Option<") && s.contains("fn("))
    {
        return Some(BridgeAbiType {
            key: "ptr".to_owned(),
            c_spelling: "void *".to_owned(),
        });
    }
    let norm = strip_ffi_prefixes(s);
    let (key, c_spelling) = match norm {
        "bool" => ("i1", "bool"),
        "i8" | "c_schar" => ("i8", "int8_t"),
        "u8" | "c_uchar" => ("i8", "uint8_t"),
        "c_char" => ("i8", "char"),
        "i16" | "c_short" => ("i16", "int16_t"),
        "u16" | "c_ushort" => ("i16", "uint16_t"),
        "i32" | "c_int" => ("i32", "int32_t"),
        "u32" | "c_uint" => ("i32", "uint32_t"),
        "i64" | "isize" | "c_long" | "c_longlong" => ("i64", "int64_t"),
        "u64" | "usize" | "c_ulong" | "c_ulonglong" => ("i64", "uint64_t"),
        "i128" => ("i128", "__int128"),
        "u128" => ("i128", "unsigned __int128"),
        "f32" | "c_float" => ("f32", "float"),
        "f64" | "c_double" => ("f64", "double"),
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

/// Scans Rust source (ignoring comments and strings) for `mod foo;` declarations
/// and `use <root>::<seg>` imports so `WorkspaceDiscoverer` builds deterministic graphs.
pub fn extract_rust_deps(src: &str) -> (Vec<String>, Vec<String>) {
    let toks = lex_rust(src);
    let mut mod_decls = BTreeSet::new();
    let mut use_targets = BTreeSet::new();
    let mut brace_depth = 0usize;
    let mut i = 0;

    while i < toks.len() {
        if is_punct(toks.get(i), '{') {
            brace_depth += 1;
            i += 1;
            continue;
        }
        if is_punct(toks.get(i), '}') {
            brace_depth = brace_depth.saturating_sub(1);
            i += 1;
            continue;
        }
        if brace_depth == 0 && is_ident(toks.get(i), "mod") {
            if let Some(TokKind::Ident(name)) = toks.get(i + 1).map(|t| &t.kind) {
                if is_punct(toks.get(i + 2), ';') {
                    mod_decls.insert(name.clone());
                }
            }
        }
        if brace_depth == 0 && is_ident(toks.get(i), "use") {
            let mut j = i + 1;
            let mut parts = Vec::new();
            while j < toks.len() && !is_punct(toks.get(j), ';') && !is_punct(toks.get(j), '{') {
                if let Some(TokKind::Ident(seg)) = toks.get(j).map(|t| &t.kind) {
                    parts.push(seg.clone());
                }
                j += 1;
            }
            if parts.len() >= 2 {
                use_targets.insert(format!("{}::{}", parts[0], parts[1]));
            }
            i = j;
            continue;
        }
        i += 1;
    }

    (
        mod_decls.into_iter().collect(),
        use_targets.into_iter().collect(),
    )
}

#[cfg(test)]
mod tests {
    use crate::abi::{extract_abi_surface, extract_rust_deps, map_rust_type};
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
    fn extracts_exports_imports_and_ignores_comments_and_private() {
        let src = r##"
// #[unsafe(no_mangle)] pub extern "C" fn fake_comment(x: i32) -> i32 { x }
/* outer /* nested */ #[no_mangle] pub extern "C" fn fake_block() {} */
const RAW: &str = r#"fn main() {} #[no_mangle] pub extern "C" fn fake_raw() {}"#;
const CH: char = '{';

unsafe extern "C" {
    fn c_add(a: core::ffi::c_int, b: *const u8) -> std::ffi::c_double;
    safe fn c_flag(ok: bool);
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_ok(x: i32, p: *mut u8, cb: Option<extern "C" fn(i32)>) -> u64 {
    let _ = (RAW, CH, cb, p);
    x as u64
}

#[no_mangle]
#[export_name = "custom_sym"]
pub unsafe extern "C" fn renamed(a: usize) -> f32 { a as f32 }

#[unsafe(no_mangle)]
extern "C" fn private_hidden(x: i32) -> i32 { x }

pub fn mangled_rust(x: i32) -> i32 { x }

fn main() {}
"##;
        let s = snap("src/lib.rs", src);
        let surf = extract_abi_surface("calc", "rust", &s, &["src/lib.rs".to_owned()]);
        assert!(surf.has_entry_main);
        assert_eq!(surf.exports.len(), 2);
        assert_eq!(surf.exports[0].symbol, "custom_sym");
        assert_eq!(surf.exports[0].params[0].key, "i64");
        assert_eq!(surf.exports[0].ret.as_ref().unwrap().key, "f32");
        assert_eq!(surf.exports[1].symbol, "rust_ok");
        assert_eq!(surf.exports[1].params.len(), 3);
        assert_eq!(surf.exports[1].params[0].key, "i32");
        assert_eq!(surf.exports[1].params[1].key, "ptr");
        assert_eq!(surf.exports[1].params[2].key, "ptr");
        assert_eq!(surf.exports[1].ret.as_ref().unwrap().key, "i64");
        assert_eq!(surf.imports.len(), 2);
        assert_eq!(surf.imports[0].symbol, "c_add");
        assert_eq!(surf.imports[0].params[0].key, "i32");
        assert_eq!(surf.imports[0].params[1].key, "ptr");
        assert_eq!(surf.imports[0].ret.as_ref().unwrap().key, "f64");
        assert_eq!(surf.imports[1].symbol, "c_flag");
        assert!(surf.imports[1].ret.is_none());
        assert_eq!(map_rust_type("core::ffi::c_char").unwrap().key, "i8");
        assert_eq!(map_rust_type("i128").unwrap().key, "i128");
        assert!(map_rust_type("()").is_none());
    }

    #[test]
    fn extracts_mod_and_use_dependencies() {
        let (mods, uses) =
            extract_rust_deps("pub mod math;\nuse crate::util::foo;\n// mod fake;\n");
        assert_eq!(mods, vec!["math"]);
        assert_eq!(uses, vec!["crate::util"]);
    }
}

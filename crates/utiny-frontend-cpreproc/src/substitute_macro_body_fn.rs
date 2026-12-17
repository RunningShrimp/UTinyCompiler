use super::*;

/// Marker for an empty variadic argument in a `##` operand position. GNU
/// comma elision (`, ##X` / `X ## ,` with empty `X`) deletes the comma;
/// C11 leaves that paste as a placemarker identity, so the marker is only
/// consumed by the paste-collapse pass below.
const EMPTY_VA_PIECE: &str = "\u{1}EMPTY_VA";

/// Does the token at `body[word_start..word_end]` sit next to a `##` paste
/// operator (C11 6.10.3.1p1 exception)? Checks the nearest non-whitespace
/// bytes before and after the word.
fn paste_adjacent(body: &str, word_start: usize, word_end: usize) -> bool {
    let b = body.as_bytes();
    let mut j = word_start;
    while j > 0 && (b[j - 1] as char).is_ascii_whitespace() {
        j -= 1;
    }
    if j >= 2 && b[j - 1] == b'#' && b[j - 2] == b'#' {
        return true;
    }
    let mut k = word_end;
    while k < b.len() && (b[k] as char).is_ascii_whitespace() {
        k += 1;
    }
    k + 1 < b.len() && b[k] == b'#' && b[k + 1] == b'#'
}

/// Substitute macro parameters into `body`. `args` carry the raw argument
/// spelling (required for # stringify and ## paste operands); `args_expanded`
/// carry the fully macro-expanded arguments used everywhere else per C11
/// 6.10.3.1p1. `escapes_backslashes` selects the `#` stringize escaping rule:
/// C11 modes double backslashes (6.10.3.2p2), asm-cpp keeps them verbatim
/// like clang's `-x assembler-with-cpp` (measured 2026-12-18).
pub(crate) fn substitute_macro_body(
    body: &str,
    params: &[String],
    variadic: bool,
    args: &[String],
    args_expanded: &[String],
    escapes_backslashes: bool,
) -> String {
    let mut param_map: BTreeMap<&str, (String, String)> = BTreeMap::new();
    for (idx, p) in params.iter().enumerate() {
        let raw = args.get(idx).cloned().unwrap_or_default();
        let expanded = args_expanded
            .get(idx)
            .cloned()
            .unwrap_or_else(|| raw.clone());
        param_map.insert(p.as_str(), (raw, expanded));
    }
    let va_args = if variadic && args.len() > params.len() {
        args[params.len()..].join(", ")
    } else {
        String::new()
    };
    let va_args_expanded = if variadic && args_expanded.len() > params.len() {
        args_expanded[params.len()..].join(", ")
    } else {
        va_args.clone()
    };

    // Tokenize body into words/ops/spaces, handling `#param` stringify & `##` paste
    let mut pieces: Vec<String> = Vec::new();
    let bytes = body.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' && bytes.get(i + 1) == Some(&b'#') {
            pieces.push("##".to_owned());
            i += 2;
            continue;
        }
        if bytes[i] == b'#' {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            let s = j;
            while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
            let pname = &body[s..j];
            if let Some(val) = param_map.get(pname) {
                // Stringify (C11 6.10.3.2p2): the spelling of the argument
                // *before* macro replacement is converted.
                let escaped = if escapes_backslashes {
                    val.0.replace('\\', "\\\\").replace('"', "\\\"")
                } else {
                    val.0.replace('"', "\\\"")
                };
                pieces.push(format!("\"{escaped}\""));
                i = j;
                continue;
            }
            if pname == "__VA_ARGS__" && variadic {
                // GNU named-variadic bodies are renamed `#x` -> `#__VA_ARGS__`,
                // so stringize must accept the variadic operand too; the raw
                // joined spelling keeps C11 6.10.3.2p2 semantics.
                let escaped = if escapes_backslashes {
                    va_args.replace('\\', "\\\\").replace('"', "\\\"")
                } else {
                    va_args.replace('"', "\\\"")
                };
                pieces.push(format!("\"{escaped}\""));
                i = j;
                continue;
            }
            pieces.push("#".to_owned());
            i += 1;
            continue;
        }
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let s = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let w = &body[s..i];
            if w == "__VA_OPT__" && variadic {
                let mut k = i;
                while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                    k += 1;
                }
                if k < bytes.len() && bytes[k] == b'(' {
                    let content_start = k + 1;
                    let mut depth = 1usize;
                    k += 1;
                    while k < bytes.len() && depth > 0 {
                        if bytes[k] == b'"' || bytes[k] == b'\'' {
                            k = skip_quoted(bytes, k);
                            continue;
                        }
                        if bytes[k] == b'(' {
                            depth += 1;
                        } else if bytes[k] == b')' {
                            depth -= 1;
                        }
                        k += 1;
                    }
                    let content_end = k.saturating_sub(1);
                    if !va_args.trim().is_empty() && content_end >= content_start {
                        let inner = &body[content_start..content_end];
                        pieces.push(substitute_macro_body(
                            inner,
                            params,
                            variadic,
                            args,
                            args_expanded,
                            escapes_backslashes,
                        ));
                    }
                    i = k;
                    continue;
                }
            }
            if w == "__VA_ARGS__" && variadic {
                if paste_adjacent(body, s, i) {
                    if va_args.trim().is_empty() {
                        pieces.push(EMPTY_VA_PIECE.to_owned());
                    } else {
                        pieces.push(va_args.clone());
                    }
                } else {
                    pieces.push(va_args_expanded.clone());
                }
            } else if let Some((raw, expanded)) = param_map.get(w) {
                // C11 6.10.3.1p1: arguments are completely macro-expanded before
                // substitution, except where the parameter is an operand of # or
                // ##; those keep the raw spelling.
                if paste_adjacent(body, s, i) {
                    pieces.push(raw.clone());
                } else {
                    pieces.push(expanded.clone());
                }
            } else {
                pieces.push(w.to_owned());
            }
            continue;
        }
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let s = i;
            i = skip_quoted(bytes, i);
            pieces.push(body[s..i].to_owned());
            continue;
        }
        pieces.push((bytes[i] as char).to_string());
        i += 1;
    }

    // Collapse `##` paste operators (trimming surrounding spaces), with GNU
    // comma elision: `, ##X` / `X ## ,` drop the comma when `X` expanded to
    // nothing (linux/args.h `COUNT_ARGS`).
    let mut out = String::new();
    let mut idx = 0;
    let mut pending_empty_va = false;
    while idx < pieces.len() {
        if pieces[idx] == EMPTY_VA_PIECE {
            pending_empty_va = true;
            idx += 1;
            continue;
        }
        if pieces[idx] == "##" {
            if pending_empty_va {
                let mut j = idx + 1;
                while j < pieces.len() && pieces[j].chars().all(|c| c.is_ascii_whitespace()) {
                    j += 1;
                }
                if j < pieces.len() && pieces[j] == "," {
                    idx = j + 1;
                    while idx < pieces.len() && pieces[idx].chars().all(|c| c.is_ascii_whitespace())
                    {
                        idx += 1;
                    }
                    pending_empty_va = false;
                    continue;
                }
            }
            while out.ends_with(|c: char| c.is_ascii_whitespace()) {
                out.pop();
            }
            if out.ends_with(',') {
                let mut j = idx + 1;
                while j < pieces.len() && pieces[j].chars().all(|c| c.is_ascii_whitespace()) {
                    j += 1;
                }
                if j < pieces.len() && pieces[j] == EMPTY_VA_PIECE {
                    out.pop();
                    pending_empty_va = false;
                    idx = j + 1;
                    continue;
                }
            }
            idx += 1;
            while idx < pieces.len() && pieces[idx].chars().all(|c| c.is_ascii_whitespace()) {
                idx += 1;
            }
            continue;
        }
        pending_empty_va = false;
        out.push_str(&pieces[idx]);
        idx += 1;
    }
    out
}

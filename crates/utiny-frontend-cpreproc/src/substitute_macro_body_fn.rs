use super::*;

pub(crate) fn substitute_macro_body(
    body: &str,
    params: &[String],
    variadic: bool,
    args: &[String],
) -> String {
    let mut param_map: BTreeMap<&str, String> = BTreeMap::new();
    for (idx, p) in params.iter().enumerate() {
        param_map.insert(p.as_str(), args.get(idx).cloned().unwrap_or_default());
    }
    let va_args = if variadic && args.len() > params.len() {
        args[params.len()..].join(", ")
    } else {
        String::new()
    };

    // Tokenize body into words/ops/spaces, handling `#param` stringify & `##` token paste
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
                let escaped = val.replace('\\', "\\\\").replace('"', "\\\"");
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
                            let q = bytes[k];
                            k += 1;
                            while k < bytes.len() {
                                if bytes[k] == b'\\' && k + 1 < bytes.len() {
                                    k += 2;
                                    continue;
                                }
                                if bytes[k] == q {
                                    k += 1;
                                    break;
                                }
                                k += 1;
                            }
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
                        pieces.push(substitute_macro_body(inner, params, variadic, args));
                    }
                    i = k;
                    continue;
                }
            }
            if w == "__VA_ARGS__" && variadic {
                pieces.push(va_args.clone());
            } else if let Some(val) = param_map.get(w) {
                pieces.push(val.clone());
            } else {
                pieces.push(w.to_owned());
            }
            continue;
        }
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let q = bytes[i];
            let s = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == q {
                    i += 1;
                    break;
                }
                i += 1;
            }
            pieces.push(body[s..i].to_owned());
            continue;
        }
        pieces.push((bytes[i] as char).to_string());
        i += 1;
    }

    // Collapse `##` paste operators (trimming surrounding spaces)
    let mut out = String::new();
    let mut idx = 0;
    while idx < pieces.len() {
        if pieces[idx] == "##" {
            while out.ends_with(|c: char| c.is_ascii_whitespace()) {
                out.pop();
            }
            idx += 1;
            while idx < pieces.len() && pieces[idx].chars().all(|c| c.is_ascii_whitespace()) {
                idx += 1;
            }
            continue;
        }
        out.push_str(&pieces[idx]);
        idx += 1;
    }
    out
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

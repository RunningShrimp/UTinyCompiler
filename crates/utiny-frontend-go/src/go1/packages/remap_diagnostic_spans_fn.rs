use super::*;

/// Remaps rewritten-file byte spans in a diagnostic back to original source byte offsets.
pub fn remap_diagnostic_spans(diag: &mut Diagnostic, span_maps: &BTreeMap<String, SpanMap>) {
    let map_range = |file: &str, start: usize, end: usize| -> Option<(usize, usize)> {
        let entries = span_maps.get(file)?;
        if entries.is_empty() {
            return None;
        }
        let mut orig_start = None;
        let mut orig_end = None;
        for (rw, orig) in entries {
            if rw.end > start && rw.start < end.max(start + 1) {
                orig_start = Some(orig_start.map_or(orig.start, |cur: usize| cur.min(orig.start)));
                orig_end = Some(orig_end.map_or(orig.end, |cur: usize| cur.max(orig.end)));
            }
        }
        orig_start.zip(orig_end)
    };
    if let Some(primary) = diag.primary.as_deref_mut() {
        if let Some((s, e)) = map_range(&primary.file, primary.start, primary.end) {
            primary.start = s;
            primary.end = e;
        }
    }
    for rel in diag.related.iter_mut() {
        if let Some((s, e)) = map_range(&rel.file, rel.start, rel.end) {
            rel.start = s;
            rel.end = e;
        }
    }
}

/// Appends canonical exported-only API declarations (signatures/types/consts/vars, excluding
/// function bodies and unexported symbols) into `out` to compute a stable `InterfaceDigest`.
pub(super) fn collect_exported_interface(toks: &[Token<'_>], out: &mut Vec<u8>) {
    let mut i = 0;
    let mut depth = 0usize;
    while i < toks.len() {
        let t = toks[i].text;
        if t == "{" {
            depth += 1;
            i += 1;
            continue;
        }
        if t == "}" {
            depth = depth.saturating_sub(1);
            i += 1;
            continue;
        }
        if depth != 0 {
            i += 1;
            continue;
        }
        match t {
            "func" => {
                let sig_start = i;
                let mut j = i + 1;
                if toks.get(j).map(|x| x.text) == Some("(") {
                    let mut p = 0usize;
                    while j < toks.len() {
                        if toks[j].text == "(" {
                            p += 1;
                        } else if toks[j].text == ")" {
                            p -= 1;
                            if p == 0 {
                                j += 1;
                                break;
                            }
                        }
                        j += 1;
                    }
                }
                let is_pub = toks
                    .get(j)
                    .is_some_and(|x| is_identifier(x.text) && is_exported(x.text));
                // Advance to body `{` or `;`
                let mut sig_end = j;
                while sig_end < toks.len() && toks[sig_end].text != "{" && toks[sig_end].text != ";"
                {
                    sig_end += 1;
                }
                if is_pub {
                    for tok in &toks[sig_start..sig_end] {
                        out.extend_from_slice(tok.text.as_bytes());
                        out.push(b' ');
                    }
                    out.push(b'\n');
                }
                i = sig_end;
                continue;
            }
            "type" => {
                let start = i;
                let is_pub = toks
                    .get(i + 1)
                    .is_some_and(|x| is_identifier(x.text) && is_exported(x.text));
                let mut j = i + 1;
                let mut d = 0usize;
                while j < toks.len() {
                    if matches!(toks[j].text, "{" | "(" | "[") {
                        d += 1;
                    } else if matches!(toks[j].text, "}" | ")" | "]") {
                        d = d.saturating_sub(1);
                    } else if toks[j].text == ";" && d == 0 {
                        j += 1;
                        break;
                    }
                    j += 1;
                }
                if is_pub {
                    for tok in &toks[start..j] {
                        out.extend_from_slice(tok.text.as_bytes());
                        out.push(b' ');
                    }
                    out.push(b'\n');
                }
                i = j;
                continue;
            }
            "const" | "var" => {
                let start = i;
                let mut j = i + 1;
                let mut has_pub = false;
                if toks.get(j).map(|x| x.text) == Some("(") {
                    let mut d = 0usize;
                    while j < toks.len() {
                        if toks[j].text == "(" {
                            d += 1;
                        } else if toks[j].text == ")" {
                            d = d.saturating_sub(1);
                            if d == 0 {
                                j += 1;
                                break;
                            }
                        } else if d == 1 && is_identifier(toks[j].text) && is_exported(toks[j].text)
                        {
                            has_pub = true;
                        }
                        j += 1;
                    }
                } else {
                    if toks
                        .get(j)
                        .is_some_and(|x| is_identifier(x.text) && is_exported(x.text))
                    {
                        has_pub = true;
                    }
                    while j < toks.len() && toks[j].text != ";" {
                        j += 1;
                    }
                }
                if has_pub {
                    for tok in &toks[start..j] {
                        out.extend_from_slice(tok.text.as_bytes());
                        out.push(b' ');
                    }
                    out.push(b'\n');
                }
                i = j;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
}

pub(super) fn parse_pkg_and_imports(
    toks: &[Token<'_>],
    file: &str,
) -> DiagnosticResult<(String, Vec<ImportSpec>)> {
    let mut i = 0;
    while i < toks.len() && toks[i].text == ";" {
        i += 1;
    }
    if toks.get(i).map(|t| t.text) != Some("package") {
        return Err(go1_error(
            file,
            0..0,
            "E-GO1-SYNTAX",
            "parse",
            "expected package declaration",
        ));
    }
    let Some(name_tok) = toks.get(i + 1) else {
        return Err(go1_error(
            file,
            0..0,
            "E-GO1-SYNTAX",
            "parse",
            "expected package name",
        ));
    };
    let pkg_name = name_tok.text.to_owned();
    i += 2;
    if toks.get(i).map(|t| t.text) == Some(";") {
        i += 1;
    }
    let mut imports = Vec::new();
    while i < toks.len() {
        if toks[i].text == ";" {
            i += 1;
            continue;
        }
        if toks[i].text != "import" {
            break;
        }
        i += 1;
        if toks.get(i).map(|t| t.text) == Some("(") {
            i += 1;
            while i < toks.len() && toks[i].text != ")" {
                if toks[i].text == ";" {
                    i += 1;
                    continue;
                }
                let (spec, next_i) = parse_one_import(toks, i, file)?;
                imports.push(spec);
                i = next_i;
                if toks.get(i).map(|t| t.text) == Some(";") {
                    i += 1;
                }
            }
            if toks.get(i).map(|t| t.text) == Some(")") {
                i += 1;
            }
        } else {
            let (spec, next_i) = parse_one_import(toks, i, file)?;
            imports.push(spec);
            i = next_i;
        }
        if toks.get(i).map(|t| t.text) == Some(";") {
            i += 1;
        }
    }
    Ok((pkg_name, imports))
}

pub(super) fn parse_one_import(
    toks: &[Token<'_>],
    mut i: usize,
    file: &str,
) -> DiagnosticResult<(ImportSpec, usize)> {
    let mut alias = None;
    if let Some(t) = toks.get(i) {
        if t.text == "." || t.text == "_" || (!t.text.starts_with('"') && !t.text.starts_with('`'))
        {
            alias = Some(t.text.to_owned());
            i += 1;
        }
    }
    let Some(path_tok) = toks.get(i) else {
        return Err(go1_error(
            file,
            0..0,
            "E-GO1-SYNTAX",
            "parse",
            "expected import path string",
        ));
    };
    let path = path_tok
        .text
        .trim_matches(|c| c == '"' || c == '`')
        .to_owned();
    Ok((
        ImportSpec {
            alias,
            path,
            file: file.to_owned(),
            span: path_tok.span.clone(),
        },
        i + 1,
    ))
}

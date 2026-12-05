use super::*;

impl<'a> Preprocessor<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn expand_text(
        &mut self,
        file: &str,
        line_no: usize,
        call_span: &Range<usize>,
        input: &str,
        hide: &mut BTreeSet<String>,
        depth: usize,
        record_sites: bool,
        base_out_offset: usize,
    ) -> DiagnosticResult<String> {
        if depth > MAX_MACRO_DEPTH {
            return Err(pp_err(
                file,
                call_span.clone(),
                "E-PP-DEPTH",
                format!("macro expansion depth exceeded maximum ({MAX_MACRO_DEPTH})"),
            ));
        }
        let mut out = String::with_capacity(input.len());
        let bytes = input.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            if b == b'"' || b == b'\'' {
                let quote = b;
                let start = i;
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == quote {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                out.push_str(&input[start..i]);
                continue;
            }
            if b.is_ascii_alphabetic() || b == b'_' {
                let start = i;
                i += 1;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let ident = &input[start..i];
                if ident == "__LINE__" {
                    out.push_str(&line_no.to_string());
                    continue;
                }
                if ident == "__FILE__" {
                    out.push('"');
                    out.push_str(file);
                    out.push('"');
                    continue;
                }
                if !hide.contains(ident) {
                    if let Some(mdef) = self.macros.get(ident).cloned() {
                        if let Some(ref params) = mdef.params {
                            // Function-like macro requires `(`
                            let mut j = i;
                            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                                j += 1;
                            }
                            if j < bytes.len() && bytes[j] == b'(' {
                                let (args, end_pos) =
                                    parse_macro_args(input, j + 1).ok_or_else(|| {
                                        pp_err(
                                            file,
                                            call_span.clone(),
                                            "E-PP-DIRECTIVE",
                                            format!("unterminated invocation of macro {ident}"),
                                        )
                                    })?;
                                i = end_pos;
                                let substituted =
                                    substitute_macro_body(&mdef.body, params, mdef.variadic, &args);
                                let site_start = base_out_offset + out.len();
                                hide.insert(ident.to_owned());
                                let expanded = self.expand_text(
                                    file,
                                    line_no,
                                    call_span,
                                    &substituted,
                                    hide,
                                    depth + 1,
                                    false,
                                    site_start,
                                )?;
                                hide.remove(ident);
                                out.push_str(&expanded);
                                if record_sites && !expanded.is_empty() {
                                    self.expansion_sites.push(ExpansionSite {
                                        expanded_range: site_start..site_start + expanded.len(),
                                        call_file: file.to_owned(),
                                        call_span: call_span.clone(),
                                        macro_origin: mdef.origin,
                                    });
                                }
                                continue;
                            }
                        } else {
                            let site_start = base_out_offset + out.len();
                            hide.insert(ident.to_owned());
                            let expanded = self.expand_text(
                                file,
                                line_no,
                                call_span,
                                &mdef.body,
                                hide,
                                depth + 1,
                                false,
                                site_start,
                            )?;
                            hide.remove(ident);
                            out.push_str(&expanded);
                            if record_sites && !expanded.is_empty() {
                                self.expansion_sites.push(ExpansionSite {
                                    expanded_range: site_start..site_start + expanded.len(),
                                    call_file: file.to_owned(),
                                    call_span: call_span.clone(),
                                    macro_origin: mdef.origin,
                                });
                            }
                            continue;
                        }
                    }
                }
                out.push_str(ident);
                continue;
            }
            out.push(b as char);
            i += 1;
        }
        Ok(out)
    }

    pub(crate) fn eval_if_expr(
        &mut self,
        file: &str,
        span: &Range<usize>,
        raw: &str,
    ) -> DiagnosticResult<i64> {
        // First resolve `defined(X)` and `defined X` before macro expansion
        let with_defined = resolve_defined_ops(raw, &self.macros);
        let mut hide = BTreeSet::new();
        let expanded = self.expand_text(file, 1, span, &with_defined, &mut hide, 0, false, 0)?;
        let toks = tokenize_pp_expr(&expanded);
        let mut parser = PpExprParser {
            toks: &toks,
            pos: 0,
            file,
            span,
        };
        parser.parse_ternary()
    }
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

pub(crate) fn parse_macro_args(input: &str, mut i: usize) -> Option<(Vec<String>, usize)> {
    let bytes = input.as_bytes();
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut depth = 0_usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let q = b;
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

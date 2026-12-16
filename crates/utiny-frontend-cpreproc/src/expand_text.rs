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
        kept_open: &mut bool,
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
        self.charge_work(file, call_span, input.len())?;
        let mut out = String::with_capacity(input.len());
        // Kept "fallthrough" marker comments stay inert to macro expansion (C11 5.1.1.2p3): an unterminated opener spans depth-0 per-line calls.
        if depth == 0 && (*kept_open || opens_kept_comment(input)) {
            *kept_open = !input.contains("*/");
            return Ok(input.to_owned());
        }
        // Rescan worklist (ISO C 6.10.3.1): expansion results are spliced back
        // in front of the remaining input so a produced macro name (e.g.
        // `#define A B` + `A(x)` -> `B(x)`) is expanded in turn.
        let mut work = input.to_owned();
        let mut i = 0;
        while i < work.len() {
            let bytes = work.as_bytes();
            let b = bytes[i];
            if b == b'"' || b == b'\'' {
                let start = i;
                i = skip_quoted(bytes, i);
                out.push_str(&work[start..i]);
                continue;
            }
            // Comments never enter macro expansion (C11 5.1.1.2p3). pp_text_utils
            // keeps "fallthrough" marker comments verbatim, so a macro value that
            // ends in one must not leak its `*/` into an enclosing kept comment.
            if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
                let start = i;
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
                out.push_str(&work[start..i]);
                continue;
            }
            if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
                let start = i;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                out.push_str(&work[start..i]);
                continue;
            }
            if b.is_ascii_alphabetic() || b == b'_' {
                let start = i;
                i += 1;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let ident = &work[start..i];
                if ident == "__LINE__" {
                    out.push_str(&line_no.to_string());
                    continue;
                }
                // GNU builtin: sequential counter, expanded even next to `##`.
                if ident == "__COUNTER__" {
                    let value = self.counter;
                    self.counter += 1;
                    out.push_str(&value.to_string());
                    continue;
                }
                if ident == "__FILE__" {
                    out.push('"');
                    out.push_str(file);
                    out.push('"');
                    continue;
                }
                if ident == "_Pragma" {
                    if let Some(end) = skip_pragma_operator(&work, i) {
                        i = end;
                        continue;
                    }
                }
                if !hide.contains(ident) {
                    if let Some(mdef) = self.macros.get(ident).cloned() {
                        self.charge_work(file, call_span, mdef.body.len())?;
                        if let Some(ref params) = mdef.params {
                            // Function-like macro requires `(`
                            let mut j = i;
                            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                                j += 1;
                            }
                            if j < bytes.len() && bytes[j] == b'(' {
                                let (mut args, end_pos) = parse_macro_args(&work, j + 1)
                                    .ok_or_else(|| {
                                        pp_err(
                                            file,
                                            call_span.clone(),
                                            "E-PP-DIRECTIVE",
                                            format!("unterminated invocation of macro {ident}"),
                                        )
                                    })?;
                                i = end_pos;
                                // GCC evaluates `__COUNTER__` even in `##` operands,
                                // where C11 forbids expansion; pre-substitute raw spellings.
                                for arg in &mut args {
                                    if arg.contains("__COUNTER__") {
                                        *arg = replace_counter_words(arg, &mut self.counter);
                                    }
                                }
                                let site_start = base_out_offset + out.len();
                                // C11 6.10.3.1p1: each argument is fully macro-expanded
                                // before substitution; the invoking macro's own name is
                                // NOT hidden during the prescan (nested
                                // `__PASTE(_, __COUNTER__)` chains depend on this).
                                // #/## operands are exempt: substitute_macro_body keeps
                                // the raw spelling there.
                                let mut args_expanded = Vec::with_capacity(args.len());
                                for arg in &args {
                                    self.charge_work(file, call_span, arg.len())?;
                                    args_expanded.push(self.expand_text(
                                        file,
                                        line_no,
                                        call_span,
                                        arg,
                                        hide,
                                        kept_open,
                                        depth + 1,
                                        false,
                                        site_start,
                                    )?);
                                }
                                let substituted = substitute_macro_body(
                                    &mdef.body,
                                    params,
                                    mdef.variadic,
                                    &args,
                                    &args_expanded,
                                );
                                self.charge_work(file, call_span, substituted.len())?;
                                // Blue paint (C11 6.10.3.4): the macro's own name is
                                // hidden only for the rescan of its replacement list.
                                hide.insert(ident.to_owned());
                                let expanded = self.expand_text(
                                    file,
                                    line_no,
                                    call_span,
                                    &substituted,
                                    hide,
                                    kept_open,
                                    depth + 1,
                                    false,
                                    site_start,
                                )?;
                                hide.remove(ident);
                                // ISO C 6.10.3.1 rescan (scoped), paste form: an fn-like
                                // expansion collapsing to a single identifier naming
                                // another fn-like macro (`CONCATENATE(...)` dispatch)
                                // splices the name back so the following tokens form
                                // its invocation.
                                let trimmed = expanded.trim();
                                let is_single_ident = !trimmed.is_empty()
                                    && trimmed
                                        .bytes()
                                        .all(|b| b.is_ascii_alphanumeric() || b == b'_');
                                if is_single_ident && !hide.contains(trimmed) {
                                    let fn_params = self
                                        .macros
                                        .get(trimmed)
                                        .map(|m| m.params.is_some())
                                        .unwrap_or(false);
                                    let rest = work.as_bytes();
                                    let mut k = i;
                                    while k < rest.len() && rest[k].is_ascii_whitespace() {
                                        k += 1;
                                    }
                                    if fn_params && k < rest.len() && rest[k] == b'(' {
                                        let splice_bytes = expanded.len() + work.len() - i;
                                        self.charge_work(file, call_span, splice_bytes)?;
                                        work = format!("{}{}", expanded, &work[i..]);
                                        i = 0;
                                        continue;
                                    }
                                }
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
                                kept_open,
                                depth + 1,
                                false,
                                site_start,
                            )?;
                            hide.remove(ident);
                            let trimmed = expanded.trim();
                            let is_single_ident = !trimmed.is_empty()
                                && trimmed
                                    .bytes()
                                    .all(|b| b.is_ascii_alphanumeric() || b == b'_');
                            let redirects_to_fn_macro = is_single_ident
                                && !hide.contains(trimmed)
                                && self
                                    .macros
                                    .get(trimmed)
                                    .map(|m| m.params.is_some())
                                    .unwrap_or(false);
                            if redirects_to_fn_macro {
                                // ISO C 6.10.3.1 rescan (scoped): an object-like macro whose
                                // body is exactly a fn-like macro name splices the name back
                                // for the following tokens; scoped to this shape so the
                                // hide-set semantics stay intact.
                                let splice_bytes = expanded.len() + work.len() - i;
                                self.charge_work(file, call_span, splice_bytes)?;
                                work = format!("{}{}", expanded, &work[i..]);
                                i = 0;
                                continue;
                            }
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
        self.charge_work(file, call_span, out.len())?;
        Ok(out)
    }

    pub(crate) fn eval_if_expr(
        &mut self,
        file: &str,
        span: &Range<usize>,
        raw: &str,
    ) -> DiagnosticResult<u64> {
        // Resolve `defined(X)` / `defined X` before macro expansion.
        let with_defined = resolve_defined_ops(raw, &self.macros);
        let mut hide = BTreeSet::new();
        let mut fresh_open = false;
        let expanded = self.expand_text(
            file,
            1,
            span,
            &with_defined,
            &mut hide,
            &mut fresh_open,
            0,
            false,
            0,
        )?;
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

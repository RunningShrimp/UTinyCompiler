use super::*;

impl<'a> Preprocessor<'a> {
    pub(crate) fn process_file(
        &mut self,
        file: &str,
        raw_source: &str,
        depth: usize,
    ) -> DiagnosticResult<()> {
        if depth > MAX_INCLUDE_DEPTH {
            return Err(pp_err(
                file,
                0..0,
                "E-PP-DEPTH",
                format!("include nesting depth exceeded maximum ({MAX_INCLUDE_DEPTH})"),
            ));
        }
        let cleaned = strip_comments_and_splice(raw_source);
        let mut cond_stack: Vec<CondFrame> = Vec::new();
        let all_lines: Vec<&str> = cleaned.split('\n').collect();
        let mut line_starts: Vec<usize> = Vec::with_capacity(all_lines.len());
        {
            let mut off = 0usize;
            for l in &all_lines {
                line_starts.push(off);
                off += l.len() + 1;
            }
        }
        let mut line_idx = 0usize;
        // Cross-line kept-"fallthrough" state (see expand_text): true while a kept block comment is open.
        let mut kept_open = false;
        while line_idx < all_lines.len() {
            let raw_line = all_lines[line_idx];
            let line_no = line_idx + 1;
            let line_len = raw_line.len();
            let line_span = line_starts[line_idx]..line_starts[line_idx] + line_len;
            line_idx += 1;

            let active = cond_stack.last().is_none_or(|c| c.this_active);
            let trimmed = raw_line.trim_start();
            if let Some(after_hash) = trimmed.strip_prefix('#') {
                let directive_line = after_hash.trim();
                let (kw, rest) = split_first_word(directive_line);
                match kw {
                    "" => {}
                    "ifdef" => {
                        let name = rest.trim();
                        let cond = active && self.macros.contains_key(name);
                        cond_stack.push(CondFrame {
                            parent_active: active,
                            this_active: cond,
                            any_taken: cond,
                            saw_else: false,
                        });
                    }
                    "ifndef" => {
                        let name = rest.trim();
                        let cond = active && !self.macros.contains_key(name);
                        cond_stack.push(CondFrame {
                            parent_active: active,
                            this_active: cond,
                            any_taken: cond,
                            saw_else: false,
                        });
                    }
                    "if" => {
                        let cond = if active {
                            self.eval_if_expr(file, &line_span, rest)? != 0
                        } else {
                            false
                        };
                        cond_stack.push(CondFrame {
                            parent_active: active,
                            this_active: cond,
                            any_taken: cond,
                            saw_else: false,
                        });
                    }
                    "elif" => {
                        let Some(top) = cond_stack.last_mut() else {
                            return Err(pp_err(
                                file,
                                line_span,
                                "E-PP-DIRECTIVE",
                                "#elif without matching #if",
                            ));
                        };
                        if top.saw_else {
                            return Err(pp_err(
                                file,
                                line_span,
                                "E-PP-DIRECTIVE",
                                "#elif after #else",
                            ));
                        }
                        let cond = if top.parent_active && !top.any_taken {
                            self.eval_if_expr(file, &line_span, rest)? != 0
                        } else {
                            false
                        };
                        let top = cond_stack.last_mut().unwrap();
                        top.this_active = cond;
                        if cond {
                            top.any_taken = true;
                        }
                    }
                    "elifdef" | "elifndef" => {
                        let Some(top) = cond_stack.last_mut() else {
                            return Err(pp_err(
                                file,
                                line_span,
                                "E-PP-DIRECTIVE",
                                format!("#{kw} without matching #if"),
                            ));
                        };
                        if top.saw_else {
                            return Err(pp_err(
                                file,
                                line_span,
                                "E-PP-DIRECTIVE",
                                format!("#{kw} after #else"),
                            ));
                        }
                        let name = rest.split_whitespace().next().unwrap_or("");
                        let is_def = self.macros.contains_key(name);
                        let raw_cond = if kw == "elifdef" { is_def } else { !is_def };
                        let cond = top.parent_active && !top.any_taken && raw_cond;
                        top.this_active = cond;
                        if cond {
                            top.any_taken = true;
                        }
                    }
                    "else" => {
                        let Some(top) = cond_stack.last_mut() else {
                            return Err(pp_err(
                                file,
                                line_span,
                                "E-PP-DIRECTIVE",
                                "#else without matching #if",
                            ));
                        };
                        if top.saw_else {
                            return Err(pp_err(
                                file,
                                line_span,
                                "E-PP-DIRECTIVE",
                                "duplicate #else",
                            ));
                        }
                        top.saw_else = true;
                        top.this_active = top.parent_active && !top.any_taken;
                        if top.this_active {
                            top.any_taken = true;
                        }
                    }
                    "endif" => {
                        if cond_stack.pop().is_none() {
                            return Err(pp_err(
                                file,
                                line_span,
                                "E-PP-DIRECTIVE",
                                "#endif without matching #if",
                            ));
                        }
                    }
                    "define" if active => {
                        self.handle_define(file, &line_span, rest)?;
                    }
                    "undef" if active => {
                        let name = rest.trim();
                        if !name.is_empty() {
                            self.macros.remove(name);
                        }
                    }
                    "include" if active => {
                        self.handle_include(file, &line_span, rest, depth, line_no)?;
                    }
                    "pragma" if active => {
                        if rest.trim() == "once" {
                            self.pragma_once.insert(file.to_owned());
                        }
                    }
                    "error" if active => {
                        return Err(pp_err(
                            file,
                            line_span,
                            "E-PP-DIRECTIVE",
                            format!("#error {}", rest.trim()),
                        ));
                    }
                    // C23 §6.10.6: `#warning` is non-fatal and emits no output.
                    "warning" if active => {}
                    _ if !active => {}
                    _ => {
                        // asm-cpp passes unknown `#` lines to the assembler.
                        if kw != "line" && !self.emit_asm_hash_line(raw_line) {
                            return Err(pp_err(
                                file,
                                line_span,
                                "E-PP-DIRECTIVE",
                                format!("unsupported preprocessor directive #{kw}"),
                            ));
                        }
                    }
                }
                self.output.push('\n');
                continue;
            }

            if !active {
                self.output.push('\n');
                continue;
            }

            let out_start = self.output.len();
            let (mut combined_buf, mut cur_span, mut extra_newlines) = self.prejoin_split_fn_name(
                &all_lines,
                &line_starts,
                &mut line_idx,
                raw_line,
                &line_span,
            );
            let mut join_stack: Vec<CondFrame> = Vec::new();
            let expanded_line = loop {
                let mut hide = BTreeSet::new();
                let candidate = combined_buf.as_deref().unwrap_or(raw_line);
                // Each join pass re-scans the whole candidate: charge it so the budget bounds never-closing invocations.
                self.charge_work(file, &line_span, candidate.len())?;
                let expand_result = self.expand_text(
                    file,
                    line_no,
                    &cur_span,
                    candidate,
                    &mut hide,
                    &mut kept_open,
                    0,
                    true,
                    out_start,
                );
                match expand_result {
                    Ok(exp) => break exp,
                    Err(err)
                        if err.message.starts_with("unterminated invocation of macro ")
                            && line_idx < all_lines.len()
                            && extra_newlines < MAX_MULTI_LINE_INVOCATION_LINES =>
                    {
                        let buf = combined_buf.get_or_insert_with(|| raw_line.to_owned());
                        let mut join_ctx = JoinCtx {
                            buf,
                            cur_span: &mut cur_span,
                            join_stack,
                        };
                        let outcome = self.join_invocation_line(
                            file,
                            &all_lines,
                            &line_starts,
                            &mut line_idx,
                            &mut join_ctx,
                        )?;
                        join_stack = join_ctx.join_stack;
                        match outcome {
                            JoinLineOutcome::Appended => extra_newlines += 1,
                            JoinLineOutcome::Bail => return Err(err),
                        }
                    }
                    Err(err) => return Err(err),
                }
            };
            // Groups left open when the invocation closed continue in the main-loop condition stack (directives consumed).
            if !join_stack.is_empty() {
                cond_stack.append(&mut join_stack);
            }
            self.output.push_str(&expanded_line);
            let out_end = self.output.len();
            self.line_origins.push(LineOrigin {
                expanded_range: out_start..out_end,
                file: file.to_owned(),
                orig_range: cur_span,
            });
            self.output.push('\n');
            for _ in 0..extra_newlines {
                self.output.push('\n');
            }
            if self.output.len() > MAX_PREPROC_OUTPUT_BYTES {
                return Err(pp_err(
                    file,
                    line_span,
                    "E-PP-BUDGET",
                    "preprocessed output exceeds 16 MiB budget",
                ));
            }
        }

        if !cond_stack.is_empty() {
            return Err(pp_err(
                file,
                0..0,
                "E-PP-DIRECTIVE",
                "unterminated #if/#ifdef/#ifndef block",
            ));
        }
        Ok(())
    }
}

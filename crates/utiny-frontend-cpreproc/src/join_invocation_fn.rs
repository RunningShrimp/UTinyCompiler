//! ISO C 6.10: preprocessing directives are processed before macro
//! expansion, so a function-like invocation may span multiple source lines
//! *and* conditional groups (`struct_group(headers,` followed by `#ifdef` in
//! include/linux/skbuff.h). The join cursor walks the lines after the
//! unterminated invocation, resolves conditional directives with a
//! join-local condition stack (same semantics as the main loop in
//! `process_file`), and appends only effectively-active content lines to
//! the invocation buffer. Any non-conditional directive inside the
//! invocation is a diagnostic: directives cannot appear inside macro
//! arguments once their group is being collected.

use super::*;

/// Outcome of consuming one more source line for a multi-line invocation.
pub(crate) enum JoinLineOutcome {
    /// A content line was appended to the invocation buffer.
    Appended,
    /// The join cannot continue: the caller must surface the original
    /// unterminated-invocation diagnostic.
    Bail,
}

/// Mutable state the join cursor shares with the main preprocess loop.
pub(crate) struct JoinCtx<'a> {
    /// Invocation text collected so far.
    pub buf: &'a mut String,
    /// Byte span of the whole invocation in the spliced source.
    pub cur_span: &'a mut Range<usize>,
    /// Join-local condition stack (returned to the caller when the group
    /// closes).
    pub join_stack: Vec<CondFrame>,
}

impl<'a> Preprocessor<'a> {
    /// A function-like macro name at the end of a physical line may have its
    /// `(` on a later (possibly blank-separated) line; ISO C treats the
    /// newline as whitespace. Pre-join the following lines when the next
    /// non-blank line starts with `(`.
    pub(crate) fn prejoin_split_fn_name(
        &self,
        all_lines: &[&str],
        line_starts: &[usize],
        line_idx: &mut usize,
        raw_line: &str,
        line_span: &Range<usize>,
    ) -> (Option<String>, Range<usize>, usize) {
        let trimmed = raw_line.trim_end();
        let bytes = trimmed.as_bytes();
        let mut p = bytes.len();
        while p > 0 && (bytes[p - 1].is_ascii_alphanumeric() || bytes[p - 1] == b'_') {
            p -= 1;
        }
        if p == bytes.len()
            || !self
                .macros
                .get(&trimmed[p..])
                .is_some_and(|m| m.params.is_some())
        {
            return (None, line_span.clone(), 0);
        }
        let mut k = *line_idx;
        while k < all_lines.len() && all_lines[k].trim().is_empty() {
            k += 1;
        }
        if k >= all_lines.len() || !all_lines[k].trim_start().starts_with('(') {
            return (None, line_span.clone(), 0);
        }
        let mut buf = raw_line.to_owned();
        let mut end = line_span.end;
        for t in *line_idx..=k {
            buf.push(' ');
            buf.push_str(all_lines[t]);
            end = line_starts[t] + all_lines[t].len();
        }
        let extra = k - *line_idx + 1;
        *line_idx = k + 1;
        (Some(buf), line_span.start..end, extra)
    }

    /// Consume lines at `*line_idx` while collecting a multi-line macro
    /// invocation. Conditional directives update `*join_stack`; only active
    /// content lines are appended to `*buf`. Returns `Bail` when the next
    /// source cannot extend the invocation (source exhausted, or a
    /// non-conditional directive appeared inside an active group).
    pub(crate) fn join_invocation_line(
        &mut self,
        file: &str,
        all_lines: &[&str],
        line_starts: &[usize],
        line_idx: &mut usize,
        ctx: &mut JoinCtx<'_>,
    ) -> DiagnosticResult<JoinLineOutcome> {
        let JoinCtx {
            buf,
            cur_span,
            join_stack,
        } = ctx;
        while *line_idx < all_lines.len() {
            let next_l = all_lines[*line_idx];
            let line_span = line_starts[*line_idx]..line_starts[*line_idx] + next_l.len();
            let trimmed = next_l.trim_start();
            if let Some(after_hash) = trimmed.strip_prefix('#') {
                let directive_line = after_hash.trim();
                let (kw, rest) = split_first_word(directive_line);
                let active = join_stack.last().is_none_or(|c| c.this_active);
                *line_idx += 1;
                match kw {
                    "ifdef" => {
                        let name = rest.trim();
                        let cond = active && self.macros.contains_key(name);
                        join_stack.push(CondFrame {
                            parent_active: active,
                            this_active: cond,
                            any_taken: cond,
                            saw_else: false,
                        });
                    }
                    "ifndef" => {
                        let name = rest.trim();
                        let cond = active && !self.macros.contains_key(name);
                        join_stack.push(CondFrame {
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
                        join_stack.push(CondFrame {
                            parent_active: active,
                            this_active: cond,
                            any_taken: cond,
                            saw_else: false,
                        });
                    }
                    "elif" => {
                        join_check_elif(file, join_stack, &line_span)?;
                        let top = join_stack.last().expect("frame checked");
                        let cond = if top.parent_active && !top.any_taken {
                            self.eval_if_expr(file, &line_span, rest)? != 0
                        } else {
                            false
                        };
                        let top = join_stack.last_mut().expect("frame checked");
                        join_frame_apply_elif(top, cond);
                    }
                    "elifdef" | "elifndef" => {
                        let name = rest.split_whitespace().next().unwrap_or("");
                        let is_def = self.macros.contains_key(name);
                        let raw_cond = if kw == "elifdef" { is_def } else { !is_def };
                        join_check_elif(file, join_stack, &line_span)?;
                        let top = join_stack.last().expect("frame checked");
                        let cond = top.parent_active && !top.any_taken && raw_cond;
                        let top = join_stack.last_mut().expect("frame checked");
                        join_frame_apply_elif(top, cond);
                    }
                    "else" => {
                        let Some(top) = join_stack.last_mut() else {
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
                        if join_stack.pop().is_none() {
                            return Err(pp_err(
                                file,
                                line_span,
                                "E-PP-DIRECTIVE",
                                "#endif without matching #if",
                            ));
                        }
                    }
                    _ => {
                        let active = join_stack.last().is_none_or(|c| c.this_active);
                        if active {
                            return Err(pp_err(
                                file,
                                line_span,
                                "E-PP-DIRECTIVE",
                                format!("#{kw} directive inside macro invocation arguments"),
                            ));
                        }
                        // Directive in an inactive group: skipped like any
                        // inactive line.
                    }
                }
                continue;
            }
            let join_active = join_stack.last().is_none_or(|c| c.this_active);
            *line_idx += 1;
            if !join_active {
                continue;
            }
            buf.push(' ');
            buf.push_str(next_l);
            cur_span.end = line_span.end;
            return Ok(JoinLineOutcome::Appended);
        }
        Ok(JoinLineOutcome::Bail)
    }
}

/// Shared `#elif`/`#elifdef`/`#elifndef` guard: the top join frame must
/// exist and no `#else` may have been seen.
fn join_check_elif(
    file: &str,
    join_stack: &[CondFrame],
    line_span: &Range<usize>,
) -> DiagnosticResult<()> {
    let Some(top) = join_stack.last() else {
        return Err(pp_err(
            file,
            line_span.clone(),
            "E-PP-DIRECTIVE",
            "#elif without matching #if",
        ));
    };
    if top.saw_else {
        return Err(pp_err(
            file,
            line_span.clone(),
            "E-PP-DIRECTIVE",
            "#elif after #else",
        ));
    }
    Ok(())
}
/// Apply an `#elif` verdict to the top join frame (`any_taken` is updated
/// only when the branch becomes active).
fn join_frame_apply_elif(top: &mut CondFrame, cond: bool) {
    top.this_active = cond;
    if cond {
        top.any_taken = true;
    }
}

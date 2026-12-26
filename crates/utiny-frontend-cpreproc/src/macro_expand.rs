use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::Path;
use utiny_base::diagnostic::DiagnosticResult;

use crate::directives::{
    CondFrame, ExpansionSite, MAX_MACRO_DEPTH, MacroDef, Preprocessor, skip_pragma_operator,
};
use crate::expr::{PpExprParser, pp_err, tokenize_pp_expr};

// --- expand_text ---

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
        let mut out = String::with_capacity(input.len());
        // Kept "fallthrough" marker comments stay inert to macro expansion
        // (C11 5.1.1.2p3): interior lines of a kept block comment carry no
        // `/*`, so the open state spans the depth-0 per-line top-level calls.
        if depth == 0 && (*kept_open || opens_kept_comment(input)) {
            *kept_open = !input.contains("*/");
            return Ok(input.to_owned());
        }
        // Rescan worklist (ISO C 6.10.3.1): object-like expansion results are spliced
        // back in front of the remaining input so a produced function-like macro name
        // (e.g. `#define A B` + `A(x)` -> `B(x)`) is expanded in turn.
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
            // Comments never enter macro expansion (C11 5.1.1.2p3: comments are
            // replaced by whitespace before tokenization). pp_text_utils keeps
            // "fallthrough" marker comments verbatim, so a macro whose value
            // itself ends in such a comment (`do {} while (0) /* fallthrough */`)
            // must not leak its `*/` into an enclosing kept comment.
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
                // GNU builtin: sequential counter, expanded even next to `##`
                // (the argument pre-pass below handles the paste case).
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
                                // GCC evaluates `__COUNTER__` even in `##`
                                // operands, where C11 otherwise forbids macro
                                // expansion; pre-substitute the raw spellings.
                                for arg in &mut args {
                                    if arg.contains("__COUNTER__") {
                                        *arg = replace_counter_words(arg, &mut self.counter);
                                    }
                                }
                                let site_start = base_out_offset + out.len();
                                // C11 6.10.3.1p1: each argument is fully macro-expanded
                                // before substitution, as if it formed the rest of the
                                // preprocessing file — the invoking macro's own name is
                                // NOT hidden during the argument prescan (nested
                                // `__PASTE(_, __COUNTER__)` chains depend on this);
                                // #/## operands are exempt and substitute_macro_body
                                // keeps the raw spelling there.
                                let mut args_expanded = Vec::with_capacity(args.len());
                                for arg in &args {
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
                                // ISO C 6.10.3.1 rescan (scoped), paste form: a
                                // function-like expansion that collapses to a single
                                // identifier naming another function-like macro (e.g.
                                // `CONCATENATE(DEFINE_, COUNT_ARGS(X))(X)` dispatch)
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
                                // body is exactly a function-like macro name splices the name
                                // back so the following tokens form its invocation. Scoped to
                                // this exact shape to keep hide-set semantics intact.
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

// --- join_invocation_fn ---
// ISO C 6.10: preprocessing directives are processed before macro
// expansion, so a function-like invocation may span multiple source lines
// *and* conditional groups (`struct_group(headers,` followed by `#ifdef` in
// include/linux/skbuff.h). The join cursor walks the lines after the
// unterminated invocation, resolves conditional directives with a
// join-local condition stack (same semantics as the main loop in
// `process_file`), and appends only effectively-active content lines to
// the invocation buffer. Any non-conditional directive inside the
// invocation is a diagnostic: directives cannot appear inside macro
// arguments once their group is being collected.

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

// --- substitute_macro_body_fn ---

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
/// 6.10.3.1p1.
pub(crate) fn substitute_macro_body(
    body: &str,
    params: &[String],
    variadic: bool,
    args: &[String],
    args_expanded: &[String],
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
                let escaped = val.0.replace('\\', "\\\\").replace('"', "\\\"");
                pieces.push(format!("\"{escaped}\""));
                i = j;
                continue;
            }
            if pname == "__VA_ARGS__" && variadic {
                // GNU named-variadic bodies are renamed `#x` -> `#__VA_ARGS__`,
                // so stringize must accept the variadic operand too; the raw
                // joined spelling keeps C11 6.10.3.2p2 semantics.
                let escaped = va_args.replace('\\', "\\\\").replace('"', "\\\"");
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

// --- pp_text_utils ---
// Shared text-level helpers for the C preprocessor: string/char literal
// skipping, macro argument parsing, `defined()` resolution and comment
// stripping/splicing.

/// Replaces every standalone `__COUNTER__` word in `text` with successive
/// counter values (GNU builtin: evaluated even inside `##` paste operands).
pub(crate) fn replace_counter_words(text: &str, counter: &mut u32) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let s = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let w = &text[s..i];
            if w == "__COUNTER__" {
                out.push_str(&counter.to_string());
                *counter += 1;
            } else {
                out.push_str(w);
            }
            continue;
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

/// Skip one string/char literal whose opening quote is at `bytes[i]`,
/// returning the index just past the closing quote.
pub(crate) fn skip_quoted(bytes: &[u8], mut i: usize) -> usize {
    let quote = bytes[i];
    i += 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        let closed = bytes[i] == quote;
        i += 1;
        if closed {
            break;
        }
    }
    i
}

pub(crate) fn parse_macro_args(input: &str, mut i: usize) -> Option<(Vec<String>, usize)> {
    let bytes = input.as_bytes();
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut depth = 0_usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let s = i;
            i = skip_quoted(bytes, i);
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

/// True when `line` opens a block comment outside string/char literals with
/// no closing `*/` on the same line. Normal comments are blanked by
/// [`strip_comments_and_splice`], so a surviving opener belongs to a kept
/// "fallthrough" marker comment.
pub(crate) fn opens_kept_comment(line: &str) -> bool {
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'"' || b[i] == b'\'' {
            let quote = b[i];
            i += 1;
            while i < b.len() && b[i] != quote {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            i += 1;
            continue;
        }
        if b[i] == b'/' && b.get(i + 1) == Some(&b'/') {
            return false;
        }
        if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
            let rest = &b[i + 2..];
            let mut k = 0;
            while k + 1 < rest.len() {
                if rest[k] == b'*' && rest[k + 1] == b'/' {
                    return false;
                }
                k += 1;
            }
            return true;
        }
        i += 1;
    }
    false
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

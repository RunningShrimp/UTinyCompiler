use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::Path;
use utiny_base::diagnostic::{
    Diagnostic, DiagnosticLimits, DiagnosticResult, RelatedSpan, SourceSpan,
};
use utiny_base::diagnostic_bag::DiagnosticBag;

use crate::expr::pp_err;
use crate::macro_expand::{
    JoinCtx, JoinLineOutcome, normalize_rel_path, parse_macro_args, skip_quoted, split_first_word,
    strip_comments_and_splice,
};

// --- limits ---

pub const MAX_INCLUDE_DEPTH: usize = 64;

pub const MAX_MACRO_DEPTH: usize = 64;

/// Max source lines one function-like invocation may span (skbuff.h ~118).
pub const MAX_MULTI_LINE_INVOCATION_LINES: usize = 256;

pub const MAX_PREPROC_OUTPUT_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct MacroOrigin {
    pub name: String,
    pub file: String,
    pub span: Range<usize>,
}

#[derive(Debug, Clone)]
pub struct ExpansionSite {
    pub expanded_range: Range<usize>,
    pub call_file: String,
    pub call_span: Range<usize>,
    pub macro_origin: MacroOrigin,
}

#[derive(Debug, Clone)]
pub struct LineOrigin {
    pub expanded_range: Range<usize>,
    pub file: String,
    pub orig_range: Range<usize>,
}

#[derive(Debug, Clone)]
pub struct DirectUserInclude {
    pub include_name: String,
    pub resolved_path: String,
    pub directive_span: Range<usize>,
    pub expanded_range: Range<usize>,
}

#[derive(Debug, Clone)]
pub struct PreprocessedUnit {
    pub expanded: String,
    pub included_headers: Vec<String>,
    pub include_edges: Vec<(String, String)>,
    pub macro_defs: BTreeMap<String, MacroOrigin>,
    pub expansion_sites: Vec<ExpansionSite>,
    pub line_origins: Vec<LineOrigin>,
    pub direct_user_includes: Vec<DirectUserInclude>,
}

#[derive(Debug, Clone)]
pub(crate) struct MacroDef {
    pub(crate) origin: MacroOrigin,
    pub(crate) params: Option<Vec<String>>,
    pub(crate) variadic: bool,
    pub(crate) body: String,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct CondFrame {
    pub(crate) parent_active: bool,
    pub(crate) this_active: bool,
    pub(crate) any_taken: bool,
    pub(crate) saw_else: bool,
}

pub(crate) struct Preprocessor<'a> {
    pub(crate) headers: &'a BTreeMap<String, String>,
    pub(crate) include_dirs: &'a [String],
    pub(crate) macros: BTreeMap<String, MacroDef>,
    pub(crate) pragma_once: BTreeSet<String>,
    pub(crate) included_headers: BTreeSet<String>,
    pub(crate) include_edges: BTreeSet<(String, String)>,
    pub(crate) expansion_sites: Vec<ExpansionSite>,
    pub(crate) line_origins: Vec<LineOrigin>,
    pub(crate) direct_user_includes: Vec<DirectUserInclude>,
    /// GNU `__COUNTER__` builtin: monotonically increasing per unit.
    pub(crate) counter: u32,
    pub(crate) output: String,
}

/// C language standard edition mode (`SPEC-STD-001`, `ADR-016`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CStandardMode {
    #[default]
    C11,
    C23,
    /// GNU C11 dialect with inline assembly (`c11-native/0.5`).
    C11Native,
}

impl CStandardMode {
    pub fn is_c23(self) -> bool {
        matches!(self, Self::C23)
    }
}

/// A command-line/derived macro definition anchored to `file` with an empty span.
fn macro_def(file: &str, name: &str, val: &str) -> MacroDef {
    MacroDef {
        origin: MacroOrigin {
            name: name.to_owned(),
            file: file.to_owned(),
            span: 0..0,
        },
        params: None,
        variadic: false,
        body: val.to_owned(),
    }
}

pub fn preprocess_unit(
    file_path: &str,
    source: &str,
    headers: &BTreeMap<String, String>,
    include_dirs: &[String],
    defines: &BTreeMap<String, String>,
) -> DiagnosticResult<PreprocessedUnit> {
    preprocess_unit_with_mode(
        file_path,
        source,
        headers,
        include_dirs,
        defines,
        CStandardMode::C11,
    )
}

pub fn preprocess_unit_with_mode(
    file_path: &str,
    source: &str,
    headers: &BTreeMap<String, String>,
    include_dirs: &[String],
    defines: &BTreeMap<String, String>,
    mode: CStandardMode,
) -> DiagnosticResult<PreprocessedUnit> {
    preprocess_unit_with_mode_and_forced(
        file_path,
        source,
        headers,
        include_dirs,
        defines,
        mode,
        &[],
    )
}

/// Variant of [`preprocess_unit_with_mode`] that force-includes the named
/// headers before the unit's own first line (clang/gcc `-include` semantics).
pub fn preprocess_unit_with_mode_and_forced(
    file_path: &str,
    source: &str,
    headers: &BTreeMap<String, String>,
    include_dirs: &[String],
    defines: &BTreeMap<String, String>,
    mode: CStandardMode,
    forced_includes: &[String],
) -> DiagnosticResult<PreprocessedUnit> {
    let int128_size = if mode == CStandardMode::C11Native {
        "16"
    } else {
        "0"
    };
    let stdc_ver = match mode {
        CStandardMode::C11 | CStandardMode::C11Native => "201112L",
        CStandardMode::C23 => "202311L",
    };
    let mut macros = BTreeMap::new();
    for (name, val) in [
        ("__STDC__", "1"),
        ("__STDC_VERSION__", stdc_ver),
        ("__UTINY_VM64__", "1"),
        // GCC builtin: kernel `#ifdef __SIZEOF_INT128__` blocks enter here.
        ("__SIZEOF_INT128__", int128_size),
    ] {
        macros.insert(name.to_owned(), macro_def(file_path, name, val));
    }
    for (name, val) in defines {
        macros.insert(name.clone(), macro_def(file_path, name, val));
    }

    let mut pp = Preprocessor {
        headers,
        include_dirs,
        macros,
        pragma_once: BTreeSet::new(),
        included_headers: BTreeSet::new(),
        include_edges: BTreeSet::new(),
        expansion_sites: Vec::new(),
        line_origins: Vec::new(),
        direct_user_includes: Vec::new(),
        counter: 0,
        output: String::new(),
    };
    // Forced includes (`-include` semantics): processed as real files pushed
    // before the unit's first line; origins/spans point at the forced file.
    for fi in forced_includes {
        let resolved = pp.resolve_header("", fi, true);
        let text = resolved.as_ref().and_then(|r| pp.headers.get(r)).cloned();
        let Some((resolved, text)) = resolved.zip(text) else {
            return Err(pp_err(
                file_path,
                0..0,
                "E-PP-INCLUDE-NOT-FOUND",
                format!("forced include not found: {fi}"),
            ));
        };
        pp.process_file(&resolved, &text, 0)?;
    }
    pp.process_file(file_path, source, 0)?;

    let macro_defs = pp.macros.into_iter().map(|(k, v)| (k, v.origin)).collect();
    Ok(PreprocessedUnit {
        expanded: pp.output,
        included_headers: pp.included_headers.into_iter().collect(),
        include_edges: pp.include_edges.into_iter().collect(),
        macro_defs,
        expansion_sites: pp.expansion_sites,
        line_origins: pp.line_origins,
        direct_user_includes: pp.direct_user_includes,
    })
}

/// Multi-error variant of `preprocess_unit` that returns a `DiagnosticBag` for SPI callers.
pub fn preprocess_unit_bag(
    file_path: &str,
    source: &str,
    headers: &BTreeMap<String, String>,
    include_dirs: &[String],
    defines: &BTreeMap<String, String>,
    limits: DiagnosticLimits,
) -> (Option<PreprocessedUnit>, DiagnosticBag) {
    preprocess_unit_bag_with_mode(
        file_path,
        source,
        headers,
        include_dirs,
        defines,
        CStandardMode::C11,
        limits,
    )
}

pub fn preprocess_unit_bag_with_mode(
    file_path: &str,
    source: &str,
    headers: &BTreeMap<String, String>,
    include_dirs: &[String],
    defines: &BTreeMap<String, String>,
    mode: CStandardMode,
    limits: DiagnosticLimits,
) -> (Option<PreprocessedUnit>, DiagnosticBag) {
    preprocess_unit_bag_with_mode_and_forced(
        file_path,
        source,
        headers,
        include_dirs,
        defines,
        mode,
        &[],
        limits,
    )
}

/// Variant of [`preprocess_unit_bag_with_mode`] with forced includes
/// (clang/gcc `-include` semantics).
#[allow(clippy::too_many_arguments)]
pub fn preprocess_unit_bag_with_mode_and_forced(
    file_path: &str,
    source: &str,
    headers: &BTreeMap<String, String>,
    include_dirs: &[String],
    defines: &BTreeMap<String, String>,
    mode: CStandardMode,
    forced_includes: &[String],
    limits: DiagnosticLimits,
) -> (Option<PreprocessedUnit>, DiagnosticBag) {
    let mut bag = DiagnosticBag::new(limits);
    match preprocess_unit_with_mode_and_forced(
        file_path,
        source,
        headers,
        include_dirs,
        defines,
        mode,
        forced_includes,
    ) {
        Ok(unit) => {
            emit_unused_include_warnings(file_path, &unit, &mut bag);
            (Some(unit), bag)
        }
        Err(err) => {
            bag.push_boxed(err);
            (None, bag)
        }
    }
}

// --- process_file ---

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
        // Cross-line state for kept "fallthrough" marker comments (see
        // expand_text): true while a kept block comment is still open.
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
                        self.handle_include(file, &line_span, rest, depth)?;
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
                    "warning" if active => {
                        // C23 §6.10.6: #warning emits a non-fatal diagnostic message and continues preprocessing.
                    }
                    _ if !active => {}
                    _ => {
                        // Ignore unknown non-fatal pragmas/line directives cleanly
                        if kw != "line" {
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
            let mut combined_buf: Option<String> = None;
            let mut cur_span = line_span.clone();
            let mut extra_newlines = 0usize;
            let mut join_stack: Vec<CondFrame> = Vec::new();
            let expanded_line = loop {
                let mut hide = BTreeSet::new();
                let candidate = combined_buf.as_deref().unwrap_or(raw_line);
                match self.expand_text(
                    file,
                    line_no,
                    &cur_span,
                    candidate,
                    &mut hide,
                    &mut kept_open,
                    0,
                    true,
                    out_start,
                ) {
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
            // Groups left open when the invocation closed continue in the
            // main-loop condition stack (their directives are consumed).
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

// --- handle_define ---

impl<'a> Preprocessor<'a> {
    pub(crate) fn handle_define(
        &mut self,
        file: &str,
        span: &Range<usize>,
        rest: &str,
    ) -> DiagnosticResult<()> {
        let rest = rest.trim_start();
        let name_end = rest
            .bytes()
            .position(|b| !(b.is_ascii_alphanumeric() || b == b'_'))
            .unwrap_or(rest.len());
        if name_end == 0 {
            return Err(pp_err(
                file,
                span.clone(),
                "E-PP-DIRECTIVE",
                "expected macro name after #define",
            ));
        }
        let name = rest[..name_end].to_owned();
        let after_name = &rest[name_end..];
        let (params, variadic, body) = if let Some(after_lp) = after_name.strip_prefix('(') {
            let Some(rp) = after_lp.find(')') else {
                return Err(pp_err(
                    file,
                    span.clone(),
                    "E-PP-DIRECTIVE",
                    "unterminated macro parameter list",
                ));
            };
            let param_str = &after_lp[..rp];
            let mut params = Vec::new();
            let mut variadic = false;
            let mut body_owned: Option<String> = None;
            for part in param_str.split(',') {
                let p = part.trim();
                if p.is_empty() {
                    continue;
                }
                if p == "..." {
                    variadic = true;
                } else if let Some(va_name) = p.strip_suffix("...") {
                    // GNU named variadic parameter (`MEMBERS...`): the body
                    // occurrences of the name are rewritten to the standard
                    // `__VA_ARGS__` placeholder before storage.
                    variadic = true;
                    let va_name = va_name.trim();
                    if !va_name.is_empty() {
                        let owned = body_owned.get_or_insert_with(|| after_lp[rp + 1..].to_owned());
                        *owned = rename_word(owned, va_name, "__VA_ARGS__");
                    }
                } else {
                    params.push(p.to_owned());
                }
            }
            let body = body_owned.unwrap_or_else(|| after_lp[rp + 1..].to_owned());
            (Some(params), variadic, body)
        } else {
            (None, false, after_name.trim().to_owned())
        };
        self.macros.insert(
            name.clone(),
            MacroDef {
                origin: MacroOrigin {
                    name,
                    file: file.to_owned(),
                    span: span.clone(),
                },
                params,
                variadic,
                body,
            },
        );
        Ok(())
    }

    pub(crate) fn handle_include(
        &mut self,
        current_file: &str,
        span: &Range<usize>,
        rest: &str,
        depth: usize,
    ) -> DiagnosticResult<()> {
        let trimmed = rest.trim();
        let (is_angle, target) = if let Some(inner) =
            trimmed.strip_prefix('"').and_then(|s| s.split('"').next())
        {
            (false, inner)
        } else if let Some(inner) = trimmed.strip_prefix('<').and_then(|s| s.split('>').next()) {
            (true, inner)
        } else {
            return Err(pp_err(
                current_file,
                span.clone(),
                "E-PP-DIRECTIVE",
                format!("invalid #include syntax: {trimmed}"),
            ));
        };

        if is_angle && is_unsupported_host_c_header(target) {
            return Err(utiny_frontend_spi::unsupported_feature(
                current_file,
                span.clone(),
                "stdlib.host_excluded",
                &format!("host-dependent C header <{target}> is outside deterministic VM scope"),
                "use deterministic virtual C11 headers (<stddef.h>, <stdint.h>, <string.h>, <stdlib.h>, <math.h>, <stdio.h>)",
            ));
        }
        let resolved = self
            .resolve_header(current_file, target, is_angle)
            .ok_or_else(|| {
                pp_err(
                    current_file,
                    span.clone(),
                    "E-PP-INCLUDE-NOT-FOUND",
                    format!("header not found: {target}"),
                )
            })?;
        self.include_edges
            .insert((current_file.to_owned(), resolved.clone()));
        self.included_headers.insert(resolved.clone());
        if self.pragma_once.contains(&resolved) {
            return Ok(());
        }
        let content = self.headers[&resolved].clone();
        let start_out = self.output.len();
        self.process_file(&resolved, &content, depth + 1)?;
        let end_out = self.output.len();
        if depth == 0 && !is_angle && !resolved.starts_with('<') {
            self.direct_user_includes.push(DirectUserInclude {
                include_name: target.to_owned(),
                resolved_path: resolved,
                directive_span: span.clone(),
                expanded_range: start_out..end_out,
            });
        }
        Ok(())
    }

    pub(crate) fn resolve_header(
        &self,
        current_file: &str,
        target: &str,
        is_angle: bool,
    ) -> Option<String> {
        // 1. Relative to current file directory (for quoted includes)
        if !is_angle {
            if let Some(parent) = Path::new(current_file).parent() {
                let p = normalize_rel_path(&parent.join(target));
                if self.headers.contains_key(&p) {
                    return Some(p);
                }
            }
        }
        // 2. Configured -I include dirs
        for dir in self.include_dirs {
            let joined = if dir == "." || dir.is_empty() {
                Path::new(target).to_path_buf()
            } else {
                Path::new(dir).join(target)
            };
            let norm = normalize_rel_path(&joined);
            if self.headers.contains_key(&norm) {
                return Some(norm);
            }
        }
        // 3. Direct match (including virtual stdlib keys like `<stdint.h>` or `stdint.h`)
        let angle_key = format!("<{target}>");
        if self.headers.contains_key(&angle_key) {
            return Some(angle_key);
        }
        if self.headers.contains_key(target) {
            return Some(target.to_owned());
        }
        None
    }
}

// --- handle_define_va_rename ---
// GNU named variadic macro parameters (`#define F(TAG, MEMBERS...) ...`):
// the definition stores a standard variadic macro and every occurrence of
// the named parameter in the body is rewritten to `__VA_ARGS__` so
// substitution keeps using the C11 path.

/// Rewrite every whole-word occurrence of `from` in `body` to `to`, leaving
/// string/char literals untouched (identifier-safe word scan).
pub(crate) fn rename_word(body: &str, from: &str, to: &str) -> String {
    let b = body.as_bytes();
    let mut out = String::with_capacity(body.len());
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_alphabetic() || b[i] == b'_' {
            let s = i;
            i += 1;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            let w = &body[s..i];
            if w == from {
                out.push_str(to);
            } else {
                out.push_str(w);
            }
            continue;
        }
        if b[i] == b'"' || b[i] == b'\'' {
            let s = i;
            i = skip_quoted(b, i);
            out.push_str(&body[s..i]);
            continue;
        }
        out.push(b[i] as char);
        i += 1;
    }
    out
}

// --- collect_ident_words_fn ---

pub(crate) fn collect_ident_words(src: &str, out: &mut BTreeSet<String>) {
    let bytes = src.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let q = b;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                let c = bytes[i];
                i += 1;
                if c == q {
                    break;
                }
            }
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &src[start..i];
            if !matches!(
                word,
                "int"
                    | "void"
                    | "char"
                    | "short"
                    | "long"
                    | "float"
                    | "double"
                    | "signed"
                    | "unsigned"
                    | "const"
                    | "volatile"
                    | "static"
                    | "extern"
                    | "inline"
                    | "struct"
                    | "union"
                    | "enum"
                    | "typedef"
                    | "return"
                    | "if"
                    | "else"
                    | "for"
                    | "while"
                    | "do"
                    | "switch"
                    | "case"
                    | "default"
                    | "break"
                    | "continue"
                    | "goto"
                    | "sizeof"
                    | "_Bool"
                    | "bool"
                    | "restrict"
                    | "_Atomic"
            ) {
                out.insert(word.to_owned());
            }
            continue;
        }
        i += 1;
    }
}

pub(crate) fn emit_unused_include_warnings(
    file_path: &str,
    unit: &PreprocessedUnit,
    bag: &mut DiagnosticBag,
) {
    if unit.direct_user_includes.is_empty() {
        return;
    }
    let mut root_idents = BTreeSet::new();
    for lo in &unit.line_origins {
        if lo.file == file_path {
            if let Some(seg) = unit.expanded.get(lo.expanded_range.clone()) {
                collect_ident_words(seg, &mut root_idents);
            }
        }
    }
    let mut used_macro_files = BTreeSet::new();
    for site in &unit.expansion_sites {
        if site.call_file == file_path {
            used_macro_files.insert(site.macro_origin.file.as_str());
        }
    }
    for inc in &unit.direct_user_includes {
        // Compute transitive headers reachable from inc.resolved_path
        let mut reachable = BTreeSet::new();
        let mut stack = vec![inc.resolved_path.as_str()];
        while let Some(cur) = stack.pop() {
            if reachable.insert(cur) {
                for (from, to) in &unit.include_edges {
                    if from == cur {
                        stack.push(to.as_str());
                    }
                }
            }
        }
        if reachable.iter().any(|h| used_macro_files.contains(h)) {
            continue;
        }
        let mut hdr_idents = BTreeSet::new();
        if let Some(seg) = unit.expanded.get(inc.expanded_range.clone()) {
            collect_ident_words(seg, &mut hdr_idents);
        }
        let any_used = hdr_idents.iter().any(|id| root_idents.contains(id));
        if !any_used {
            let mut diag = *Diagnostic::warning_with_span(
                "W-UNUSED-INCLUDE",
                "preprocess",
                format!("included header \"{}\" is not used", inc.include_name),
                SourceSpan {
                    file: file_path.to_owned(),
                    start: inc.directive_span.start,
                    end: inc.directive_span.end,
                },
                format!("remove unused `#include \"{}\"`", inc.include_name),
            );
            diag.anchor = Some(format!("include:{}", inc.include_name));
            bag.push(diag);
        }
    }
}

/// Remaps C11 diagnostic spans from preprocessed `unit.expanded` offsets back to original source
/// file offsets and attaches macro definition provenance when a span overlaps a macro expansion.
pub fn attach_preproc_provenance(diag: &mut Diagnostic, unit: &PreprocessedUnit) {
    if let Some(primary) = diag.primary.clone() {
        let mut remapped_macro = false;
        for site in &unit.expansion_sites {
            if primary.start < site.expanded_range.end && primary.end > site.expanded_range.start {
                diag.primary = Some(Box::new(SourceSpan {
                    file: site.call_file.clone(),
                    start: site.call_span.start,
                    end: site.call_span.end,
                }));
                diag.related.push(
                    RelatedSpan::new(
                        site.macro_origin.file.clone(),
                        site.macro_origin.span.start,
                        site.macro_origin.span.end,
                        format!("expanded from macro {}", site.macro_origin.name),
                    )
                    .with_kind("macro_definition"),
                );
                remapped_macro = true;
                break;
            }
        }
        if !remapped_macro {
            if let Some(mapped) = remap_span_via_line_origins(primary.start, primary.end, unit) {
                diag.primary = Some(Box::new(mapped));
            }
        }
    }

    for rel in diag.related.iter_mut() {
        if rel.kind.as_deref() == Some("macro_definition") {
            continue;
        }
        if let Some(mapped) = remap_span_via_line_origins(rel.start, rel.end, unit) {
            rel.file = mapped.file;
            rel.start = mapped.start;
            rel.end = mapped.end;
        }
    }
}

pub(crate) fn remap_span_via_line_origins(
    start: usize,
    end: usize,
    unit: &PreprocessedUnit,
) -> Option<SourceSpan> {
    let origin = unit
        .line_origins
        .iter()
        .find(|o| start >= o.expanded_range.start && start <= o.expanded_range.end)?;
    let rel_start = start.saturating_sub(origin.expanded_range.start);
    let clamped_end = end.max(start).min(origin.expanded_range.end);
    let rel_end = clamped_end.saturating_sub(origin.expanded_range.start);
    let orig_start = (origin.orig_range.start + rel_start).min(origin.orig_range.end);
    let orig_end = (origin.orig_range.start + rel_end)
        .min(origin.orig_range.end)
        .max(orig_start);
    Some(SourceSpan {
        file: origin.file.clone(),
        start: orig_start,
        end: orig_end,
    })
}

// --- skip_pragma_operator_fn ---
// `_Pragma("...")` operator skipping for the C-family preprocessor.
//
// ISO C99 6.10.9: `_Pragma` is a preprocessing operator, not ordinary source
// text. The `#pragma` directive path already ignores unknown pragmas cleanly
// (see `process_file`), so the operator form must be consumed and discarded
// the same way; otherwise stringizing macros like `#define P(x) _Pragma(#x)`
// leak raw operator tokens into the parser (fmt/base.h routes all pragmas
// through such macros).

/// If a `_Pragma` invocation starts at `cursor` (the offset just past the
/// `_Pragma` identifier), return the offset just past its closing `)`;
/// otherwise `None` so the caller keeps the identifier as ordinary text.
pub(crate) fn skip_pragma_operator(work: &str, cursor: usize) -> Option<usize> {
    let bytes = work.as_bytes();
    let mut j = cursor;
    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
        j += 1;
    }
    if j >= bytes.len() || bytes[j] != b'(' {
        return None;
    }
    parse_macro_args(work, j + 1).map(|(_, end)| end)
}

fn is_unsupported_host_c_header(name: &str) -> bool {
    matches!(
        name,
        "time.h"
            | "pthread.h"
            | "signal.h"
            | "sys/stat.h"
            | "sys/socket.h"
            | "netinet/in.h"
            | "arpa/inet.h"
    )
}

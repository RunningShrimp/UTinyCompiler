//! The C preprocessor of the C-family frontends: includes, macros,
//! conditional compilation and `CStandardMode` (`ADR-019`).

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::Path;

use utiny_core::diagnostic::{
    Diagnostic, DiagnosticLimits, DiagnosticResult, RelatedSpan, SourceSpan,
};
use utiny_core::diagnostic_bag::DiagnosticBag;

pub const MAX_INCLUDE_DEPTH: usize = 64;
pub const MAX_MACRO_DEPTH: usize = 64;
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
struct MacroDef {
    origin: MacroOrigin,
    params: Option<Vec<String>>,
    variadic: bool,
    body: String,
}

#[derive(Debug, Clone, Copy)]
struct CondFrame {
    parent_active: bool,
    this_active: bool,
    any_taken: bool,
    saw_else: bool,
}

struct Preprocessor<'a> {
    headers: &'a BTreeMap<String, String>,
    include_dirs: &'a [String],
    macros: BTreeMap<String, MacroDef>,
    pragma_once: BTreeSet<String>,
    included_headers: BTreeSet<String>,
    include_edges: BTreeSet<(String, String)>,
    expansion_sites: Vec<ExpansionSite>,
    line_origins: Vec<LineOrigin>,
    direct_user_includes: Vec<DirectUserInclude>,
    output: String,
}

/// C language standard edition mode (`SPEC-STD-001`, `ADR-016`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CStandardMode {
    #[default]
    C11,
    C23,
}

impl CStandardMode {
    pub fn is_c23(self) -> bool {
        matches!(self, Self::C23)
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
    let stdc_ver = match mode {
        CStandardMode::C11 => "201112L",
        CStandardMode::C23 => "202311L",
    };
    let mut macros = BTreeMap::new();
    for (name, val) in [
        ("__STDC__", "1"),
        ("__STDC_VERSION__", stdc_ver),
        ("__UTINY_VM64__", "1"),
    ] {
        macros.insert(
            name.to_owned(),
            MacroDef {
                origin: MacroOrigin {
                    name: name.to_owned(),
                    file: file_path.to_owned(),
                    span: 0..0,
                },
                params: None,
                variadic: false,
                body: val.to_owned(),
            },
        );
    }
    for (name, val) in defines {
        macros.insert(
            name.clone(),
            MacroDef {
                origin: MacroOrigin {
                    name: name.clone(),
                    file: file_path.to_owned(),
                    span: 0..0,
                },
                params: None,
                variadic: false,
                body: val.clone(),
            },
        );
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
        output: String::new(),
    };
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
    let mut bag = DiagnosticBag::new(limits);
    match preprocess_unit_with_mode(file_path, source, headers, include_dirs, defines, mode) {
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

fn collect_ident_words(src: &str, out: &mut BTreeSet<String>) {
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

fn emit_unused_include_warnings(file_path: &str, unit: &PreprocessedUnit, bag: &mut DiagnosticBag) {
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

fn remap_span_via_line_origins(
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

impl<'a> Preprocessor<'a> {
    fn process_file(&mut self, file: &str, raw_source: &str, depth: usize) -> DiagnosticResult<()> {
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
            let expanded_line = loop {
                let mut hide = BTreeSet::new();
                let candidate = combined_buf.as_deref().unwrap_or(raw_line);
                match self.expand_text(
                    file, line_no, &cur_span, candidate, &mut hide, 0, true, out_start,
                ) {
                    Ok(exp) => break exp,
                    Err(err)
                        if err.message.starts_with("unterminated invocation of macro ")
                            && line_idx < all_lines.len()
                            && extra_newlines < 64 =>
                    {
                        let next_l = all_lines[line_idx];
                        if next_l.trim_start().starts_with('#') {
                            return Err(err);
                        }
                        let buf = combined_buf.get_or_insert_with(|| raw_line.to_owned());
                        buf.push(' ');
                        buf.push_str(next_l);
                        cur_span.end = line_starts[line_idx] + next_l.len();
                        line_idx += 1;
                        extra_newlines += 1;
                    }
                    Err(err) => return Err(err),
                }
            };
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

    fn handle_define(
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
            for part in param_str.split(',') {
                let p = part.trim();
                if p.is_empty() {
                    continue;
                }
                if p == "..." {
                    variadic = true;
                } else {
                    params.push(p.to_owned());
                }
            }
            (Some(params), variadic, after_lp[rp + 1..].trim().to_owned())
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

    fn handle_include(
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

        if is_angle && utiny_stdlib::is_unsupported_host_c_header(target) {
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

    fn resolve_header(&self, current_file: &str, target: &str, is_angle: bool) -> Option<String> {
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

    #[allow(clippy::too_many_arguments)]
    fn expand_text(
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

    fn eval_if_expr(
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

fn resolve_defined_ops(raw: &str, macros: &BTreeMap<String, MacroDef>) -> String {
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

fn parse_macro_args(input: &str, mut i: usize) -> Option<(Vec<String>, usize)> {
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

fn substitute_macro_body(body: &str, params: &[String], variadic: bool, args: &[String]) -> String {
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

fn strip_comments_and_splice(src: &str) -> String {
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

fn split_first_word(s: &str) -> (&str, &str) {
    let end = s
        .bytes()
        .position(|b| !(b.is_ascii_alphanumeric() || b == b'_'))
        .unwrap_or(s.len());
    (&s[..end], &s[end..])
}

fn normalize_rel_path(path: &Path) -> String {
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

fn tokenize_pp_expr(s: &str) -> Vec<String> {
    let mut toks = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let rest = &s[i..];
        if let Some(op) = ["||", "&&", "==", "!=", "<=", ">=", "<<", ">>"]
            .into_iter()
            .find(|o| rest.starts_with(o))
        {
            toks.push(op.to_owned());
            i += op.len();
            continue;
        }
        if b[i].is_ascii_alphanumeric() || b[i] == b'_' {
            let start = i;
            i += 1;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            toks.push(s[start..i].to_owned());
            continue;
        }
        if b[i] == b'\'' {
            let start = i;
            i += 1;
            while i < b.len() {
                if b[i] == b'\\' && i + 1 < b.len() {
                    i += 2;
                    continue;
                }
                if b[i] == b'\'' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            toks.push(s[start..i].to_owned());
            continue;
        }
        toks.push((b[i] as char).to_string());
        i += 1;
    }
    toks
}

struct PpExprParser<'a> {
    toks: &'a [String],
    pos: usize,
    file: &'a str,
    span: &'a Range<usize>,
}

impl<'a> PpExprParser<'a> {
    fn peek(&self) -> Option<&str> {
        self.toks.get(self.pos).map(String::as_str)
    }

    fn consume(&mut self, expected: &str) -> bool {
        if self.peek() == Some(expected) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn parse_ternary(&mut self) -> DiagnosticResult<i64> {
        let cond = self.parse_log_or()?;
        if self.consume("?") {
            let yes = self.parse_ternary()?;
            if !self.consume(":") {
                return Err(pp_err(
                    self.file,
                    self.span.clone(),
                    "E-PP-EXPR",
                    "expected ':' in #if ternary",
                ));
            }
            let no = self.parse_ternary()?;
            return Ok(if cond != 0 { yes } else { no });
        }
        Ok(cond)
    }

    fn parse_log_or(&mut self) -> DiagnosticResult<i64> {
        let mut lhs = self.parse_log_and()?;
        while self.consume("||") {
            let rhs = self.parse_log_and()?;
            lhs = i64::from(lhs != 0 || rhs != 0);
        }
        Ok(lhs)
    }

    fn parse_log_and(&mut self) -> DiagnosticResult<i64> {
        let mut lhs = self.parse_bit_or()?;
        while self.consume("&&") {
            let rhs = self.parse_bit_or()?;
            lhs = i64::from(lhs != 0 && rhs != 0);
        }
        Ok(lhs)
    }

    fn parse_bit_or(&mut self) -> DiagnosticResult<i64> {
        let mut lhs = self.parse_bit_xor()?;
        while self.consume("|") {
            lhs |= self.parse_bit_xor()?;
        }
        Ok(lhs)
    }

    fn parse_bit_xor(&mut self) -> DiagnosticResult<i64> {
        let mut lhs = self.parse_bit_and()?;
        while self.consume("^") {
            lhs ^= self.parse_bit_and()?;
        }
        Ok(lhs)
    }

    fn parse_bit_and(&mut self) -> DiagnosticResult<i64> {
        let mut lhs = self.parse_eq()?;
        while self.consume("&") {
            lhs &= self.parse_eq()?;
        }
        Ok(lhs)
    }

    fn parse_eq(&mut self) -> DiagnosticResult<i64> {
        let mut lhs = self.parse_rel()?;
        loop {
            if self.consume("==") {
                lhs = i64::from(lhs == self.parse_rel()?);
            } else if self.consume("!=") {
                lhs = i64::from(lhs != self.parse_rel()?);
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_rel(&mut self) -> DiagnosticResult<i64> {
        let mut lhs = self.parse_shift()?;
        loop {
            if self.consume("<") {
                lhs = i64::from(lhs < self.parse_shift()?);
            } else if self.consume("<=") {
                lhs = i64::from(lhs <= self.parse_shift()?);
            } else if self.consume(">") {
                lhs = i64::from(lhs > self.parse_shift()?);
            } else if self.consume(">=") {
                lhs = i64::from(lhs >= self.parse_shift()?);
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_shift(&mut self) -> DiagnosticResult<i64> {
        let mut lhs = self.parse_add()?;
        loop {
            if self.consume("<<") {
                let r = self.parse_add()?;
                lhs = lhs.wrapping_shl(r as u32);
            } else if self.consume(">>") {
                let r = self.parse_add()?;
                lhs = lhs.wrapping_shr(r as u32);
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_add(&mut self) -> DiagnosticResult<i64> {
        let mut lhs = self.parse_mul()?;
        loop {
            if self.consume("+") {
                lhs = lhs.wrapping_add(self.parse_mul()?);
            } else if self.consume("-") {
                lhs = lhs.wrapping_sub(self.parse_mul()?);
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_mul(&mut self) -> DiagnosticResult<i64> {
        let mut lhs = self.parse_unary()?;
        loop {
            if self.consume("*") {
                lhs = lhs.wrapping_mul(self.parse_unary()?);
            } else if self.consume("/") {
                let r = self.parse_unary()?;
                if r == 0 {
                    return Err(pp_err(
                        self.file,
                        self.span.clone(),
                        "E-PP-EXPR",
                        "division by zero in #if",
                    ));
                }
                lhs = lhs.wrapping_div(r);
            } else if self.consume("%") {
                let r = self.parse_unary()?;
                if r == 0 {
                    return Err(pp_err(
                        self.file,
                        self.span.clone(),
                        "E-PP-EXPR",
                        "modulo by zero in #if",
                    ));
                }
                lhs = lhs.wrapping_rem(r);
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> DiagnosticResult<i64> {
        if self.consume("!") {
            return Ok(i64::from(self.parse_unary()? == 0));
        }
        if self.consume("~") {
            return Ok(!self.parse_unary()?);
        }
        if self.consume("-") {
            return Ok(self.parse_unary()?.wrapping_neg());
        }
        if self.consume("+") {
            return self.parse_unary();
        }
        if self.consume("(") {
            let v = self.parse_ternary()?;
            if !self.consume(")") {
                return Err(pp_err(
                    self.file,
                    self.span.clone(),
                    "E-PP-EXPR",
                    "expected ')' in #if",
                ));
            }
            return Ok(v);
        }
        let Some(tok) = self.peek().map(ToOwned::to_owned) else {
            return Err(pp_err(
                self.file,
                self.span.clone(),
                "E-PP-EXPR",
                "expected operand in #if",
            ));
        };
        self.pos += 1;
        if tok.starts_with('\'') && tok.ends_with('\'') && tok.len() >= 3 {
            let ch = tok.as_bytes()[1];
            return Ok(i64::from(ch));
        }
        let cleaned = tok.trim_end_matches(['u', 'U', 'l', 'L']);
        if let Some(hex) = cleaned
            .strip_prefix("0x")
            .or_else(|| cleaned.strip_prefix("0X"))
        {
            return i64::from_str_radix(hex, 16).map_err(|_| {
                pp_err(
                    self.file,
                    self.span.clone(),
                    "E-PP-EXPR",
                    format!("invalid hex literal {tok}"),
                )
            });
        }
        if cleaned.as_bytes().first().is_some_and(u8::is_ascii_digit) {
            return cleaned.parse::<i64>().map_err(|_| {
                pp_err(
                    self.file,
                    self.span.clone(),
                    "E-PP-EXPR",
                    format!("invalid int literal {tok}"),
                )
            });
        }
        // Per C11 6.10.1: undefined identifiers evaluate to 0
        Ok(0)
    }
}

fn pp_err(file: &str, span: Range<usize>, code: &str, msg: impl Into<String>) -> Box<Diagnostic> {
    c11_error(file, span, code, "preprocess", msg)
}

/// A `user_source` diagnostic with `code` and `stage` at `span` of `file`.
pub fn c11_error(
    file: &str,
    span: Range<usize>,
    code: &str,
    stage: &str,
    message: impl Into<String>,
) -> Box<Diagnostic> {
    let mut diag =
        Diagnostic::project_config(code, message, "check the C11 source against c11/0.2 rules");
    diag.category = "user_source".to_owned();
    diag.stage = stage.to_owned();
    diag.primary = Some(Box::new(SourceSpan {
        file: file.to_owned(),
        start: span.start,
        end: span.end,
    }));
    diag
}

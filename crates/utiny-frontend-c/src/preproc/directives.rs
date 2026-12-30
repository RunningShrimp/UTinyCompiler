//! Preprocessor directive engine (`#include`, `#include_next`, `#define`, `#if`,
//! `#elifdef`, `#pragma`, `#line`, `#error`, `#warning`) and builtin/attribute query tables.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use utiny_base::diagnostic::Diagnostic;
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::hash::FxBuildHasher;
use utiny_frontend_kit::diag::syntax_error;

use crate::preproc::if_eval::eval_if_expr;
use crate::preproc::lexer::{LexedHeader, PpLocation, PpToken, PpTokenKind, lex_pp_tokens};
use crate::preproc::macro_expand::{ExpandBudget, ExpandState, MacroDef, MacroKind, MacroTable};
use crate::preproc::{
    HeaderProvider, PackAction, PragmaPackEvent, PragmaVisibilityEvent, PreprocConfig,
    VisibilityKind, normalize_path, parent_dir,
};

type IncludeResolveEntry = Option<(String, Option<usize>, Arc<LexedHeader>)>;
type IncludeResolveCache =
    HashMap<(String, bool, Option<String>), IncludeResolveEntry, FxBuildHasher>;

/// Query parameters passed from `#if __has_include(...)` / `__has_include_next(...)`.
pub struct IncludeQuery<'a> {
    pub name: &'a str,
    pub is_angle: bool,
    pub is_next: bool,
}

#[derive(Debug, Clone, Copy)]
struct CondFrame {
    active: bool,
    any_taken: bool,
    parent_active: bool,
    saw_else: bool,
    loc_idx: usize,
}

#[derive(Debug, Clone)]
struct DirectInclude {
    include_name: String,
    resolved_path: String,
    span: utiny_base::diagnostic::SourceSpan,
    out_range: std::ops::Range<usize>,
}

/// Active state of the recursive-descent directive processor.
pub struct Preprocessor<'a> {
    pub config: &'a PreprocConfig,
    pub provider: &'a dyn HeaderProvider,
    pub macros: MacroTable,
    pub output: Vec<PpToken>,
    pub included_files: BTreeSet<String>,
    pub pragma_packs: Vec<PragmaPackEvent>,
    pub pragma_visibilities: Vec<PragmaVisibilityEvent>,
    pub diagnostics: DiagnosticBag,
    pub pragma_once: BTreeSet<String>,
    pub include_guards: std::collections::BTreeMap<String, String>,
    pub counter: u64,
    pub base_file: String,
    direct_user_includes: Vec<DirectInclude>,
    quote_include_len: usize,
    unified_include_dirs: Vec<String>,
    // Lookup-only cache for non-`#include_next` resolutions (never iterated).
    include_resolve_cache: IncludeResolveCache,
}

impl<'a> Preprocessor<'a> {
    pub fn new(
        entry_file: &str,
        config: &'a PreprocConfig,
        provider: &'a dyn HeaderProvider,
    ) -> Self {
        let mut macros = MacroTable::new();
        crate::preproc::predefined::install_predefined_macros(&mut macros, config);
        for (k, v) in &config.defines {
            macros.define_from_cli(k, v.as_deref());
        }
        for u in &config.undefs {
            macros.undef(u);
        }
        let quote_include_len = config.quote_include_dirs.len();
        let mut unified_include_dirs = Vec::with_capacity(
            quote_include_len
                + config.include_dirs.len()
                + config.system_include_dirs.len()
                + config.after_include_dirs.len(),
        );
        unified_include_dirs.extend(config.quote_include_dirs.iter().cloned());
        unified_include_dirs.extend(config.include_dirs.iter().cloned());
        unified_include_dirs.extend(config.system_include_dirs.iter().cloned());
        unified_include_dirs.extend(config.after_include_dirs.iter().cloned());
        Self {
            config,
            provider,
            macros,
            output: Vec::new(),
            included_files: BTreeSet::new(),
            pragma_packs: Vec::new(),
            pragma_visibilities: Vec::new(),
            diagnostics: DiagnosticBag::new(config.limits),
            pragma_once: BTreeSet::new(),
            include_guards: std::collections::BTreeMap::new(),
            counter: 0,
            base_file: normalize_path(entry_file),
            direct_user_includes: Vec::new(),
            quote_include_len,
            unified_include_dirs,
            include_resolve_cache: HashMap::with_hasher(FxBuildHasher),
        }
    }

    pub fn process_forced_includes(&mut self) {
        for raw_path in &self.config.forced_includes {
            let norm = normalize_path(raw_path);
            let resolved = if let Some(hdr) = self.provider.read_lexed_header(&norm) {
                Some((norm, None, hdr))
            } else {
                let base_file = self.base_file.clone();
                self.resolve_include(raw_path, false, false, &base_file, None)
            };
            if let Some((path, search_idx, hdr)) = resolved {
                self.include_file(&path, search_idx, 1, None, Some(hdr));
            } else {
                self.diagnostics.push_boxed(syntax_error(
                    "E-C-PREPROC",
                    format!("forced include file `{raw_path}` not found"),
                    utiny_base::diagnostic::SourceSpan {
                        file: self.base_file.clone(),
                        start: 0,
                        end: 0,
                    },
                    "check the `-include` path and include search directories",
                ));
            }
        }
    }

    #[inline]
    fn can_trigger_expansion(&self, tok: &PpToken) -> bool {
        tok.placemarker
            || (tok.kind == PpTokenKind::Ident
                && (self.macros.is_defined(tok.text.as_ref()) || tok.text.as_ref() == "_Pragma"))
    }

    pub fn process_tokens(
        &mut self,
        file: &str,
        tokens: &[PpToken],
        search_idx: Option<usize>,
        depth: usize,
    ) {
        let mut cond_stack: Vec<CondFrame> = Vec::new();
        let mut virtual_file: Option<String> = None;
        let mut line_offset: i64 = 0;
        let mut pending_chunk: Vec<PpToken> = Vec::new();
        let mut scratch_pragmas: Vec<(usize, String, PpLocation)> = Vec::new();
        let mut paren_depth: usize = 0;
        let mut i = 0usize;

        while i < tokens.len() {
            let is_active = cond_stack.last().is_none_or(|f| f.active);

            // Directive lines start with `#` at beginning of logical line.
            if tokens[i].at_bol && tokens[i].is_punct("#") {
                let hash_idx = i;
                let hash_tok = &tokens[hash_idx];
                let line_end = find_line_end(tokens, i + 1);
                let rest = &tokens[i + 1..line_end];
                i = line_end;

                let Some(head) = rest.first() else {
                    continue; // Null directive `#`
                };
                if head.kind == PpTokenKind::Number && is_active {
                    self.flush_expanded_chunk(
                        &mut pending_chunk,
                        &mut scratch_pragmas,
                        &mut paren_depth,
                        depth,
                        virtual_file.as_deref(),
                        line_offset,
                    );
                    self.handle_linemarker(rest, &mut virtual_file, &mut line_offset);
                    continue;
                }
                if head.kind != PpTokenKind::Ident {
                    if is_active {
                        self.diagnostics.push_boxed(syntax_error(
                            "E-C-PREPROC",
                            format!("invalid preprocessing directive `#{}`", head.text),
                            head.loc.to_source_span(),
                            "use a valid C preprocessor directive",
                        ));
                    }
                    continue;
                }
                let dname = head.text.as_ref();
                let args = &rest[1..];
                match dname {
                    "if" => {
                        let parent_active = is_active;
                        let cond = if parent_active {
                            self.eval_if(
                                args,
                                &hash_tok.loc,
                                file,
                                search_idx,
                                depth,
                                virtual_file.as_deref(),
                                line_offset,
                            )
                        } else {
                            false
                        };
                        cond_stack.push(CondFrame {
                            active: parent_active && cond,
                            any_taken: cond,
                            parent_active,
                            saw_else: false,
                            loc_idx: hash_idx,
                        });
                    }
                    "ifdef" | "ifndef" => {
                        let parent_active = is_active;
                        let want_defined = dname == "ifdef";
                        let cond = if parent_active {
                            match args.first() {
                                Some(t) if t.kind == PpTokenKind::Ident => {
                                    self.macros.is_defined(&t.text) == want_defined
                                }
                                _ => {
                                    self.diagnostics.push_boxed(syntax_error(
                                        "E-C-PREPROC",
                                        format!("expected macro name after `#{dname}`"),
                                        hash_tok.loc.to_source_span(),
                                        format!("write `#{dname} MACRO`"),
                                    ));
                                    false
                                }
                            }
                        } else {
                            false
                        };
                        cond_stack.push(CondFrame {
                            active: parent_active && cond,
                            any_taken: cond,
                            parent_active,
                            saw_else: false,
                            loc_idx: hash_idx,
                        });
                    }
                    "elif" | "elifdef" | "elifndef" => {
                        let Some(frame) = cond_stack.last().copied() else {
                            self.diagnostics.push_boxed(syntax_error(
                                "E-C-PREPROC",
                                format!("`#{dname}` without matching `#if`"),
                                hash_tok.loc.to_source_span(),
                                "remove the stray directive or add a matching `#if`",
                            ));
                            continue;
                        };
                        if frame.saw_else {
                            self.diagnostics.push_boxed(syntax_error(
                                "E-C-PREPROC",
                                format!("`#{dname}` after `#else`"),
                                hash_tok.loc.to_source_span(),
                                format!("move `#{dname}` before `#else`"),
                            ));
                            continue;
                        }
                        let cond = if frame.parent_active && !frame.any_taken {
                            match dname {
                                "elif" => self.eval_if(
                                    args,
                                    &hash_tok.loc,
                                    file,
                                    search_idx,
                                    depth,
                                    virtual_file.as_deref(),
                                    line_offset,
                                ),
                                "elifdef" | "elifndef" => {
                                    let want_defined = dname == "elifdef";
                                    match args.first() {
                                        Some(t) if t.kind == PpTokenKind::Ident => {
                                            self.macros.is_defined(&t.text) == want_defined
                                        }
                                        _ => {
                                            self.diagnostics.push_boxed(syntax_error(
                                                "E-C-PREPROC",
                                                format!("expected macro name after `#{dname}`"),
                                                hash_tok.loc.to_source_span(),
                                                format!("write `#{dname} MACRO`"),
                                            ));
                                            false
                                        }
                                    }
                                }
                                _ => false,
                            }
                        } else {
                            false
                        };
                        if let Some(top) = cond_stack.last_mut() {
                            top.active = frame.parent_active && !frame.any_taken && cond;
                            top.any_taken = frame.any_taken || cond;
                        }
                    }
                    "else" => {
                        let Some(top) = cond_stack.last_mut() else {
                            self.diagnostics.push_boxed(syntax_error(
                                "E-C-PREPROC",
                                "`#else` without matching `#if`",
                                hash_tok.loc.to_source_span(),
                                "remove the stray `#else` or add a matching `#if`",
                            ));
                            continue;
                        };
                        if top.saw_else {
                            self.diagnostics.push_boxed(syntax_error(
                                "E-C-PREPROC",
                                "duplicate `#else` in conditional block",
                                hash_tok.loc.to_source_span(),
                                "use `#elif` for additional branches",
                            ));
                            continue;
                        }
                        top.saw_else = true;
                        top.active = top.parent_active && !top.any_taken;
                        top.any_taken = true;
                    }
                    "endif" => {
                        if cond_stack.pop().is_none() {
                            self.diagnostics.push_boxed(syntax_error(
                                "E-C-PREPROC",
                                "`#endif` without matching `#if`",
                                hash_tok.loc.to_source_span(),
                                "remove the stray `#endif`",
                            ));
                        }
                    }
                    "define" | "undef" | "include" | "include_next" | "line" | "pragma"
                    | "error" | "warning"
                        if is_active =>
                    {
                        self.flush_expanded_chunk(
                            &mut pending_chunk,
                            &mut scratch_pragmas,
                            &mut paren_depth,
                            depth,
                            virtual_file.as_deref(),
                            line_offset,
                        );
                        match dname {
                            "define" => self.handle_define(args, &hash_tok.loc),
                            "undef" => {
                                if let Some(name) =
                                    args.first().filter(|t| t.kind == PpTokenKind::Ident)
                                {
                                    self.macros.undef(&name.text);
                                }
                            }
                            "include" | "include_next" => {
                                self.handle_include(
                                    dname == "include_next",
                                    args,
                                    &hash_tok.loc,
                                    file,
                                    search_idx,
                                    depth,
                                    virtual_file.as_deref(),
                                    line_offset,
                                );
                            }
                            "line" => {
                                self.handle_line_directive(
                                    args,
                                    &hash_tok.loc,
                                    file,
                                    depth,
                                    &mut virtual_file,
                                    &mut line_offset,
                                );
                            }
                            "pragma" => {
                                self.handle_pragma(
                                    args,
                                    file,
                                    depth,
                                    virtual_file.as_deref(),
                                    line_offset,
                                );
                            }
                            "error" => {
                                let msg = join_directive_text(args);
                                self.diagnostics.push_boxed(syntax_error(
                                    "E-C-PREPROC-ERROR",
                                    format!("#error {msg}"),
                                    hash_tok.loc.to_source_span(),
                                    "check preprocessor feature macros and target flags",
                                ));
                            }
                            "warning" => {
                                let msg = join_directive_text(args);
                                let mut d = Diagnostic::warning_with_span(
                                    "W-C-PREPROC-WARNING",
                                    "preprocess",
                                    format!("#warning {msg}"),
                                    hash_tok.loc.to_source_span(),
                                    "review the preprocessor warning condition",
                                );
                                d.explain_id = Some("preproc.warning".to_owned());
                                self.diagnostics.push_boxed(d);
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
                if paren_depth == 0
                    && matches!(
                        dname,
                        "if" | "ifdef"
                            | "ifndef"
                            | "elif"
                            | "elifdef"
                            | "elifndef"
                            | "else"
                            | "endif"
                    )
                {
                    self.flush_expanded_chunk(
                        &mut pending_chunk,
                        &mut scratch_pragmas,
                        &mut paren_depth,
                        depth,
                        virtual_file.as_deref(),
                        line_offset,
                    );
                }
                continue;
            }

            if !is_active {
                i += 1;
                continue;
            }

            // Collect a maximal contiguous chunk of non-directive tokens (stop at `#` at BOL).
            let start = i;
            i += 1;
            while i < tokens.len() && !(tokens[i].at_bol && tokens[i].is_punct("#")) {
                i += 1;
            }
            let slice = &tokens[start..i];
            if pending_chunk.is_empty() && paren_depth == 0 {
                let first_exp = slice
                    .iter()
                    .position(|tok| self.can_trigger_expansion(tok))
                    .unwrap_or(slice.len());
                if first_exp > 0 {
                    for tok in &slice[..first_exp] {
                        if tok.is_punct("(") {
                            paren_depth += 1;
                        } else if tok.is_punct(")") {
                            paren_depth = paren_depth.saturating_sub(1);
                        }
                    }
                    self.output.extend_from_slice(&slice[..first_exp]);
                }
                if first_exp == slice.len() {
                    continue;
                }
                for tok in &slice[first_exp..] {
                    if tok.is_punct("(") {
                        paren_depth += 1;
                    } else if tok.is_punct(")") {
                        paren_depth = paren_depth.saturating_sub(1);
                    }
                    pending_chunk.push(tok.clone());
                }
            } else {
                for tok in slice {
                    if tok.is_punct("(") {
                        paren_depth += 1;
                    } else if tok.is_punct(")") {
                        paren_depth = paren_depth.saturating_sub(1);
                    }
                    pending_chunk.push(tok.clone());
                }
            }
            if paren_depth == 0 {
                self.flush_expanded_chunk(
                    &mut pending_chunk,
                    &mut scratch_pragmas,
                    &mut paren_depth,
                    depth,
                    virtual_file.as_deref(),
                    line_offset,
                );
            }
        }

        self.flush_expanded_chunk(
            &mut pending_chunk,
            &mut scratch_pragmas,
            &mut paren_depth,
            depth,
            virtual_file.as_deref(),
            line_offset,
        );

        for frame in cond_stack {
            self.diagnostics.push_boxed(syntax_error(
                "E-C-PREPROC",
                "unterminated `#if` / `#ifdef` / `#ifndef` conditional directive",
                tokens[frame.loc_idx].loc.to_source_span(),
                "add a matching `#endif` before end of file",
            ));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn flush_expanded_chunk(
        &mut self,
        pending_chunk: &mut Vec<PpToken>,
        pragmas: &mut Vec<(usize, String, PpLocation)>,
        paren_depth: &mut usize,
        depth: usize,
        virtual_file: Option<&str>,
        line_offset: i64,
    ) {
        if pending_chunk.is_empty() {
            *paren_depth = 0;
            return;
        }
        *paren_depth = 0;
        let base_len = self.output.len();
        self.output.reserve(pending_chunk.len());
        pending_chunk.reverse();
        pragmas.clear();
        {
            let mut ex = ExpandState {
                macros: &self.macros,
                counter: &mut self.counter,
                include_level: depth,
                base_file: &self.base_file,
                virtual_file,
                line_offset,
                diagnostics: &mut self.diagnostics,
                pragmas,
                depth: 0,
                budget: ExpandBudget::default(),
            };
            ex.expand_pending(pending_chunk, &mut self.output, base_len, false);
        }
        pending_chunk.clear();
        for (tok_idx, ptext, ploc) in pragmas.drain(..) {
            let target_file = ploc.file.as_ref();
            let tok_idx = tok_idx.min(self.output.len());
            self.dispatch_pragma_string(&ptext, tok_idx, target_file, Some(&ploc));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn eval_if(
        &mut self,
        args: &[PpToken],
        hash_loc: &PpLocation,
        file: &str,
        search_idx: Option<usize>,
        depth: usize,
        virtual_file: Option<&str>,
        line_offset: i64,
    ) -> bool {
        let mut pragmas = Vec::new();
        let config = self.config;
        let provider = self.provider;
        let macros = &self.macros;
        let quote_len = self.quote_include_len;
        let unified_dirs = &self.unified_include_dirs;
        let resolve_cache = &mut self.include_resolve_cache;
        let is_c23 = config.standard.is_c23();
        let char_unsigned = config.unsigned_char || config.target.arch == "aarch64";
        let mut ex = ExpandState {
            macros,
            counter: &mut self.counter,
            include_level: depth,
            base_file: &self.base_file,
            virtual_file,
            line_offset,
            diagnostics: &mut self.diagnostics,
            pragmas: &mut pragmas,
            depth: 0,
            budget: ExpandBudget::default(),
        };
        let res = eval_if_expr(args, hash_loc, &mut ex, is_c23, char_unsigned, |q| {
            resolve_include_cached(
                unified_dirs,
                quote_len,
                provider,
                resolve_cache,
                q.name,
                q.is_angle,
                q.is_next,
                file,
                search_idx,
            )
            .is_some()
        });
        let tok_idx = self.output.len();
        for (_, ptext, ploc) in pragmas {
            self.dispatch_pragma_string(&ptext, tok_idx, ploc.file.as_ref(), Some(&ploc));
        }
        res
    }

    fn handle_define(&mut self, args: &[PpToken], hash_loc: &PpLocation) {
        let Some(name_tok) = args.first() else {
            self.diagnostics.push_boxed(syntax_error(
                "E-C-PREPROC",
                "expected macro name after `#define`",
                hash_loc.to_source_span(),
                "write `#define NAME replacement`",
            ));
            return;
        };
        if name_tok.kind != PpTokenKind::Ident {
            self.diagnostics.push_boxed(syntax_error(
                "E-C-PREPROC",
                format!(
                    "macro name must be an identifier, found `{}`",
                    name_tok.text
                ),
                name_tok.loc.to_source_span(),
                "use a valid C identifier",
            ));
            return;
        }
        let name = Arc::clone(&name_tok.text);
        let def_loc = name_tok.loc.clone();

        // Function-like macro iff `(` immediately follows macro name with NO whitespace.
        if let Some(lp) = args.get(1) {
            if !lp.leading_space && lp.is_punct("(") {
                let mut params: Vec<Arc<str>> = Vec::new();
                let mut variadic = false;
                let mut variadic_name: Option<Arc<str>> = None;
                let mut expect_comma = false;
                let mut saw_trailing_comma = false;
                let mut closed = false;
                let mut j = 2usize;
                while j < args.len() {
                    let cur = &args[j];
                    if cur.is_punct(")") {
                        if saw_trailing_comma {
                            self.diagnostics.push_boxed(syntax_error(
                                "E-C-PREPROC",
                                format!("expected parameter name before `)` in macro `{name}`"),
                                cur.loc.to_source_span(),
                                "remove the trailing comma in the macro parameter list",
                            ));
                            return;
                        }
                        closed = true;
                        j += 1;
                        break;
                    }
                    if variadic {
                        self.diagnostics.push_boxed(syntax_error(
                            "E-C-PREPROC",
                            format!("expected `)` after `...` in macro `{name}`"),
                            cur.loc.to_source_span(),
                            "place `...` as the last macro parameter",
                        ));
                        return;
                    }
                    if expect_comma {
                        if cur.is_punct(",") {
                            expect_comma = false;
                            saw_trailing_comma = true;
                            j += 1;
                            continue;
                        }
                        self.diagnostics.push_boxed(syntax_error(
                            "E-C-PREPROC",
                            format!(
                                "expected `,` or `)` in macro `{name}` parameter list, found `{}`",
                                cur.text
                            ),
                            cur.loc.to_source_span(),
                            "separate macro parameters with commas",
                        ));
                        return;
                    }
                    if cur.is_punct("...") {
                        variadic = true;
                        saw_trailing_comma = false;
                        j += 1;
                        continue;
                    }
                    if cur.kind == PpTokenKind::Ident {
                        let pname = Arc::clone(&cur.text);
                        if params.iter().any(|p| p.as_ref() == pname.as_ref()) {
                            self.diagnostics.push_boxed(syntax_error(
                                "E-C-PREPROC",
                                format!("duplicate macro parameter name `{pname}` in `{name}`"),
                                cur.loc.to_source_span(),
                                "give each macro parameter a unique name",
                            ));
                            return;
                        }
                        if args.get(j + 1).is_some_and(|n| n.is_punct("...")) {
                            variadic = true;
                            variadic_name = Some(pname);
                            saw_trailing_comma = false;
                            j += 2;
                            continue;
                        }
                        params.push(pname);
                        expect_comma = true;
                        saw_trailing_comma = false;
                        j += 1;
                        continue;
                    }
                    self.diagnostics.push_boxed(syntax_error(
                        "E-C-PREPROC",
                        format!(
                            "invalid token `{}` in macro `{name}` parameter list",
                            cur.text
                        ),
                        cur.loc.to_source_span(),
                        "use identifier names or `...` as macro parameters",
                    ));
                    return;
                }
                if !closed {
                    self.diagnostics.push_boxed(syntax_error(
                        "E-C-PREPROC",
                        format!("unterminated parameter list for macro `{name}`"),
                        lp.loc.to_source_span(),
                        "add a closing `)` to the `#define` parameter list",
                    ));
                    return;
                }
                let mut body = args[j..].to_vec();
                if let Some(first) = body.first_mut() {
                    first.leading_space = false;
                    first.at_bol = false;
                }
                self.macros.define(MacroDef {
                    name,
                    kind: MacroKind::Function {
                        params,
                        variadic,
                        variadic_name,
                    },
                    body,
                    body_loc_arc: None,
                    def_loc,
                    is_builtin: false,
                });
                return;
            }
        }

        let mut body = args[1..].to_vec();
        if let Some(first) = body.first_mut() {
            first.leading_space = false;
            first.at_bol = false;
        }
        self.macros.define(MacroDef {
            name,
            kind: MacroKind::Object,
            body,
            body_loc_arc: None,
            def_loc,
            is_builtin: false,
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_include(
        &mut self,
        is_next: bool,
        args: &[PpToken],
        hash_loc: &PpLocation,
        current_file: &str,
        current_search_idx: Option<usize>,
        depth: usize,
        virtual_file: Option<&str>,
        line_offset: i64,
    ) {
        if depth >= self.config.max_include_depth {
            self.diagnostics.push_boxed(syntax_error(
                "E-C-PREPROC",
                format!(
                    "include depth limit ({}) exceeded",
                    self.config.max_include_depth
                ),
                hash_loc.to_source_span(),
                "break circular `#include` cycles",
            ));
            return;
        }

        let parsed = parse_header_operand(args).or_else(|| {
            let mut pragmas = Vec::new();
            let expanded = {
                let mut ex = ExpandState {
                    macros: &self.macros,
                    counter: &mut self.counter,
                    include_level: depth,
                    base_file: &self.base_file,
                    virtual_file,
                    line_offset,
                    diagnostics: &mut self.diagnostics,
                    pragmas: &mut pragmas,
                    depth: 0,
                    budget: ExpandBudget::default(),
                };
                ex.expand_tokens(args.to_vec())
            };
            parse_header_operand(&expanded)
        });

        let Some((hdr_name, is_angle)) = parsed else {
            self.diagnostics.push_boxed(syntax_error(
                "E-C-PREPROC",
                "expected \"file\" or <file> after `#include`",
                hash_loc.to_source_span(),
                "provide a valid header filename",
            ));
            return;
        };

        if let Some((path, search_idx, header)) = self.resolve_include(
            &hdr_name,
            is_angle,
            is_next,
            current_file,
            current_search_idx,
        ) {
            let out_start = self.output.len();
            self.include_file(&path, search_idx, depth + 1, Some(hash_loc), Some(header));
            let out_end = self.output.len();
            if depth == 0 && !is_angle && !path.starts_with("/usr/") {
                self.direct_user_includes.push(DirectInclude {
                    include_name: hdr_name,
                    resolved_path: normalize_path(&path),
                    span: hash_loc.to_source_span(),
                    out_range: out_start..out_end,
                });
            }
        } else {
            let delim_l = if is_angle { '<' } else { '"' };
            let delim_r = if is_angle { '>' } else { '"' };
            self.diagnostics.push_boxed(syntax_error(
                "E-C-PREPROC",
                format!("fatal error: {delim_l}{hdr_name}{delim_r}: No such file or directory"),
                hash_loc.to_source_span(),
                "add the containing directory with `-I` or check `--sysroot`",
            ));
        }
    }

    pub fn emit_unused_include_warnings(&mut self) {
        if self.direct_user_includes.is_empty() {
            return;
        }
        let mut root_idents: BTreeSet<&str> = BTreeSet::new();
        let mut used_files: BTreeSet<&str> = BTreeSet::new();
        for tok in &self.output {
            if tok.loc.file.as_ref() == self.base_file.as_str() {
                if tok.kind == PpTokenKind::Ident {
                    root_idents.insert(tok.text.as_ref());
                }
                let mut cur = tok.loc.expansion_from.as_deref();
                while let Some(orig) = cur {
                    used_files.insert(orig.file.as_ref());
                    cur = orig.expansion_from.as_deref();
                }
            } else if tok
                .loc
                .expansion_from
                .as_deref()
                .is_some_and(|o| o.file.as_ref() == self.base_file.as_str())
            {
                // Macro expansion originating from header, invoked in base_file.
                used_files.insert(tok.loc.file.as_ref());
                let mut cur = tok.loc.expansion_from.as_deref();
                while let Some(orig) = cur {
                    used_files.insert(orig.file.as_ref());
                    cur = orig.expansion_from.as_deref();
                }
            }
        }
        let is_c_kw = |s: &str| {
            matches!(
                s,
                "auto"
                    | "break"
                    | "case"
                    | "char"
                    | "const"
                    | "continue"
                    | "default"
                    | "do"
                    | "double"
                    | "else"
                    | "enum"
                    | "extern"
                    | "float"
                    | "for"
                    | "goto"
                    | "if"
                    | "inline"
                    | "int"
                    | "long"
                    | "register"
                    | "restrict"
                    | "return"
                    | "short"
                    | "signed"
                    | "sizeof"
                    | "static"
                    | "struct"
                    | "switch"
                    | "typedef"
                    | "union"
                    | "unsigned"
                    | "void"
                    | "volatile"
                    | "while"
                    | "_Bool"
                    | "_Alignas"
                    | "_Alignof"
                    | "_Atomic"
                    | "_Complex"
                    | "_Generic"
                    | "_Noreturn"
                    | "_Static_assert"
                    | "_Thread_local"
            )
        };
        let includes = std::mem::take(&mut self.direct_user_includes);
        for inc in includes {
            if used_files.contains(inc.resolved_path.as_str()) {
                continue;
            }
            let seg = self.output.get(inc.out_range).unwrap_or(&[]);
            let any_used = seg
                .iter()
                .filter(|t| t.kind == PpTokenKind::Ident && !is_c_kw(&t.text))
                .any(|t| root_idents.contains(t.text.as_ref()));
            if !any_used {
                let mut diag = Diagnostic::warning_with_span(
                    "W-UNUSED-INCLUDE",
                    "preprocess",
                    format!("included header \"{}\" is not used", inc.include_name),
                    inc.span,
                    format!("remove unused `#include \"{}\"`", inc.include_name),
                );
                diag.anchor = Some(format!("include:{}", inc.include_name));
                self.diagnostics.push_boxed(diag);
            }
        }
    }

    fn resolve_include(
        &mut self,
        hdr_name: &str,
        is_angle: bool,
        is_next: bool,
        current_file: &str,
        current_search_idx: Option<usize>,
    ) -> IncludeResolveEntry {
        resolve_include_cached(
            &self.unified_include_dirs,
            self.quote_include_len,
            self.provider,
            &mut self.include_resolve_cache,
            hdr_name,
            is_angle,
            is_next,
            current_file,
            current_search_idx,
        )
    }

    fn include_file(
        &mut self,
        path: &str,
        search_idx: Option<usize>,
        depth: usize,
        call_loc: Option<&PpLocation>,
        preloaded: Option<Arc<LexedHeader>>,
    ) {
        let norm = normalize_path(path);
        if self.pragma_once.contains(&norm) {
            return;
        }
        if let Some(guard) = self.include_guards.get(&norm) {
            if self.macros.is_defined(guard) {
                return;
            }
        }
        let header = match preloaded {
            Some(h) => h,
            None => match self.provider.read_lexed_header(&norm) {
                Some(h) => h,
                None => {
                    if let Some(loc) = call_loc {
                        self.diagnostics.push_boxed(syntax_error(
                            "E-C-PREPROC",
                            format!("failed to read included header `{norm}`"),
                            loc.to_source_span(),
                            "ensure the header file is readable",
                        ));
                    }
                    return;
                }
            },
        };
        for diag in &header.diagnostics {
            self.diagnostics.push_boxed(Box::new(diag.clone()));
        }
        self.included_files.insert(norm.clone());
        if header.has_pragma_once {
            self.pragma_once.insert(norm.clone());
        }
        if let Some(ref g) = header.include_guard {
            self.include_guards.insert(norm.clone(), g.clone());
        }
        self.process_tokens(&norm, &header.tokens, search_idx, depth);
    }

    fn handle_linemarker(
        &mut self,
        rest: &[PpToken],
        virtual_file: &mut Option<String>,
        line_offset: &mut i64,
    ) {
        if let Some(num_tok) = rest.first().filter(|t| t.kind == PpTokenKind::Number) {
            if let Ok(target_line) = num_tok.text.parse::<i64>() {
                *line_offset = target_line - (num_tok.loc.line as i64 + 1);
            }
        }
        if let Some(file_tok) = rest.get(1).filter(|t| t.kind == PpTokenKind::StringLit) {
            *virtual_file = Some(unquote_simple(&file_tok.text));
        }
    }

    fn handle_line_directive(
        &mut self,
        args: &[PpToken],
        hash_loc: &PpLocation,
        _file: &str,
        depth: usize,
        virtual_file: &mut Option<String>,
        line_offset: &mut i64,
    ) {
        let mut pragmas = Vec::new();
        let expanded = {
            let mut ex = ExpandState {
                macros: &self.macros,
                counter: &mut self.counter,
                include_level: depth,
                base_file: &self.base_file,
                virtual_file: virtual_file.as_deref(),
                line_offset: *line_offset,
                diagnostics: &mut self.diagnostics,
                pragmas: &mut pragmas,
                depth: 0,
                budget: ExpandBudget::default(),
            };
            ex.expand_tokens(args.to_vec())
        };
        let Some(num_tok) = expanded.first().filter(|t| t.kind == PpTokenKind::Number) else {
            self.diagnostics.push_boxed(syntax_error(
                "E-C-PREPROC",
                "expected line number in `#line` directive",
                hash_loc.to_source_span(),
                "write `#line N` or `#line N \"filename\"`",
            ));
            return;
        };
        if let Ok(target_line) = num_tok.text.parse::<i64>() {
            *line_offset = target_line - (hash_loc.line as i64 + 1);
        }
        if let Some(file_tok) = expanded.get(1).filter(|t| t.kind == PpTokenKind::StringLit) {
            *virtual_file = Some(unquote_simple(&file_tok.text));
        }
    }

    fn handle_pragma(
        &mut self,
        args: &[PpToken],
        file: &str,
        depth: usize,
        virtual_file: Option<&str>,
        line_offset: i64,
    ) {
        if args.is_empty() {
            return;
        }
        if args[0].is_ident("once") {
            let f = normalize_path(args[0].loc.file.as_ref());
            self.pragma_once.insert(f);
            return;
        }
        let expanded = if args[0].is_ident("pack") {
            // ISO C11 §6.10.6 / GCC/Clang: macro-expand arguments inside `#pragma pack(...)`.
            let mut pragmas = Vec::new();
            let mut ex = ExpandState {
                macros: &self.macros,
                counter: &mut self.counter,
                include_level: depth,
                base_file: &self.base_file,
                virtual_file,
                line_offset,
                diagnostics: &mut self.diagnostics,
                pragmas: &mut pragmas,
                depth: 0,
                budget: ExpandBudget::default(),
            };
            ex.expand_tokens(args.to_vec())
        } else {
            args.to_vec()
        };
        let text = join_directive_text(&expanded);
        let tok_idx = self.output.len();
        self.dispatch_pragma_string(&text, tok_idx, file, Some(&args[0].loc));
    }

    fn dispatch_pragma_string(
        &mut self,
        text: &str,
        token_index: usize,
        current_file: &str,
        loc: Option<&PpLocation>,
    ) {
        let t = text.trim();
        if t.is_empty() {
            return;
        }
        if t == "once" {
            self.pragma_once.insert(normalize_path(current_file));
            return;
        }
        if let Some(rest) = t.strip_prefix("pack") {
            if let Some(inner) = rest
                .trim()
                .strip_prefix('(')
                .and_then(|s| s.strip_suffix(')'))
            {
                let parts: Vec<&str> = inner
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect();
                let action = match parts.as_slice() {
                    [] => PackAction::Set(None),
                    ["push"] => PackAction::Push(None, None),
                    ["pop"] => PackAction::Pop(None),
                    [arg] => {
                        if let Ok(n) = arg.parse::<u32>() {
                            PackAction::Set(Some(n))
                        } else {
                            if let Some(ploc) = loc {
                                self.diagnostics.push_boxed(syntax_error(
                                    "E-C-PREPROC",
                                    format!("invalid `#pragma pack` argument `{arg}`"),
                                    ploc.to_source_span(),
                                    "use a power-of-two integer, `push`, `pop`, or empty `pack()`",
                                ));
                            }
                            return;
                        }
                    }
                    ["push", arg] => {
                        if let Ok(n) = arg.parse::<u32>() {
                            PackAction::Push(None, Some(n))
                        } else {
                            PackAction::Push(Some((*arg).to_owned()), None)
                        }
                    }
                    ["push", label, num] => {
                        PackAction::Push(Some((*label).to_owned()), num.parse::<u32>().ok())
                    }
                    ["pop", arg] => {
                        if arg.parse::<u32>().is_ok() {
                            PackAction::Pop(None)
                        } else {
                            PackAction::Pop(Some((*arg).to_owned()))
                        }
                    }
                    _ => return,
                };
                self.pragma_packs.push(PragmaPackEvent {
                    token_index,
                    action,
                });
            }
            return;
        }
        if let Some(rest) = t
            .strip_prefix("GCC")
            .or_else(|| t.strip_prefix("clang"))
            .map(str::trim)
        {
            if let Some(vis_rest) = rest.strip_prefix("visibility").map(str::trim) {
                if vis_rest == "pop" {
                    self.pragma_visibilities.push(PragmaVisibilityEvent {
                        token_index,
                        visibility: None,
                    });
                } else if let Some(arg) = vis_rest
                    .strip_prefix("push")
                    .map(str::trim)
                    .and_then(|s| s.strip_prefix('('))
                    .and_then(|s| s.strip_suffix(')'))
                    .map(str::trim)
                {
                    let kind = match arg {
                        "hidden" => VisibilityKind::Hidden,
                        "protected" => VisibilityKind::Protected,
                        _ => VisibilityKind::Default,
                    };
                    self.pragma_visibilities.push(PragmaVisibilityEvent {
                        token_index,
                        visibility: Some(kind),
                    });
                }
            }
        }
    }
}

fn find_line_end(tokens: &[PpToken], start: usize) -> usize {
    let mut i = start;
    while i < tokens.len() && !tokens[i].at_bol {
        i += 1;
    }
    i
}

fn parse_header_operand(tokens: &[PpToken]) -> Option<(String, bool)> {
    if tokens.is_empty() {
        return None;
    }
    if tokens[0].kind == PpTokenKind::HeaderName {
        let s = tokens[0].text.as_ref();
        let name = s
            .strip_prefix('<')
            .and_then(|x| x.strip_suffix('>'))
            .unwrap_or(s);
        return Some((name.to_owned(), true));
    }
    if tokens[0].kind == PpTokenKind::StringLit {
        return Some((unquote_simple(&tokens[0].text), false));
    }
    if tokens.first().is_some_and(|t| t.is_punct("<")) {
        if let Some(end) = tokens.iter().position(|t| t.is_punct(">")) {
            let mut s = String::new();
            for t in &tokens[1..end] {
                s.push_str(&t.text);
            }
            return Some((s, true));
        }
    }
    None
}

fn join_directive_text(tokens: &[PpToken]) -> String {
    let mut out = String::new();
    for (i, t) in tokens.iter().enumerate() {
        if i > 0 && t.leading_space {
            out.push(' ');
        }
        out.push_str(&t.text);
    }
    out
}

fn unquote_simple(s: &str) -> String {
    s.strip_prefix('"')
        .and_then(|x| x.strip_suffix('"'))
        .unwrap_or(s)
        .to_owned()
}

#[allow(clippy::too_many_arguments)]
fn resolve_include_cached(
    unified_dirs: &[String],
    quote_len: usize,
    provider: &dyn HeaderProvider,
    cache: &mut IncludeResolveCache,
    hdr_name: &str,
    is_angle: bool,
    is_next: bool,
    current_file: &str,
    current_search_idx: Option<usize>,
) -> IncludeResolveEntry {
    // Only cache non-`#include_next` resolutions keyed by `(hdr_name, is_angle, cur_dir_for_quote)`.
    let cache_key = if is_next {
        None
    } else {
        let cur_dir_for_quote = if is_angle || hdr_name.starts_with('/') {
            None
        } else {
            Some(parent_dir(current_file))
        };
        let key = (hdr_name.to_owned(), is_angle, cur_dir_for_quote);
        if let Some(hit) = cache.get(&key) {
            return hit.clone();
        }
        Some(key)
    };

    let result = resolve_include_uncached(
        unified_dirs,
        quote_len,
        provider,
        hdr_name,
        is_angle,
        is_next,
        current_file,
        current_search_idx,
    );
    if let Some(key) = cache_key {
        cache.insert(key, result.clone());
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn resolve_include_uncached(
    unified_dirs: &[String],
    quote_len: usize,
    provider: &dyn HeaderProvider,
    hdr_name: &str,
    is_angle: bool,
    is_next: bool,
    current_file: &str,
    current_search_idx: Option<usize>,
) -> IncludeResolveEntry {
    if hdr_name.starts_with('/') {
        let abs = normalize_path(hdr_name);
        return provider.read_lexed_header(&abs).map(|h| (abs, None, h));
    }

    // For `#include "foo.h"` (non-next), check directory of current file first.
    if !is_angle && !is_next {
        let cur_dir = parent_dir(current_file);
        let candidate = if cur_dir.is_empty() {
            normalize_path(hdr_name)
        } else {
            normalize_path(&format!("{cur_dir}/{hdr_name}"))
        };
        if let Some(hdr) = provider.read_lexed_header(&candidate) {
            return Some((candidate, None, hdr));
        }
    }

    // `#include_next` always advances from the unified index of the current header,
    // even when switching between quote and angle forms (matching Clang/GCC).
    let start_idx = if is_next {
        current_search_idx.map_or(if is_angle { quote_len } else { 0 }, |idx| idx + 1)
    } else if is_angle {
        quote_len
    } else {
        0
    };

    for (idx, dir) in unified_dirs.iter().enumerate().skip(start_idx) {
        let candidate = normalize_path(&format!("{dir}/{hdr_name}"));
        if is_next && current_search_idx.is_none() && candidate == normalize_path(current_file) {
            continue;
        }
        if let Some(hdr) = provider.read_lexed_header(&candidate) {
            return Some((candidate, Some(idx), hdr));
        }
    }
    None
}

/// Checks whether a compiler builtin name is supported by `__has_builtin(...)`.
pub fn is_known_builtin(name: &str) -> bool {
    matches!(
        name,
        "__builtin_expect"
            | "__builtin_expect_with_probability"
            | "__builtin_unreachable"
            | "__builtin_trap"
            | "__builtin_offsetof"
            | "__builtin_types_compatible_p"
            | "__builtin_choose_expr"
            | "__builtin_constant_p"
            | "__builtin_object_size"
            | "__builtin_dynamic_object_size"
            | "__builtin_va_list"
            | "__builtin_va_start"
            | "__builtin_va_end"
            | "__builtin_va_copy"
            | "__builtin_va_arg"
            | "__builtin_alloca"
            | "__builtin_memcpy"
            | "__builtin_memmove"
            | "__builtin_memset"
            | "__builtin_memcmp"
            | "__builtin_strlen"
            | "__builtin_strcmp"
            | "__builtin_strcpy"
            | "__builtin_strncpy"
            | "__builtin_bzero"
            | "__builtin_clz"
            | "__builtin_clzl"
            | "__builtin_clzll"
            | "__builtin_ctz"
            | "__builtin_ctzl"
            | "__builtin_ctzll"
            | "__builtin_ffs"
            | "__builtin_ffsl"
            | "__builtin_ffsll"
            | "__builtin_popcount"
            | "__builtin_popcountl"
            | "__builtin_popcountll"
            | "__builtin_parity"
            | "__builtin_parityl"
            | "__builtin_parityll"
            | "__builtin_bswap16"
            | "__builtin_bswap32"
            | "__builtin_bswap64"
            | "__builtin_add_overflow"
            | "__builtin_sub_overflow"
            | "__builtin_mul_overflow"
            | "__builtin_add_overflow_p"
            | "__builtin_sub_overflow_p"
            | "__builtin_mul_overflow_p"
            | "__builtin_huge_val"
            | "__builtin_huge_valf"
            | "__builtin_huge_vall"
            | "__builtin_inf"
            | "__builtin_inff"
            | "__builtin_infl"
            | "__builtin_nan"
            | "__builtin_nanf"
            | "__builtin_nanl"
            | "__builtin_isinf"
            | "__builtin_isnan"
            | "__builtin_signbit"
            | "__builtin_fabs"
            | "__builtin_fabsf"
            | "__builtin_fabsl"
            | "__builtin_return_address"
            | "__builtin_frame_address"
            | "__builtin_prefetch"
            | "__builtin_assume_aligned"
            | "__builtin_c11_atomic_init"
            | "__builtin_c11_atomic_load"
            | "__builtin_c11_atomic_store"
            | "__builtin_c11_atomic_exchange"
            | "__builtin_c11_atomic_compare_exchange_strong"
            | "__builtin_c11_atomic_compare_exchange_weak"
            | "__builtin_c11_atomic_fetch_add"
            | "__builtin_c11_atomic_fetch_sub"
            | "__builtin_c11_atomic_fetch_or"
            | "__builtin_c11_atomic_fetch_xor"
            | "__builtin_c11_atomic_fetch_and"
            | "__builtin_c11_atomic_thread_fence"
            | "__atomic_load_n"
            | "__atomic_store_n"
            | "__atomic_exchange_n"
            | "__atomic_compare_exchange_n"
            | "__atomic_fetch_add"
            | "__atomic_fetch_sub"
            | "__atomic_fetch_or"
            | "__atomic_fetch_and"
            | "__atomic_fetch_xor"
            | "__atomic_thread_fence"
            | "__sync_fetch_and_add"
            | "__sync_fetch_and_sub"
            | "__sync_fetch_and_or"
            | "__sync_fetch_and_and"
            | "__sync_fetch_and_xor"
            | "__sync_bool_compare_and_swap"
            | "__sync_val_compare_and_swap"
            | "__sync_synchronize"
            | "__sync_lock_test_and_set"
            | "__sync_lock_release"
            | "__builtin_launder"
            | "__builtin_classify_type"
            | "__builtin_bit_cast"
    )
}

fn strip_gnu_underscores(name: &str) -> &str {
    if name.len() > 4 && name.starts_with("__") && name.ends_with("__") {
        &name[2..name.len() - 2]
    } else {
        name
    }
}

/// Checks whether a GNU attribute name is supported by `__has_attribute(...)`.
pub fn is_known_attribute(name: &str) -> bool {
    matches!(
        strip_gnu_underscores(name),
        "aligned"
            | "packed"
            | "section"
            | "weak"
            | "alias"
            | "cleanup"
            | "constructor"
            | "destructor"
            | "noreturn"
            | "format"
            | "format_arg"
            | "visibility"
            | "unused"
            | "used"
            | "deprecated"
            | "unavailable"
            | "always_inline"
            | "noinline"
            | "inline"
            | "gnu_inline"
            | "artificial"
            | "pure"
            | "const"
            | "malloc"
            | "cold"
            | "hot"
            | "warn_unused_result"
            | "nonnull"
            | "returns_nonnull"
            | "transparent_union"
            | "may_alias"
            | "mode"
            | "fallthrough"
            | "counted_by"
            | "leaf"
            | "nothrow"
            | "access"
            | "alloc_size"
            | "sentinel"
            | "vector_size"
            | "weakref"
            | "assume_aligned"
            | "error"
            | "warning"
    )
}

/// Returns the C23 standard version date for `__has_c_attribute(...)`, or `0` if unsupported.
pub fn is_known_c_attribute(name: &str) -> u64 {
    match strip_gnu_underscores(name) {
        "deprecated" | "fallthrough" | "maybe_unused" | "nodiscard" | "noreturn"
        | "unsequenced" | "reproducible" => 202311,
        _ => 0,
    }
}

/// Checks `__has_feature(...)` / `__has_extension(...)`.
pub fn is_known_feature(name: &str) -> bool {
    matches!(
        name,
        "c_atomic"
            | "c_alignas"
            | "c_alignof"
            | "c_generic_selections"
            | "c_static_assert"
            | "c_thread_local"
            | "c_attributes"
            | "c_binary_literals"
    )
}

/// Utility helper used by `lex_pp_tokens` callers when lexing a header once for caching.
pub fn lex_header_once(path: &str, src: &str) -> Arc<crate::preproc::lexer::LexedHeader> {
    let file: Arc<str> = Arc::from(normalize_path(path));
    let mut diag = DiagnosticBag::default();
    let tokens = lex_pp_tokens(&file, src, &mut diag);
    let diagnostics = diag.items().to_vec();
    let (has_pragma_once, include_guard) = crate::preproc::lexer::detect_header_guards(&tokens);
    Arc::new(crate::preproc::lexer::LexedHeader {
        file,
        tokens,
        diagnostics,
        has_pragma_once,
        include_guard,
    })
}

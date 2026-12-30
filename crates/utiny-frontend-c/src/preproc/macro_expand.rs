//! Prosser hide-set macro table and token-stream expander (`ISO C11 §6.10.3`).
//!
//! Handles object-like and function-like macros, ISO/GNU variadic macros,
//! argument prescan, `#` stringification (including GNU named variadics),
//! `##` token pasting with placemarkers and GNU `, ## __VA_ARGS__` comma
//! elision, C23 `__VA_OPT__(...)`, dynamic macros (`__LINE__`, `__FILE__`,
//! `__COUNTER__`, ...), `_Pragma("...")`, and full `expansion_from` provenance
//! stamped onto both macro body tokens and substituted normal argument tokens.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::hash::FxBuildHasher;
use utiny_frontend_kit::diag::syntax_error;

use crate::preproc::lexer::{
    PpLocation, PpToken, PpTokenKind, intern_small_num, intern_static_or_alloc, lex_pp_tokens,
    provenance_depth_capped, set_expansion_from, set_expansion_from_arc, set_expansion_from_cached,
};

/// Kind of macro definition.
#[derive(Debug, Clone)]
pub enum MacroKind {
    Object,
    Function {
        params: Vec<Arc<str>>,
        variadic: bool,
        variadic_name: Option<Arc<str>>,
    },
}

/// Stored macro definition.
#[derive(Debug, Clone)]
pub struct MacroDef {
    pub name: Arc<str>,
    pub kind: MacroKind,
    pub body: Vec<PpToken>,
    pub body_loc_arc: Option<Arc<PpLocation>>,
    pub def_loc: PpLocation,
    pub is_builtin: bool,
}

type MacroEntry = (MacroDef, Arc<Vec<Arc<str>>>);

/// Internal lookup-only table of active macro definitions (never iterated).
#[derive(Debug, Clone, Default)]
pub struct MacroTable {
    defs: HashMap<Arc<str>, MacroEntry, FxBuildHasher>,
}

impl MacroTable {
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn get(&self, name: &str) -> Option<&MacroDef> {
        self.defs.get(name).map(|(def, _)| def)
    }

    #[inline]
    pub(crate) fn get_entry(&self, name: &str) -> Option<(&MacroDef, &Arc<Vec<Arc<str>>>)> {
        self.defs.get(name).map(|(def, hide)| (def, hide))
    }

    #[inline]
    pub fn is_defined(&self, name: &str) -> bool {
        self.defs.contains_key(name) || is_dynamic_macro(name)
    }

    pub fn define(&mut self, mut def: MacroDef) {
        if def.body_loc_arc.is_none()
            && matches!(def.kind, MacroKind::Object)
            && def.body.len() == 1
            && !def.body[0].placemarker
        {
            def.body_loc_arc = Some(Arc::new(def.body[0].loc.clone()));
        }
        let key = Arc::clone(&def.name);
        let single_hide = Arc::new(vec![Arc::clone(&def.name)]);
        self.defs.insert(key, (def, single_hide));
    }

    pub fn undef(&mut self, name: &str) {
        self.defs.remove(name);
    }

    pub fn define_builtin_object(&mut self, name: &str, value: &str) {
        let builtin_file: Arc<str> = Arc::from("<built-in>");
        let mut diag = DiagnosticBag::default();
        let mut body = lex_pp_tokens(&builtin_file, value, &mut diag);
        let def_loc = PpLocation {
            file: Arc::clone(&builtin_file),
            line: 1,
            col: 1,
            byte_start: 0,
            byte_end: 0,
            expansion_from: None,
        };
        for tok in &mut body {
            tok.loc = def_loc.clone();
            tok.at_bol = false;
        }
        self.define(MacroDef {
            name: Arc::from(name),
            kind: MacroKind::Object,
            body,
            body_loc_arc: None,
            def_loc,
            is_builtin: true,
        });
    }

    /// Parses a CLI `-D` entry (`NAME`, `NAME=VALUE`, or `FUNC(a,b)=VALUE`).
    pub fn define_from_cli(&mut self, name_spec: &str, value_opt: Option<&str>) {
        let spec = name_spec.trim();
        if spec.is_empty() {
            return;
        }
        let val_str = value_opt.unwrap_or("1");
        let cmd_file: Arc<str> = Arc::from("<command-line>");
        let def_loc = PpLocation {
            file: Arc::clone(&cmd_file),
            line: 1,
            col: 1,
            byte_start: 0,
            byte_end: 0,
            expansion_from: None,
        };
        let mut diag = DiagnosticBag::default();
        let mut body = lex_pp_tokens(&cmd_file, val_str, &mut diag);
        for tok in &mut body {
            tok.at_bol = false;
        }
        if let Some(lp) = spec.find('(') {
            if let Some(rp) = spec[lp + 1..].find(')') {
                let mname = spec[..lp].trim();
                let raw_params = &spec[lp + 1..lp + 1 + rp];
                let (params, variadic, variadic_name) = parse_cli_params(raw_params);
                self.define(MacroDef {
                    name: Arc::from(mname),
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
        self.define(MacroDef {
            name: Arc::from(spec),
            kind: MacroKind::Object,
            body,
            body_loc_arc: None,
            def_loc,
            is_builtin: false,
        });
    }
}

fn parse_cli_params(raw: &str) -> (Vec<Arc<str>>, bool, Option<Arc<str>>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (Vec::new(), false, None);
    }
    let mut params = Vec::new();
    let mut variadic = false;
    let mut variadic_name = None;
    for part in trimmed.split(',') {
        let p = part.trim();
        if p == "..." {
            variadic = true;
        } else if let Some(prefix) = p.strip_suffix("...") {
            variadic = true;
            if !prefix.trim().is_empty() {
                variadic_name = Some(Arc::from(prefix.trim()));
            }
        } else if !p.is_empty() {
            params.push(Arc::from(p));
        }
    }
    (params, variadic, variadic_name)
}

pub(super) fn is_dynamic_macro(name: &str) -> bool {
    name.starts_with("__")
        && matches!(
            name,
            "__LINE__"
                | "__FILE__"
                | "__COUNTER__"
                | "__INCLUDE_LEVEL__"
                | "__BASE_FILE__"
                | "__DATE__"
                | "__TIME__"
        )
}

/// Shared step/token budget across recursive macro expansion calls in one flush.
#[derive(Debug, Default)]
pub struct ExpandBudget {
    pub steps: usize,
    pub tokens: usize,
    pub tripped: bool,
}

/// Mutable state shared across macro expansion calls during preprocessing.
pub struct ExpandState<'a> {
    pub macros: &'a MacroTable,
    pub counter: &'a mut u64,
    pub include_level: usize,
    pub base_file: &'a str,
    pub virtual_file: Option<&'a str>,
    pub line_offset: i64,
    pub diagnostics: &'a mut DiagnosticBag,
    pub pragmas: &'a mut Vec<(usize, String, PpLocation)>,
    pub depth: usize,
    pub budget: ExpandBudget,
}

const MAX_EXPAND_DEPTH: usize = 256;
const MAX_EXPAND_STEPS: usize = 200_000;
const MAX_EXPAND_TOKENS: usize = 524_288;

fn get_call_loc_arc<'c>(
    slot: &'c mut Option<(Arc<PpLocation>, bool)>,
    call_loc: &PpLocation,
) -> &'c (Arc<PpLocation>, bool) {
    slot.get_or_insert_with(|| {
        (
            Arc::new(call_loc.clone()),
            provenance_depth_capped(call_loc),
        )
    })
}

impl<'a> ExpandState<'a> {
    fn trip_expand_limit(&mut self, msg: String, loc: &PpLocation) {
        if !self.budget.tripped {
            self.budget.tripped = true;
            self.diagnostics.push_boxed(syntax_error(
                "E-C-PREPROC",
                msg,
                loc.to_source_span(),
                "simplify recursive or explosive macro expansions",
            ));
        }
    }

    fn check_token_budget(
        &mut self,
        add_tokens: usize,
        live_tokens: usize,
        name: &str,
        loc: &PpLocation,
    ) -> bool {
        let next_total = self.budget.tokens.saturating_add(add_tokens);
        if next_total > MAX_EXPAND_TOKENS
            || live_tokens.saturating_add(add_tokens) > MAX_EXPAND_TOKENS
        {
            self.trip_expand_limit(
                format!("macro expansion token limit ({MAX_EXPAND_TOKENS}) exceeded at `{name}`"),
                loc,
            );
            return false;
        }
        self.budget.tokens = next_total;
        true
    }

    /// Expands all macros in `tokens`, leaving non-macro tokens and hide-set protected tokens intact.
    pub fn expand_tokens(&mut self, tokens: Vec<PpToken>) -> Vec<PpToken> {
        let mut out = Vec::with_capacity(tokens.len());
        self.expand_tokens_into(tokens, &mut out, 0);
        out
    }

    /// Expands `tokens` directly into `out`, recording `_Pragma` token positions starting from `pragma_base`.
    pub fn expand_tokens_into(
        &mut self,
        tokens: Vec<PpToken>,
        out: &mut Vec<PpToken>,
        pragma_base: usize,
    ) {
        out.reserve(tokens.len());
        let mut pending = tokens;
        pending.reverse();
        self.expand_pending(&mut pending, out, pragma_base, false);
    }

    /// Expands macros for `#if` / `#elif`, keeping any `defined(NAME)` / `defined NAME`
    /// produced by macro expansion intact so `NAME` is not expanded before `defined` runs.
    pub fn expand_if_tokens(&mut self, tokens: Vec<PpToken>) -> Vec<PpToken> {
        let mut out = Vec::with_capacity(tokens.len());
        let mut pending = tokens;
        pending.reverse();
        self.expand_pending(&mut pending, &mut out, 0, true);
        out
    }

    pub(super) fn expand_pending(
        &mut self,
        pending: &mut Vec<PpToken>,
        out: &mut Vec<PpToken>,
        pragma_base: usize,
        preserve_defined: bool,
    ) {
        let base_out = out.len();
        let macros: &'a MacroTable = self.macros;
        while let Some(tok) = pending.pop() {
            if self.budget.tripped {
                break;
            }
            if tok.placemarker {
                continue;
            }
            if preserve_defined && tok.kind == PpTokenKind::Ident && tok.text.as_ref() == "defined"
            {
                let len = pending.len();
                if len >= 3
                    && pending[len - 1].is_punct("(")
                    && pending[len - 2].kind == PpTokenKind::Ident
                    && pending[len - 3].is_punct(")")
                {
                    let lp = pending.pop().expect("(");
                    let id = pending.pop().expect("ident");
                    let rp = pending.pop().expect(")");
                    out.push(tok);
                    out.push(lp);
                    out.push(id);
                    out.push(rp);
                    continue;
                }
                if len >= 1 && pending[len - 1].kind == PpTokenKind::Ident {
                    let id = pending.pop().expect("ident");
                    out.push(tok);
                    out.push(id);
                    continue;
                }
            }
            if tok.kind == PpTokenKind::Ident {
                let text_ref = tok.text.as_ref();
                if text_ref.as_bytes().first() == Some(&b'_') && text_ref == "_Pragma" {
                    if let Some((pragma_text, consumed)) = self.try_consume_pragma_op(pending, &tok)
                    {
                        let new_len = pending.len().saturating_sub(consumed);
                        pending.truncate(new_len);
                        if self.budget.tripped {
                            break;
                        }
                        self.pragmas.push((
                            pragma_base + (out.len() - base_out),
                            pragma_text,
                            tok.loc,
                        ));
                        continue;
                    }
                }
                if !tok.has_hide(text_ref) {
                    if text_ref.starts_with("__") {
                        if let Some(dyn_tok) = self.expand_dynamic(&tok) {
                            out.push(dyn_tok);
                            continue;
                        }
                    }
                    if let Some((def, single_hide)) = macros.get_entry(text_ref) {
                        if matches!(def.kind, MacroKind::Object) {
                            if def.body.is_empty() && self.depth < MAX_EXPAND_DEPTH {
                                if self.budget.steps >= MAX_EXPAND_STEPS {
                                    self.trip_expand_limit(
                                        format!(
                                            "macro expansion step limit ({MAX_EXPAND_STEPS}) exceeded at `{}`",
                                            def.name
                                        ),
                                        &tok.loc,
                                    );
                                    break;
                                }
                                self.budget.steps += 1;
                                continue;
                            } else if def.body.len() == 1
                                && !def.body[0].placemarker
                                && self.depth < MAX_EXPAND_DEPTH
                            {
                                if self.budget.steps >= MAX_EXPAND_STEPS {
                                    self.trip_expand_limit(
                                        format!(
                                            "macro expansion step limit ({MAX_EXPAND_STEPS}) exceeded at `{}`",
                                            def.name
                                        ),
                                        &tok.loc,
                                    );
                                    break;
                                }
                                let live = pending.len().saturating_add(out.len() - base_out);
                                if !self.check_token_budget(1, live, &def.name, &tok.loc) {
                                    break;
                                }
                                let b = &def.body[0];
                                let mut loc = tok.loc.clone();
                                if let Some(ref barc) = def.body_loc_arc {
                                    set_expansion_from_arc(&mut loc, barc);
                                } else {
                                    set_expansion_from(&mut loc, &b.loc);
                                }
                                let mut c = PpToken {
                                    kind: b.kind,
                                    text: Arc::clone(&b.text),
                                    loc,
                                    leading_space: tok.leading_space,
                                    at_bol: tok.at_bol,
                                    hide_set: b.hide_set.clone(),
                                    placemarker: false,
                                };
                                match tok.hide_set.as_ref() {
                                    None => c.union_hide_arc(single_hide),
                                    Some(existing) => {
                                        c.union_hide_arc(existing);
                                        c.add_hide(Arc::clone(&def.name));
                                    }
                                }
                                self.budget.steps += 1;
                                pending.push(c);
                                continue;
                            }
                        }
                        let will_invoke = matches!(def.kind, MacroKind::Object)
                            || pending.last().is_some_and(|t| t.is_punct("("));
                        if will_invoke {
                            if self.budget.steps >= MAX_EXPAND_STEPS {
                                self.trip_expand_limit(
                                    format!(
                                        "macro expansion step limit ({MAX_EXPAND_STEPS}) exceeded at `{}`",
                                        def.name
                                    ),
                                    &tok.loc,
                                );
                                break;
                            }
                            self.budget.steps += 1;
                        }
                        if let Some((expanded, consumed)) = self.try_expand_macro(
                            def,
                            single_hide,
                            &tok,
                            pending,
                            pragma_base + (out.len() - base_out),
                        ) {
                            if self.budget.tripped {
                                break;
                            }
                            let new_len = pending.len().saturating_sub(consumed);
                            let live = new_len.saturating_add(out.len() - base_out);
                            if !expanded.is_empty()
                                && !self.check_token_budget(
                                    expanded.len(),
                                    live,
                                    &def.name,
                                    &tok.loc,
                                )
                            {
                                break;
                            }
                            pending.truncate(new_len);
                            if !expanded.is_empty() {
                                pending.extend(expanded.into_iter().rev());
                            }
                            continue;
                        }
                        if self.budget.tripped {
                            break;
                        }
                    }
                }
            }
            out.push(tok);
        }
    }

    fn expand_dynamic(&mut self, tok: &PpToken) -> Option<PpToken> {
        let (kind, text) = match tok.text.as_ref() {
            "__LINE__" => {
                let eff = (tok.loc.line as i64 + self.line_offset).max(1) as u64;
                (PpTokenKind::Number, intern_small_num(eff))
            }
            "__FILE__" => {
                let name = self.virtual_file.unwrap_or(tok.loc.file.as_ref());
                (PpTokenKind::StringLit, Arc::from(quote_c_string(name)))
            }
            "__BASE_FILE__" => (
                PpTokenKind::StringLit,
                Arc::from(quote_c_string(self.base_file)),
            ),
            "__INCLUDE_LEVEL__" => (
                PpTokenKind::Number,
                intern_small_num(self.include_level as u64),
            ),
            "__COUNTER__" => {
                let v = *self.counter;
                *self.counter += 1;
                (PpTokenKind::Number, intern_small_num(v))
            }
            "__DATE__" => (
                PpTokenKind::StringLit,
                intern_static_or_alloc("\"Jan  1 2026\""),
            ),
            "__TIME__" => (
                PpTokenKind::StringLit,
                intern_static_or_alloc("\"00:00:00\""),
            ),
            _ => return None,
        };
        Some(PpToken {
            kind,
            text,
            loc: tok.loc.clone(),
            leading_space: tok.leading_space,
            at_bol: tok.at_bol,
            hide_set: tok.hide_set.clone(),
            placemarker: false,
        })
    }

    fn try_consume_pragma_op(
        &mut self,
        pending: &[PpToken],
        op_tok: &PpToken,
    ) -> Option<(String, usize)> {
        if !pending.last().is_some_and(|t| t.is_punct("(")) {
            return None;
        }
        let Some((args, consumed)) = parse_macro_args_rev(pending) else {
            self.diagnostics.push_boxed(syntax_error(
                "E-C-PREPROC",
                "unterminated `_Pragma(...)` operator",
                op_tok.loc.to_source_span(),
                "add a closing `)` to `_Pragma(\"...\")`",
            ));
            return None;
        };
        let mut raw_inner = Vec::new();
        for (ai, grp) in args.into_iter().enumerate() {
            if ai > 0 {
                raw_inner.push(PpToken {
                    kind: PpTokenKind::Punct,
                    text: intern_static_or_alloc(","),
                    loc: op_tok.loc.clone(),
                    leading_space: false,
                    at_bol: false,
                    hide_set: None,
                    placemarker: false,
                });
            }
            raw_inner.extend(grp);
        }
        let expanded: Vec<PpToken> = self
            .expand_tokens(raw_inner)
            .into_iter()
            .filter(|t| !t.placemarker)
            .collect();
        if self.budget.tripped {
            return Some((String::new(), consumed));
        }
        if expanded.len() == 1 && expanded[0].kind == PpTokenKind::StringLit {
            let destringized = destringize_c_string(&expanded[0].text);
            Some((destringized, consumed))
        } else {
            self.diagnostics.push_boxed(syntax_error(
                "E-C-PREPROC",
                "`_Pragma` takes a single string literal",
                op_tok.loc.to_source_span(),
                "pass a string literal (or macro expanding to one) to `_Pragma(...)`",
            ));
            Some((String::new(), consumed))
        }
    }

    fn try_expand_macro(
        &mut self,
        def: &MacroDef,
        single_hide: &Arc<Vec<Arc<str>>>,
        call_tok: &PpToken,
        pending: &[PpToken],
        pragma_base: usize,
    ) -> Option<(Vec<PpToken>, usize)> {
        if self.depth >= MAX_EXPAND_DEPTH {
            self.trip_expand_limit(
                format!("macro expansion depth limit exceeded at `{}`", def.name),
                &call_tok.loc,
            );
            return None;
        }
        match &def.kind {
            MacroKind::Object => {
                if def.body.is_empty() {
                    return Some((Vec::new(), 0));
                }
                let hide = match call_tok.hide_set.as_ref() {
                    Some(existing) if existing.iter().any(|h| h.as_ref() == def.name.as_ref()) => {
                        Arc::clone(existing)
                    }
                    Some(existing) => {
                        let mut v = Vec::with_capacity(existing.len() + 1);
                        v.extend(existing.iter().cloned());
                        v.push(Arc::clone(&def.name));
                        Arc::new(v)
                    }
                    None => Arc::clone(single_hide),
                };
                self.depth += 1;
                let mut body = self.instantiate_body(
                    def,
                    &[],
                    &[],
                    None,
                    false,
                    &hide,
                    &call_tok.loc,
                    call_tok.leading_space,
                    call_tok.at_bol,
                    pragma_base,
                );
                self.depth -= 1;
                if let Some(first) = body.first_mut() {
                    first.leading_space = call_tok.leading_space;
                    first.at_bol = call_tok.at_bol;
                }
                Some((body, 0))
            }
            MacroKind::Function {
                params,
                variadic,
                variadic_name,
            } => {
                if !pending.last().is_some_and(|t| t.is_punct("(")) {
                    return None;
                }
                let Some((raw_args, consumed)) = parse_macro_args_rev(pending) else {
                    self.diagnostics.push_boxed(syntax_error(
                        "E-C-PREPROC",
                        format!("unterminated argument list invoking macro `{}`", def.name),
                        call_tok.loc.to_source_span(),
                        "add the closing `)` for the macro invocation",
                    ));
                    return None;
                };
                // Special case: 0 named params called as `F()` yields 0 args (not 1 empty arg).
                let adjusted_args = if params.is_empty()
                    && !*variadic
                    && raw_args.len() == 1
                    && raw_args[0].is_empty()
                {
                    Vec::new()
                } else {
                    raw_args
                };

                if *variadic {
                    if adjusted_args.len() < params.len() {
                        self.diagnostics.push_boxed(syntax_error(
                            "E-C-PREPROC",
                            format!(
                                "too few arguments to variadic macro `{}` (expected at least {}, got {})",
                                def.name,
                                params.len(),
                                adjusted_args.len()
                            ),
                            call_tok.loc.to_source_span(),
                            "provide all required macro arguments",
                        ));
                        return Some((Vec::new(), consumed));
                    }
                } else if adjusted_args.len() != params.len() {
                    self.diagnostics.push_boxed(syntax_error(
                        "E-C-PREPROC",
                        format!(
                            "wrong number of arguments to macro `{}` (expected {}, got {})",
                            def.name,
                            params.len(),
                            adjusted_args.len()
                        ),
                        call_tok.loc.to_source_span(),
                        "match the macro parameter count",
                    ));
                    return Some((Vec::new(), consumed));
                }

                if def.body.is_empty() {
                    return Some((Vec::new(), consumed));
                }

                let close_tok = &pending[pending.len() - consumed];
                // Compute Prosser hide-set intersection + macro name.
                let call_hs = call_tok.hide_slice();
                let close_hs = close_tok.hide_slice();
                let hide = if call_hs.is_empty() || close_hs.is_empty() {
                    Arc::clone(single_hide)
                } else {
                    let mut v: Vec<Arc<str>> = call_hs
                        .iter()
                        .filter(|h| close_hs.iter().any(|ch| ch.as_ref() == h.as_ref()))
                        .cloned()
                        .collect();
                    if !v.iter().any(|h| h.as_ref() == def.name.as_ref()) {
                        v.push(Arc::clone(&def.name));
                    }
                    Arc::new(v)
                };

                let (fixed_args, va_args) = if *variadic {
                    let split = params.len();
                    let fixed = adjusted_args[..split].to_vec();
                    let mut va = Vec::new();
                    for (vi, group) in adjusted_args[split..].iter().enumerate() {
                        if vi > 0 {
                            va.push(PpToken {
                                kind: PpTokenKind::Punct,
                                text: intern_static_or_alloc(","),
                                loc: call_tok.loc.clone(),
                                leading_space: false,
                                at_bol: false,
                                hide_set: None,
                                placemarker: false,
                            });
                        }
                        va.extend(group.iter().cloned());
                    }
                    let has_va_comma = adjusted_args.len() > split
                        && !(adjusted_args.len() == split + 1 && adjusted_args[split].is_empty());
                    (fixed, Some((va, has_va_comma)))
                } else {
                    (adjusted_args, None)
                };

                self.depth += 1;
                let (va_slice, has_va) = match &va_args {
                    Some((v, non_empty)) => (Some(v.as_slice()), *non_empty),
                    None => (None, false),
                };
                let mut body = self.instantiate_body(
                    def,
                    params,
                    &fixed_args,
                    va_slice,
                    has_va,
                    &hide,
                    &call_tok.loc,
                    call_tok.leading_space,
                    call_tok.at_bol,
                    pragma_base,
                );
                let _ = variadic_name;
                self.depth -= 1;
                if let Some(first) = body.first_mut() {
                    first.leading_space = call_tok.leading_space;
                    first.at_bol = call_tok.at_bol;
                }
                Some((body, consumed))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn instantiate_body(
        &mut self,
        def: &MacroDef,
        params: &[Arc<str>],
        fixed_args: &[Vec<PpToken>],
        va_args: Option<&[PpToken]>,
        has_va: bool,
        hide: &Arc<Vec<Arc<str>>>,
        call_loc: &PpLocation,
        first_space: bool,
        first_bol: bool,
        pragma_base: usize,
    ) -> Vec<PpToken> {
        let is_variadic = matches!(def.kind, MacroKind::Function { variadic: true, .. });
        let param_index = |name: &str| -> Option<ParamSlot> {
            if let Some(p) = params.iter().position(|x| x.as_ref() == name) {
                return Some(ParamSlot::Fixed(p));
            }
            if let MacroKind::Function {
                variadic: true,
                variadic_name,
                ..
            } = &def.kind
            {
                if name == "__VA_ARGS__" || variadic_name.as_deref().is_some_and(|vn| vn == name) {
                    return Some(ParamSlot::Variadic);
                }
            }
            None
        };

        let raw_arg_for = |slot: ParamSlot| -> &[PpToken] {
            match slot {
                ParamSlot::Fixed(i) => fixed_args.get(i).map_or(&[], Vec::as_slice),
                ParamSlot::Variadic => va_args.unwrap_or(&[]),
            }
        };

        // Pre-expand each argument lazily only when needed for normal substitution.
        let mut expanded_fixed: Vec<Option<Vec<PpToken>>> = vec![None; fixed_args.len()];
        let mut expanded_va: Option<Vec<PpToken>> = None;
        let mut call_loc_arc: Option<(Arc<PpLocation>, bool)> = None;
        let mut arg_outer_arc: Option<Arc<PpLocation>> = None;
        let mut arg_chain_cache: Vec<(Arc<PpLocation>, Arc<PpLocation>)> = Vec::new();
        let mut cached_def_origin: Option<Option<Arc<PpLocation>>> = None;

        // C23 `__VA_OPT__(...)` only runs for variadic function-like macros and checks
        // emptiness on the expanded `__VA_ARGS__` (ISO C23 §6.10.3.1).
        let body_tokens: Cow<'_, [PpToken]> =
            if is_variadic && def.body.iter().any(|t| t.is_ident("__VA_OPT__")) {
                let va_opt_non_empty = if has_va {
                    let raw = va_args.unwrap_or(&[]).to_vec();
                    let mut exp = Vec::with_capacity(raw.len());
                    let mut p = raw;
                    p.reverse();
                    self.expand_pending(&mut p, &mut exp, pragma_base, false);
                    let non_empty = exp.iter().any(|t| !t.placemarker);
                    expanded_va = Some(exp);
                    non_empty
                } else {
                    false
                };
                Cow::Owned(expand_va_opt(&def.body, va_opt_non_empty, call_loc))
            } else {
                Cow::Borrowed(def.body.as_slice())
            };

        let mut out: Vec<PpToken> = Vec::with_capacity(body_tokens.len());
        let mut i = 0usize;
        while i < body_tokens.len() {
            if self.budget.tripped {
                break;
            }
            let tok = &body_tokens[i];

            // Handle `#param` stringification.
            if tok.is_punct("#") {
                if let Some(next) = body_tokens.get(i + 1) {
                    if next.kind == PpTokenKind::Ident {
                        if let Some(slot) = param_index(&next.text) {
                            let s = stringify_tokens(raw_arg_for(slot));
                            let mut st = PpToken {
                                kind: PpTokenKind::StringLit,
                                text: Arc::from(s),
                                loc: call_loc.clone(),
                                leading_space: tok.leading_space,
                                at_bol: false,
                                hide_set: Some(Arc::clone(hide)),
                                placemarker: false,
                            };
                            set_expansion_from(&mut st.loc, &def.def_loc);
                            out.push(st);
                            i += 2;
                            continue;
                        }
                    }
                }
            }

            // Handle `##` token pasting (including GNU `, ## __VA_ARGS__` comma elision).
            if tok.is_punct("##") {
                let Some(rhs_tok) = body_tokens.get(i + 1) else {
                    i += 1;
                    continue;
                };
                // Check GNU comma elision: `, ## __VA_ARGS__` or `, ## named_va` when empty.
                let rhs_slot = (rhs_tok.kind == PpTokenKind::Ident)
                    .then(|| param_index(&rhs_tok.text))
                    .flatten();
                if out.last().is_some_and(|l| l.is_punct(","))
                    && rhs_slot == Some(ParamSlot::Variadic)
                    && !has_va
                {
                    let _ = out.pop();
                    i += 2;
                    continue;
                }
                let lhs_tokens = if let Some(last) = out.pop() {
                    vec![last]
                } else {
                    Vec::new()
                };
                let rhs_tokens: Vec<PpToken> = if rhs_tok.placemarker {
                    vec![rhs_tok.clone()]
                } else if let Some(slot) = rhs_slot {
                    let raw = raw_arg_for(slot);
                    if raw.is_empty() {
                        vec![PpToken::new_placemarker(call_loc.clone())]
                    } else {
                        let (carc, capped) = get_call_loc_arc(&mut call_loc_arc, call_loc);
                        raw.iter()
                            .enumerate()
                            .map(|(ri, t)| {
                                let mut c = t.clone();
                                if ri == 0 && out.last().is_some_and(|l| l.is_punct(",")) {
                                    c.leading_space = true;
                                }
                                set_expansion_from_cached(
                                    &mut c.loc,
                                    carc,
                                    *capped,
                                    &mut arg_outer_arc,
                                    &mut arg_chain_cache,
                                );
                                c
                            })
                            .collect()
                    }
                } else {
                    let mut c = rhs_tok.clone();
                    c.union_hide_arc(hide);
                    let (carc, capped) = get_call_loc_arc(&mut call_loc_arc, call_loc);
                    set_expansion_from_cached(
                        &mut c.loc,
                        carc,
                        *capped,
                        &mut arg_outer_arc,
                        &mut arg_chain_cache,
                    );
                    vec![c]
                };
                let pasted = paste_token_lists(lhs_tokens, rhs_tokens, call_loc);
                out.extend(pasted);
                i += 2;
                continue;
            }

            // Look ahead: if next token is `##`, substitute raw parameter (or placemarker).
            let followed_by_paste = body_tokens.get(i + 1).is_some_and(|n| n.is_punct("##"));
            if tok.kind == PpTokenKind::Ident {
                if let Some(slot) = param_index(&tok.text) {
                    if followed_by_paste {
                        let raw = raw_arg_for(slot);
                        if raw.is_empty() {
                            out.push(PpToken::new_placemarker(call_loc.clone()));
                        } else {
                            let (carc, capped) = get_call_loc_arc(&mut call_loc_arc, call_loc);
                            for (ri, rt) in raw.iter().enumerate() {
                                let mut c = rt.clone();
                                if ri == 0 {
                                    c.leading_space = tok.leading_space;
                                }
                                set_expansion_from_cached(
                                    &mut c.loc,
                                    carc,
                                    *capped,
                                    &mut arg_outer_arc,
                                    &mut arg_chain_cache,
                                );
                                out.push(c);
                            }
                        }
                    } else {
                        let exp = match slot {
                            ParamSlot::Fixed(fi) => {
                                if expanded_fixed[fi].is_none() {
                                    let raw = raw_arg_for(slot).to_vec();
                                    let mut ev = Vec::with_capacity(raw.len());
                                    let mut p = raw;
                                    p.reverse();
                                    self.expand_pending(
                                        &mut p,
                                        &mut ev,
                                        pragma_base + out.len(),
                                        false,
                                    );
                                    expanded_fixed[fi] = Some(ev);
                                }
                                expanded_fixed[fi].as_deref().unwrap_or(&[])
                            }
                            ParamSlot::Variadic => {
                                if expanded_va.is_none() {
                                    let raw = raw_arg_for(slot).to_vec();
                                    let mut ev = Vec::with_capacity(raw.len());
                                    let mut p = raw;
                                    p.reverse();
                                    self.expand_pending(
                                        &mut p,
                                        &mut ev,
                                        pragma_base + out.len(),
                                        false,
                                    );
                                    expanded_va = Some(ev);
                                }
                                expanded_va.as_deref().unwrap_or(&[])
                            }
                        };
                        if self.budget.tripped {
                            break;
                        }
                        if !self.check_token_budget(exp.len(), out.len(), &def.name, call_loc) {
                            break;
                        }
                        let (carc, capped) = get_call_loc_arc(&mut call_loc_arc, call_loc);
                        for (ei, et) in exp.iter().enumerate() {
                            let mut c = et.clone();
                            if ei == 0 {
                                c.leading_space = tok.leading_space;
                            }
                            c.union_hide_arc(hide);
                            // Provenance rule: stamp expansion_from onto substituted normal argument tokens too.
                            set_expansion_from_cached(
                                &mut c.loc,
                                carc,
                                *capped,
                                &mut arg_outer_arc,
                                &mut arg_chain_cache,
                            );
                            out.push(c);
                        }
                    }
                    i += 1;
                    continue;
                }
            }

            if tok.placemarker {
                out.push(tok.clone());
                i += 1;
                continue;
            }

            let loc = if tok.loc.expansion_from.is_none()
                && tok.loc.line == def.def_loc.line
                && Arc::ptr_eq(&tok.loc.file, &def.def_loc.file)
            {
                let exp = cached_def_origin.get_or_insert_with(|| {
                    let mut tmp = call_loc.clone();
                    set_expansion_from(&mut tmp, &def.def_loc);
                    tmp.expansion_from
                });
                PpLocation {
                    file: Arc::clone(&call_loc.file),
                    line: call_loc.line,
                    col: call_loc.col,
                    byte_start: call_loc.byte_start,
                    byte_end: call_loc.byte_end,
                    expansion_from: exp.clone(),
                }
            } else {
                let mut l = call_loc.clone();
                set_expansion_from(&mut l, &tok.loc);
                l
            };
            let mut c = PpToken {
                kind: tok.kind,
                text: Arc::clone(&tok.text),
                loc,
                leading_space: tok.leading_space,
                at_bol: tok.at_bol,
                hide_set: tok.hide_set.clone(),
                placemarker: tok.placemarker,
            };
            c.union_hide_arc(hide);
            out.push(c);
            i += 1;
        }

        // Remove surviving placemarkers.
        out.retain(|t| !t.placemarker);

        if let Some(first) = out.first_mut() {
            first.leading_space = first_space;
            first.at_bol = first_bol;
        }
        out
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ParamSlot {
    Fixed(usize),
    Variadic,
}

/// Parses a balanced macro argument list from the back of a reversed token stack.
///
/// Expects `pending.last()` to be `(`. Returns `(args, consumed_count)` where
/// `consumed_count` includes both opening `(` and closing `)`.
fn parse_macro_args_rev(pending: &[PpToken]) -> Option<(Vec<Vec<PpToken>>, usize)> {
    let mut args: Vec<Vec<PpToken>> = vec![Vec::new()];
    let mut depth = 1usize;
    let mut offset = 2usize; // offset=1 is '(' at pending[len - 1]
    while offset <= pending.len() {
        let tok = &pending[pending.len() - offset];
        if tok.is_punct("(") {
            depth += 1;
            args.last_mut().expect("non-empty").push(tok.clone());
        } else if tok.is_punct(")") {
            depth -= 1;
            if depth == 0 {
                return Some((args, offset));
            }
            args.last_mut().expect("non-empty").push(tok.clone());
        } else if tok.is_punct(",") && depth == 1 {
            args.push(Vec::new());
        } else {
            args.last_mut().expect("non-empty").push(tok.clone());
        }
        offset += 1;
    }
    None
}

fn expand_va_opt(body: &[PpToken], has_va: bool, call_loc: &PpLocation) -> Vec<PpToken> {
    let mut out = Vec::with_capacity(body.len());
    let mut i = 0usize;
    while i < body.len() {
        if body[i].is_ident("__VA_OPT__") && body.get(i + 1).is_some_and(|t| t.is_punct("(")) {
            let mut depth = 1usize;
            let mut j = i + 2;
            while j < body.len() && depth > 0 {
                if body[j].is_punct("(") {
                    depth += 1;
                } else if body[j].is_punct(")") {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                j += 1;
            }
            if has_va {
                let inner = &body[i + 2..j];
                if inner.is_empty() {
                    out.push(PpToken::new_placemarker(call_loc.clone()));
                } else {
                    out.extend(inner.iter().cloned());
                }
            } else {
                let prev_is_paste = i > 0 && body[i - 1].is_punct("##");
                let next_is_paste = body.get(j + 1).is_some_and(|t| t.is_punct("##"));
                if prev_is_paste || next_is_paste {
                    out.push(PpToken::new_placemarker(call_loc.clone()));
                }
            }
            i = (j + 1).min(body.len());
            continue;
        }
        out.push(body[i].clone());
        i += 1;
    }
    out
}

fn intersect_hide_sets(lhs: &[Arc<str>], rhs: &[Arc<str>]) -> Option<Arc<Vec<Arc<str>>>> {
    if lhs.is_empty() || rhs.is_empty() {
        return None;
    }
    let v: Vec<Arc<str>> = lhs
        .iter()
        .filter(|h| rhs.iter().any(|rh| rh.as_ref() == h.as_ref()))
        .cloned()
        .collect();
    if v.is_empty() {
        None
    } else {
        Some(Arc::new(v))
    }
}

fn paste_token_lists(
    mut lhs: Vec<PpToken>,
    mut rhs: Vec<PpToken>,
    call_loc: &PpLocation,
) -> Vec<PpToken> {
    if lhs.is_empty() && rhs.is_empty() {
        return vec![PpToken::new_placemarker(call_loc.clone())];
    }
    if lhs.is_empty() {
        return rhs;
    }
    if rhs.is_empty() {
        return lhs;
    }
    let left = lhs.pop().expect("non-empty");
    let right = rhs.remove(0);

    // Placemarker paste rules (ISO C11 §6.10.3.3p2).
    if left.placemarker && right.placemarker {
        lhs.push(PpToken::new_placemarker(call_loc.clone()));
        lhs.extend(rhs);
        return lhs;
    }
    if left.placemarker {
        lhs.push(right);
        lhs.extend(rhs);
        return lhs;
    }
    if right.placemarker {
        lhs.push(left);
        lhs.extend(rhs);
        return lhs;
    }

    // In GNU `, ## __VA_ARGS__`, when __VA_ARGS__ is non-empty, keep the comma and the argument as separate tokens.
    if left.is_punct(",") {
        lhs.push(left);
        lhs.push(right);
        lhs.extend(rhs);
        return lhs;
    }

    let pasted_hide = intersect_hide_sets(left.hide_slice(), right.hide_slice());
    let combined = format!("{}{}", left.text, right.text);
    let file = Arc::clone(&left.loc.file);
    let mut diag = DiagnosticBag::default();
    let mut relexed = lex_pp_tokens(&file, &combined, &mut diag);
    if relexed.is_empty() {
        lhs.push(PpToken::new_placemarker(call_loc.clone()));
    } else {
        for (idx, rt) in relexed.iter_mut().enumerate() {
            rt.loc = call_loc.clone();
            if left.loc != *call_loc {
                set_expansion_from(&mut rt.loc, &left.loc);
            } else if right.loc != *call_loc {
                set_expansion_from(&mut rt.loc, &right.loc);
            }
            rt.leading_space = if idx == 0 { left.leading_space } else { false };
            rt.at_bol = if idx == 0 { left.at_bol } else { false };
            rt.hide_set = pasted_hide.clone();
        }
        lhs.append(&mut relexed);
    }
    lhs.extend(rhs);
    lhs
}

fn stringify_tokens(tokens: &[PpToken]) -> String {
    let mut out = String::from("\"");
    let mut first = true;
    for tok in tokens {
        if tok.placemarker {
            continue;
        }
        if !first && tok.leading_space {
            out.push(' ');
        }
        first = false;
        let quote_escape = matches!(tok.kind, PpTokenKind::StringLit | PpTokenKind::CharLit);
        for ch in tok.text.chars() {
            if quote_escape && (ch == '\\' || ch == '"') {
                out.push('\\');
            }
            out.push(ch);
        }
    }
    out.push('"');
    out
}

pub fn quote_c_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// Destringizes a `_Pragma` string literal per ISO C11 §6.10.9p1 (only `\"` and `\\`).
fn destringize_c_string(s: &str) -> String {
    let inner = s
        .strip_prefix('L')
        .or_else(|| s.strip_prefix("u8"))
        .or_else(|| s.strip_prefix('u'))
        .or_else(|| s.strip_prefix('U'))
        .unwrap_or(s);
    let inner = inner
        .strip_prefix('"')
        .and_then(|x| x.strip_suffix('"'))
        .unwrap_or(inner);
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use utiny_base::diagnostic_bag::DiagnosticBag;

    use crate::preproc::lexer::{PpLocation, PpToken, PpTokenKind, lex_pp_tokens};
    use crate::preproc::macro_expand::{ExpandBudget, ExpandState, MacroTable};

    #[test]
    fn test_v2_w6_6c_02_union_hide_arc_cow_and_expand_into_offset() {
        let mut table = MacroTable::new();
        table.define_builtin_object("M_COW", "1");
        let (_, single_hide) = table.get_entry("M_COW").expect("M_COW entry");
        let single_hide_clone = Arc::clone(single_hide);
        let (_, other_hide) = {
            let mut other_table = MacroTable::new();
            other_table.define_builtin_object("M_OTHER", "2");
            let (_, h) = other_table.get_entry("M_OTHER").expect("M_OTHER entry");
            ((), Arc::clone(h))
        };

        let mut tok = PpToken {
            kind: PpTokenKind::Ident,
            text: Arc::from("x"),
            loc: PpLocation {
                file: Arc::from("t.c"),
                line: 1,
                col: 1,
                byte_start: 0,
                byte_end: 1,
                expansion_from: None,
            },
            leading_space: false,
            at_bol: false,
            hide_set: None,
            placemarker: false,
        };

        // union_hide_arc shares the MacroTable single_hide Arc without cloning.
        tok.union_hide_arc(&single_hide_clone);
        assert!(Arc::ptr_eq(
            tok.hide_set.as_ref().expect("shared hide_set"),
            &single_hide_clone
        ));

        // Self-union is a no-op and preserves pointer identity.
        tok.union_hide_arc(&single_hide_clone);
        assert!(Arc::ptr_eq(
            tok.hide_set.as_ref().expect("still shared"),
            &single_hide_clone
        ));

        // Mutating via union_hide_arc with another Arc must CoW-clone and leave single_hide untouched.
        tok.union_hide_arc(&other_hide);
        assert!(tok.has_hide("M_COW"));
        assert!(tok.has_hide("M_OTHER"));
        assert_eq!(single_hide_clone.len(), 1);
        assert_eq!(single_hide_clone[0].as_ref(), "M_COW");
        assert!(!Arc::ptr_eq(
            tok.hide_set.as_ref().expect("cow hide_set"),
            &single_hide_clone
        ));

        // Direct expand_tokens_into on a non-empty out buffer records exact pragma indices.
        let mut diag = DiagnosticBag::default();
        let mut counter = 0u64;
        let mut pragmas = Vec::new();
        let mut out = lex_pp_tokens(&Arc::from("t.c"), "int pre = 0;", &mut diag);
        let pre_len = out.len();
        let chunk = lex_pp_tokens(
            &Arc::from("t.c"),
            "int mid = 1; _Pragma(\"pack(push, 1)\") int post = 2;",
            &mut diag,
        );
        let mut ex = ExpandState {
            macros: &table,
            counter: &mut counter,
            include_level: 0,
            base_file: "t.c",
            virtual_file: None,
            line_offset: 0,
            diagnostics: &mut diag,
            pragmas: &mut pragmas,
            depth: 0,
            budget: ExpandBudget::default(),
        };
        ex.expand_tokens_into(chunk, &mut out, pre_len);
        assert_eq!(pragmas.len(), 1);
        assert_eq!(pragmas[0].0, pre_len + 5);
        assert_eq!(out[pragmas[0].0].text.as_ref(), "int");
        assert_eq!(out[pragmas[0].0 + 1].text.as_ref(), "post");

        // Passing pragma_base = 0 with non-empty out yields chunk-relative index (2).
        pragmas.clear();
        let chunk2 = lex_pp_tokens(&Arc::from("t.c"), "a b _Pragma(\"once\") c", &mut diag);
        let mut ex2 = ExpandState {
            macros: &table,
            counter: &mut counter,
            include_level: 0,
            base_file: "t.c",
            virtual_file: None,
            line_offset: 0,
            diagnostics: &mut diag,
            pragmas: &mut pragmas,
            depth: 0,
            budget: ExpandBudget::default(),
        };
        ex2.expand_tokens_into(chunk2, &mut out, 0);
        assert_eq!(pragmas.len(), 1);
        assert_eq!(pragmas[0].0, 2);
    }
}

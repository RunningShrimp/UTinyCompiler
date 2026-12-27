//! Prosser hide-set macro table and token-stream expander (`ISO C11 §6.10.3`).
//!
//! Handles object-like and function-like macros, ISO/GNU variadic macros,
//! argument prescan, `#` stringification (including GNU named variadics),
//! `##` token pasting with placemarkers and GNU `, ## __VA_ARGS__` comma
//! elision, C23 `__VA_OPT__(...)`, dynamic macros (`__LINE__`, `__FILE__`,
//! `__COUNTER__`, ...), `_Pragma("...")`, and full `expansion_from` provenance
//! stamped onto both macro body tokens and substituted normal argument tokens.

use std::collections::BTreeMap;
use std::sync::Arc;

use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_frontend_kit::diag::syntax_error;

use crate::preproc::lexer::{PpLocation, PpToken, PpTokenKind, lex_pp_tokens, set_expansion_from};

/// Kind of macro definition.
#[derive(Debug, Clone)]
pub enum MacroKind {
    Object,
    Function {
        params: Vec<String>,
        variadic: bool,
        variadic_name: Option<String>,
    },
}

/// Stored macro definition.
#[derive(Debug, Clone)]
pub struct MacroDef {
    pub name: Arc<str>,
    pub kind: MacroKind,
    pub body: Vec<PpToken>,
    pub def_loc: PpLocation,
    pub is_builtin: bool,
}

/// Deterministic ordered table of active macro definitions.
#[derive(Debug, Clone, Default)]
pub struct MacroTable {
    defs: BTreeMap<String, MacroDef>,
}

impl MacroTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, name: &str) -> Option<&MacroDef> {
        self.defs.get(name)
    }

    pub fn is_defined(&self, name: &str) -> bool {
        self.defs.contains_key(name) || is_dynamic_macro(name)
    }

    pub fn define(&mut self, def: MacroDef) {
        self.defs.insert(def.name.as_ref().to_owned(), def);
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
            def_loc,
            is_builtin: false,
        });
    }
}

fn parse_cli_params(raw: &str) -> (Vec<String>, bool, Option<String>) {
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
                variadic_name = Some(prefix.trim().to_owned());
            }
        } else if !p.is_empty() {
            params.push(p.to_owned());
        }
    }
    (params, variadic, variadic_name)
}

fn is_dynamic_macro(name: &str) -> bool {
    matches!(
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

/// Mutable state shared across macro expansion calls during preprocessing.
pub struct ExpandState<'a> {
    pub macros: &'a MacroTable,
    pub counter: &'a mut u64,
    pub include_level: usize,
    pub base_file: &'a str,
    pub virtual_file: Option<&'a str>,
    pub line_offset: i64,
    pub diagnostics: &'a mut DiagnosticBag,
    pub pragmas: &'a mut Vec<(String, PpLocation)>,
    pub depth: usize,
}

const MAX_EXPAND_DEPTH: usize = 256;

impl<'a> ExpandState<'a> {
    /// Expands all macros in `tokens`, leaving non-macro tokens and hide-set protected tokens intact.
    pub fn expand_tokens(&mut self, tokens: Vec<PpToken>) -> Vec<PpToken> {
        let mut out = Vec::with_capacity(tokens.len());
        let mut stream = tokens;
        let mut i = 0usize;
        while i < stream.len() {
            let tok = stream[i].clone();
            if tok.placemarker {
                i += 1;
                continue;
            }
            if tok.kind == PpTokenKind::Ident && tok.text == "_Pragma" {
                if let Some((pragma_text, next_i)) = self.try_consume_pragma_op(&stream, i) {
                    self.pragmas.push((pragma_text, tok.loc.clone()));
                    i = next_i;
                    continue;
                }
            }
            if tok.kind == PpTokenKind::Ident && !tok.has_hide(&tok.text) {
                if let Some(dyn_tok) = self.expand_dynamic(&tok) {
                    out.push(dyn_tok);
                    i += 1;
                    continue;
                }
                if let Some(def) = self.macros.get(&tok.text).cloned() {
                    if let Some((expanded, consumed)) = self.try_expand_macro(&def, &stream, i) {
                        let tail = stream.split_off(consumed);
                        stream = expanded;
                        stream.extend(tail);
                        i = 0;
                        continue;
                    }
                }
            }
            out.push(tok);
            i += 1;
        }
        out
    }

    fn expand_dynamic(&mut self, tok: &PpToken) -> Option<PpToken> {
        let (kind, text) = match tok.text.as_str() {
            "__LINE__" => {
                let eff = (tok.loc.line as i64 + self.line_offset).max(1);
                (PpTokenKind::Number, eff.to_string())
            }
            "__FILE__" => {
                let name = self.virtual_file.unwrap_or(tok.loc.file.as_ref());
                (PpTokenKind::StringLit, quote_c_string(name))
            }
            "__BASE_FILE__" => (PpTokenKind::StringLit, quote_c_string(self.base_file)),
            "__INCLUDE_LEVEL__" => (PpTokenKind::Number, self.include_level.to_string()),
            "__COUNTER__" => {
                let v = *self.counter;
                *self.counter += 1;
                (PpTokenKind::Number, v.to_string())
            }
            "__DATE__" => (PpTokenKind::StringLit, "\"Jan  1 2026\"".to_owned()),
            "__TIME__" => (PpTokenKind::StringLit, "\"00:00:00\"".to_owned()),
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

    fn try_consume_pragma_op(&mut self, stream: &[PpToken], idx: usize) -> Option<(String, usize)> {
        let lp = stream.get(idx + 1)?;
        if !lp.is_punct("(") {
            return None;
        }
        let str_tok = stream.get(idx + 2)?;
        let rp = stream.get(idx + 3)?;
        if str_tok.kind != PpTokenKind::StringLit || !rp.is_punct(")") {
            return None;
        }
        let destringized = destringize_c_string(&str_tok.text);
        Some((destringized, idx + 4))
    }

    fn try_expand_macro(
        &mut self,
        def: &MacroDef,
        stream: &[PpToken],
        idx: usize,
    ) -> Option<(Vec<PpToken>, usize)> {
        if self.depth >= MAX_EXPAND_DEPTH {
            self.diagnostics.push_boxed(syntax_error(
                "E-C-PREPROC",
                format!("macro expansion depth limit exceeded at `{}`", def.name),
                stream[idx].loc.to_source_span(),
                "simplify deeply nested or cyclic macro expansions",
            ));
            return None;
        }
        let call_tok = &stream[idx];
        match &def.kind {
            MacroKind::Object => {
                let mut hide = call_tok.hide_set.clone();
                if !hide.iter().any(|h| h.as_ref() == def.name.as_ref()) {
                    hide.push(Arc::clone(&def.name));
                }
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
                );
                self.depth -= 1;
                // Preserve leading_space / at_bol on first emitted token.
                if let Some(first) = body.first_mut() {
                    first.leading_space = call_tok.leading_space;
                    first.at_bol = call_tok.at_bol;
                }
                Some((body, idx + 1))
            }
            MacroKind::Function {
                params,
                variadic,
                variadic_name,
            } => {
                // Find opening `(` (must exist after the macro name).
                let lp_idx = idx + 1;
                if !stream.get(lp_idx).is_some_and(|t| t.is_punct("(")) {
                    return None;
                }
                let (raw_args, rp_idx) = parse_macro_args(stream, lp_idx)?;
                let close_tok = &stream[rp_idx];
                // Compute Prosser hide-set intersection + macro name.
                let mut hide: Vec<Arc<str>> = call_tok
                    .hide_set
                    .iter()
                    .filter(|h| {
                        close_tok
                            .hide_set
                            .iter()
                            .any(|ch| ch.as_ref() == h.as_ref())
                    })
                    .cloned()
                    .collect();
                if !hide.iter().any(|h| h.as_ref() == def.name.as_ref()) {
                    hide.push(Arc::clone(&def.name));
                }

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
                        return Some((Vec::new(), rp_idx + 1));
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
                    return Some((Vec::new(), rp_idx + 1));
                }

                let (fixed_args, va_args) = if *variadic {
                    let split = params.len();
                    let fixed = adjusted_args[..split].to_vec();
                    let mut va = Vec::new();
                    for (vi, group) in adjusted_args[split..].iter().enumerate() {
                        if vi > 0 {
                            va.push(PpToken {
                                kind: PpTokenKind::Punct,
                                text: ",".to_owned(),
                                loc: call_tok.loc.clone(),
                                leading_space: false,
                                at_bol: false,
                                hide_set: Vec::new(),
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
                );
                // Avoid unused warning if variadic_name is stored on def.
                let _ = variadic_name;
                self.depth -= 1;
                if let Some(first) = body.first_mut() {
                    first.leading_space = call_tok.leading_space;
                    first.at_bol = call_tok.at_bol;
                }
                Some((body, rp_idx + 1))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn instantiate_body(
        &mut self,
        def: &MacroDef,
        params: &[String],
        fixed_args: &[Vec<PpToken>],
        va_args: Option<&[PpToken]>,
        has_va: bool,
        hide: &[Arc<str>],
        call_loc: &PpLocation,
        first_space: bool,
        first_bol: bool,
    ) -> Vec<PpToken> {
        let param_index = |name: &str| -> Option<ParamSlot> {
            if let Some(p) = params.iter().position(|x| x == name) {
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

        // First expand C23 `__VA_OPT__(...)` segments inside the replacement list.
        let body_tokens = expand_va_opt(&def.body, has_va);

        let mut out: Vec<PpToken> = Vec::with_capacity(body_tokens.len());
        let mut i = 0usize;
        while i < body_tokens.len() {
            let tok = &body_tokens[i];

            // Handle `#param` stringification.
            if tok.is_punct("#") {
                if let Some(next) = body_tokens.get(i + 1) {
                    if next.kind == PpTokenKind::Ident {
                        if let Some(slot) = param_index(&next.text) {
                            let s = stringify_tokens(raw_arg_for(slot));
                            let mut st = PpToken {
                                kind: PpTokenKind::StringLit,
                                text: s,
                                loc: call_loc.clone(),
                                leading_space: tok.leading_space,
                                at_bol: false,
                                hide_set: hide.to_vec(),
                                placemarker: false,
                            };
                            set_expansion_from(&mut st.loc, call_loc);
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
                    if last.placemarker {
                        Vec::new()
                    } else {
                        vec![last]
                    }
                } else {
                    Vec::new()
                };
                let rhs_tokens: Vec<PpToken> = if let Some(slot) = rhs_slot {
                    raw_arg_for(slot)
                        .iter()
                        .enumerate()
                        .map(|(ri, t)| {
                            let mut c = t.clone();
                            if ri == 0 && out.last().is_some_and(|l| l.is_punct(",")) {
                                c.leading_space = true;
                            }
                            c.union_hide(hide);
                            set_expansion_from(&mut c.loc, call_loc);
                            c
                        })
                        .collect()
                } else {
                    let mut c = rhs_tok.clone();
                    c.union_hide(hide);
                    set_expansion_from(&mut c.loc, call_loc);
                    vec![c]
                };
                let pasted = paste_token_lists(lhs_tokens, rhs_tokens, call_loc, hide);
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
                            for (ri, rt) in raw.iter().enumerate() {
                                let mut c = rt.clone();
                                if ri == 0 {
                                    c.leading_space = tok.leading_space;
                                }
                                c.union_hide(hide);
                                set_expansion_from(&mut c.loc, call_loc);
                                out.push(c);
                            }
                        }
                    } else {
                        let exp = match slot {
                            ParamSlot::Fixed(fi) => {
                                if expanded_fixed[fi].is_none() {
                                    let raw = raw_arg_for(slot).to_vec();
                                    expanded_fixed[fi] = Some(self.expand_tokens(raw));
                                }
                                expanded_fixed[fi].as_deref().unwrap_or(&[])
                            }
                            ParamSlot::Variadic => {
                                if expanded_va.is_none() {
                                    let raw = raw_arg_for(slot).to_vec();
                                    expanded_va = Some(self.expand_tokens(raw));
                                }
                                expanded_va.as_deref().unwrap_or(&[])
                            }
                        };
                        for (ei, et) in exp.iter().enumerate() {
                            let mut c = et.clone();
                            if ei == 0 {
                                c.leading_space = tok.leading_space;
                            }
                            c.union_hide(hide);
                            // Provenance rule: stamp expansion_from onto substituted normal argument tokens too.
                            set_expansion_from(&mut c.loc, call_loc);
                            out.push(c);
                        }
                    }
                    i += 1;
                    continue;
                }
            }

            let mut c = tok.clone();
            let def_loc = c.loc.clone();
            c.loc = call_loc.clone();
            set_expansion_from(&mut c.loc, &def_loc);
            c.union_hide(hide);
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

fn parse_macro_args(stream: &[PpToken], lp_idx: usize) -> Option<(Vec<Vec<PpToken>>, usize)> {
    let mut args: Vec<Vec<PpToken>> = vec![Vec::new()];
    let mut depth = 1usize;
    let mut i = lp_idx + 1;
    while i < stream.len() {
        let tok = &stream[i];
        if tok.is_punct("(") {
            depth += 1;
            args.last_mut().expect("non-empty").push(tok.clone());
        } else if tok.is_punct(")") {
            depth -= 1;
            if depth == 0 {
                return Some((args, i));
            }
            args.last_mut().expect("non-empty").push(tok.clone());
        } else if tok.is_punct(",") && depth == 1 {
            args.push(Vec::new());
        } else {
            args.last_mut().expect("non-empty").push(tok.clone());
        }
        i += 1;
    }
    None
}

fn expand_va_opt(body: &[PpToken], has_va: bool) -> Vec<PpToken> {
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
                out.extend(body[i + 2..j].iter().cloned());
            }
            i = (j + 1).min(body.len());
            continue;
        }
        out.push(body[i].clone());
        i += 1;
    }
    out
}

fn paste_token_lists(
    mut lhs: Vec<PpToken>,
    mut rhs: Vec<PpToken>,
    call_loc: &PpLocation,
    hide: &[Arc<str>],
) -> Vec<PpToken> {
    if lhs.is_empty() {
        return rhs;
    }
    if rhs.is_empty() {
        return lhs;
    }
    let left = lhs.pop().expect("non-empty");
    let right = rhs.remove(0);
    // In GNU `, ## __VA_ARGS__`, when __VA_ARGS__ is non-empty, keep the comma and the argument as separate tokens.
    if left.is_punct(",") && !right.placemarker {
        lhs.push(left);
        lhs.push(right);
        lhs.extend(rhs);
        return lhs;
    }
    let combined = format!("{}{}", left.text, right.text);
    let file = Arc::clone(&left.loc.file);
    let mut diag = DiagnosticBag::default();
    let mut relexed = lex_pp_tokens(&file, &combined, &mut diag);
    if relexed.is_empty() {
        lhs.push(PpToken::new_placemarker(call_loc.clone()));
    } else {
        for (idx, rt) in relexed.iter_mut().enumerate() {
            rt.loc = call_loc.clone();
            set_expansion_from(&mut rt.loc, call_loc);
            rt.leading_space = if idx == 0 { left.leading_space } else { false };
            rt.at_bol = if idx == 0 { left.at_bol } else { false };
            rt.union_hide(hide);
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
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

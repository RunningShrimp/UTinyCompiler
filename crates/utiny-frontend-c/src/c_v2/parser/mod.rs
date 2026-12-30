//! Complete C11/C23/GNU11 recursive-descent and precedence-climbing parser.
//!
//! Reuses `utiny_frontend_kit::{TokenStream, DepthGuard, RecoveryBudget,
//! ScopeStack, diag::syntax_error}` for deterministic parsing, accurate
//! typedef/variable/enum scoping, full GNU/C23 attribute coverage, and bounded
//! error recovery.

mod decl;
mod expr;
mod stmt;

use std::collections::BTreeMap;

use utiny_base::diagnostic::{DiagnosticLimits, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_frontend_kit::diag::syntax_error;
use utiny_frontend_kit::{DepthGuard, RecoveryBudget, ScopeStack, TargetSpec, TokenStream};

use crate::c_v2::{
    AttrArg, CAttr, CToken, CTokenKind, Declaration, Declarator, DerivedDecl, Expr, ExprKind,
    ExternalDecl, FuncDef, InitDeclarator, Keyword, MacroOriginEntry, ParsedUnit, Punct, Stmt,
    StorageClass, StringLit, TranslationUnit, attach_macro_origins, convert_pp_tokens,
};
use crate::preproc::{CStandard, PpToken, PragmaVisibilityEvent};

const MAX_PARSE_DEPTH: usize = 128;

/// Parses preprocessed tokens (plus optional `#pragma GCC visibility` events)
/// into a [`ParsedUnit`], automatically attaching macro expansion origins.
pub fn parse_translation_unit_with_pragmas(
    pp_tokens: &[PpToken],
    pragma_visibilities: &[PragmaVisibilityEvent],
    target: TargetSpec,
    standard: CStandard,
) -> ParsedUnit {
    let mut unit = parse_translation_unit_with_pragmas_deferred_origins(
        pp_tokens,
        pragma_visibilities,
        target,
        standard,
    );
    crate::c_v2::attach_macro_origins_from_tokens(&mut unit.diagnostics, pp_tokens);
    unit
}

/// Parses preprocessed tokens without extracting macro origins; callers attach
/// origins lazily from `pp_tokens` only when diagnostics are emitted.
pub(crate) fn parse_translation_unit_with_pragmas_deferred_origins(
    pp_tokens: &[PpToken],
    pragma_visibilities: &[PragmaVisibilityEvent],
    target: TargetSpec,
    standard: CStandard,
) -> ParsedUnit {
    let mut diags = DiagnosticBag::new(DiagnosticLimits::default());
    let (tokens, pp_indices) = convert_pp_tokens(pp_tokens, standard, &mut diags);
    let mut unit = parse_c_tokens_internal(
        &tokens,
        &pp_indices,
        pragma_visibilities,
        &[],
        target,
        standard,
    );
    diags.merge(unit.diagnostics);
    unit.diagnostics = diags;
    unit
}

/// Parses pre-converted [`CToken`]s with caller-supplied [`MacroOriginEntry`] provenance.
pub fn parse_c_tokens_with_origins(
    tokens: &[CToken],
    origins: &[MacroOriginEntry],
    target: TargetSpec,
    standard: CStandard,
) -> ParsedUnit {
    parse_c_tokens_internal(tokens, &[], &[], origins, target, standard)
}

fn parse_c_tokens_internal(
    tokens: &[CToken],
    pp_indices: &[usize],
    pragma_visibilities: &[PragmaVisibilityEvent],
    origins: &[MacroOriginEntry],
    target: TargetSpec,
    _standard: CStandard,
) -> ParsedUnit {
    let limits = DiagnosticLimits::default();
    let mut parser = Parser::new(tokens, pp_indices, pragma_visibilities, target, limits);
    let mut tu = parser.parse_tu();
    tu.line_map = build_line_map(tokens);
    attach_macro_origins(&mut parser.diags, origins);
    ParsedUnit {
        tu,
        diagnostics: parser.diags,
    }
}

fn build_line_map(tokens: &[CToken]) -> BTreeMap<String, Vec<(usize, u32, u32)>> {
    let mut map: BTreeMap<String, Vec<(usize, u32, u32)>> = BTreeMap::new();
    let mut last_arc: Option<&std::sync::Arc<str>> = None;
    let mut cur_entries: Vec<(usize, u32, u32)> = Vec::new();
    for tok in tokens {
        if matches!(tok.kind, CTokenKind::Eof) || tok.loc.line == 0 {
            continue;
        }
        let line = tok.loc.line as u32;
        let col = tok.loc.col.max(1) as u32;
        let same_file = last_arc.is_some_and(|prev| std::sync::Arc::ptr_eq(prev, &tok.loc.file));
        if same_file {
            if cur_entries
                .last()
                .is_some_and(|&(b, l, _)| l == line && tok.loc.byte_start >= b)
            {
                continue;
            }
            cur_entries.push((tok.loc.byte_start, line, col));
            continue;
        }
        if let Some(prev) = last_arc {
            let slot = map.entry(prev.as_ref().to_owned()).or_default();
            slot.append(&mut cur_entries);
        }
        last_arc = Some(&tok.loc.file);
        cur_entries.push((tok.loc.byte_start, line, col));
    }
    if let Some(prev) = last_arc {
        let slot = map.entry(prev.as_ref().to_owned()).or_default();
        slot.append(&mut cur_entries);
    }
    for entries in map.values_mut() {
        entries.sort_by_key(|&(b, l, c)| (b, l, c));
        entries.dedup_by_key(|e| e.0);
    }
    map
}

struct Parser<'a> {
    ts: TokenStream<'a, CToken>,
    pp_indices: &'a [usize],
    pragma_visibilities: &'a [PragmaVisibilityEvent],
    vis_cursor: usize,
    _target: TargetSpec,
    diags: DiagnosticBag,
    depth: DepthGuard,
    budget: RecoveryBudget,
    typedef_scopes: ScopeStack<bool>,
    expr_count: usize,
    decl_count: usize,
    type_name_count: usize,
    record_count: usize,
    record_pp_indices: Vec<usize>,
    enum_count: usize,
}

impl<'a> Parser<'a> {
    fn new(
        tokens: &'a [CToken],
        pp_indices: &'a [usize],
        pragma_visibilities: &'a [PragmaVisibilityEvent],
        target: TargetSpec,
        limits: DiagnosticLimits,
    ) -> Self {
        let mut typedef_scopes = ScopeStack::new();
        typedef_scopes.push();
        // Compiler-builtin typedefs referenced directly in system headers.
        typedef_scopes.define("__builtin_va_list", true);
        if target.pointer_width == 8 {
            typedef_scopes.define("__int128_t", true);
            typedef_scopes.define("__uint128_t", true);
        }
        if target.arch == "aarch64" {
            for name in [
                "__Float32x4_t",
                "__Float64x2_t",
                "__SVFloat32_t",
                "__SVFloat64_t",
                "__SVBool_t",
            ] {
                typedef_scopes.define(name, true);
            }
        }
        Self {
            ts: TokenStream::new(tokens),
            pp_indices,
            pragma_visibilities,
            vis_cursor: 0,
            _target: target,
            diags: DiagnosticBag::new(limits),
            depth: DepthGuard::new(MAX_PARSE_DEPTH),
            budget: RecoveryBudget::from_limits(&limits),
            typedef_scopes,
            expr_count: 0,
            decl_count: 0,
            type_name_count: 0,
            record_count: 0,
            record_pp_indices: Vec::new(),
            enum_count: 0,
        }
    }

    fn alloc_expr(&mut self, kind: ExprKind, span: SourceSpan) -> Expr {
        let expr_id = self.expr_count;
        self.expr_count += 1;
        Expr {
            expr_id,
            kind,
            span,
        }
    }

    fn alloc_decl_id(&mut self) -> usize {
        let id = self.decl_count;
        self.decl_count += 1;
        id
    }

    fn alloc_type_name_id(&mut self) -> usize {
        let id = self.type_name_count;
        self.type_name_count += 1;
        id
    }

    fn alloc_record_id(&mut self, start_pp_idx: usize) -> usize {
        let id = self.record_count;
        self.record_count += 1;
        self.record_pp_indices.push(start_pp_idx);
        id
    }

    fn alloc_enum_id(&mut self) -> usize {
        let id = self.enum_count;
        self.enum_count += 1;
        id
    }

    fn is_eof(&self) -> bool {
        match self.ts.peek() {
            None => true,
            Some(tok) => matches!(tok.kind, CTokenKind::Eof),
        }
    }

    fn cur_span(&self) -> SourceSpan {
        self.ts.peek().map(|t| t.span()).unwrap_or_else(empty_span)
    }

    fn prev_span(&self) -> SourceSpan {
        let pos = self.ts.pos();
        if pos > 0 {
            let mut tmp = self.ts.clone();
            tmp.rewind(pos - 1);
            if let Some(tok) = tmp.peek() {
                return tok.span();
            }
        }
        self.cur_span()
    }

    fn merge_span(&self, start: &SourceSpan, end: &SourceSpan) -> SourceSpan {
        if start.file == end.file && end.end >= start.start {
            SourceSpan {
                file: start.file.clone(),
                start: start.start,
                end: end.end,
            }
        } else {
            start.clone()
        }
    }

    fn peek_kind(&self) -> Option<&'a CTokenKind> {
        self.ts.peek().map(|t| &t.kind)
    }

    fn peek_n_kind(&self, offset: usize) -> Option<&'a CTokenKind> {
        self.ts.peek_nth(offset).map(|t| &t.kind)
    }

    fn at_kw(&self, kw: Keyword) -> bool {
        matches!(self.peek_kind(), Some(CTokenKind::Kw(k)) if *k == kw)
    }

    fn at_punct(&self, p: Punct) -> bool {
        matches!(self.peek_kind(), Some(CTokenKind::Punct(x)) if *x == p)
    }

    fn at_punct_n(&self, offset: usize, p: Punct) -> bool {
        matches!(self.peek_n_kind(offset), Some(CTokenKind::Punct(x)) if *x == p)
    }

    fn eat_kw(&mut self, kw: Keyword) -> Option<&'a CToken> {
        if self.at_kw(kw) { self.ts.bump() } else { None }
    }

    fn eat_punct(&mut self, p: Punct) -> Option<&'a CToken> {
        if self.at_punct(p) {
            self.ts.bump()
        } else {
            None
        }
    }

    fn expect_punct(&mut self, p: Punct, label: &str) -> bool {
        if self.eat_punct(p).is_some() {
            true
        } else {
            let span = self.cur_span();
            let got = self.describe_cur();
            self.error(
                "E-C-PARSE-01",
                format!("expected `{label}`, found {got}"),
                span,
            );
            false
        }
    }

    fn describe_cur(&self) -> String {
        match self.ts.peek() {
            None => "end of file".to_owned(),
            Some(tok) => match tok.kind {
                CTokenKind::Eof => "end of file".to_owned(),
                _ => format!("`{}`", tok.raw),
            },
        }
    }

    fn error(&mut self, code: &str, msg: impl Into<String>, span: SourceSpan) {
        self.diags.push_boxed(syntax_error(
            code,
            msg,
            span,
            "check the C syntax at this location",
        ));
    }

    fn enter_depth(&mut self) -> bool {
        if !self.depth.enter() {
            let span = self.cur_span();
            self.error(
                "E-C-DEPTH-01",
                format!("nesting depth exceeded maximum ({MAX_PARSE_DEPTH})"),
                span,
            );
            return false;
        }
        true
    }

    fn leave_depth(&mut self) {
        self.depth.leave();
    }

    fn is_typedef_name(&self, name: &str) -> bool {
        self.typedef_scopes.lookup(name).copied().unwrap_or(false)
    }

    fn define_typedef(&mut self, name: &str) {
        self.typedef_scopes.define(name, true);
    }

    fn define_ordinary(&mut self, name: &str) {
        self.typedef_scopes.define(name, false);
    }

    fn current_pp_index(&self) -> usize {
        if self.is_eof() {
            usize::MAX
        } else {
            self.pp_indices
                .get(self.ts.pos())
                .copied()
                .unwrap_or(usize::MAX)
        }
    }

    fn drain_pragmas_up_to(&mut self, limit_pp_idx: usize, out: &mut Vec<ExternalDecl>) {
        while self.vis_cursor < self.pragma_visibilities.len() {
            let ev = &self.pragma_visibilities[self.vis_cursor];
            if ev.token_index <= limit_pp_idx {
                out.push(ExternalDecl::PragmaVisibility(ev.visibility));
                self.vis_cursor += 1;
            } else {
                break;
            }
        }
    }

    fn sync_external(&mut self) {
        let start_pos = self.ts.pos();
        let _ = self.ts.sync_until(
            |t| {
                matches!(
                    t.kind,
                    CTokenKind::Eof | CTokenKind::Punct(Punct::Semi | Punct::RBrace)
                )
            },
            &mut self.budget,
        );
        if self.at_punct(Punct::Semi) || self.at_punct(Punct::RBrace) {
            let _ = self.ts.bump();
        }
        if self.ts.pos() == start_pos && !self.is_eof() {
            let _ = self.ts.bump();
        }
    }

    fn sync_stmt(&mut self) {
        let start_pos = self.ts.pos();
        let _ = self.ts.sync_until(
            |t| {
                matches!(
                    t.kind,
                    CTokenKind::Eof | CTokenKind::Punct(Punct::Semi | Punct::RBrace)
                )
            },
            &mut self.budget,
        );
        if self.at_punct(Punct::Semi) {
            let _ = self.ts.bump();
        }
        if self.ts.pos() == start_pos && !self.is_eof() && !self.at_punct(Punct::RBrace) {
            let _ = self.ts.bump();
        }
    }

    // ========================================================================
    // Translation Unit & External Declarations
    // ========================================================================

    fn parse_tu(&mut self) -> TranslationUnit {
        let mut decls = Vec::new();
        while !self.is_eof() {
            let pp_idx = self.current_pp_index();
            self.drain_pragmas_up_to(pp_idx, &mut decls);
            let before = self.ts.pos();
            if let Some(ext) = self.parse_external_decl() {
                decls.push(ext);
            }
            // Guarantee forward progress even on unexpected tokens.
            if self.ts.pos() == before && !self.is_eof() {
                let span = self.cur_span();
                let desc = self.describe_cur();
                self.error(
                    "E-C-PARSE-02",
                    format!("unexpected token {desc} at top level"),
                    span,
                );
                self.sync_external();
            }
        }
        self.drain_pragmas_up_to(usize::MAX, &mut decls);
        TranslationUnit {
            decls,
            expr_count: self.expr_count,
            decl_count: self.decl_count,
            type_name_count: self.type_name_count,
            record_count: self.record_count,
            record_pp_indices: self.record_pp_indices.clone(),
            enum_count: self.enum_count,
            line_map: BTreeMap::new(),
        }
    }

    fn parse_external_decl(&mut self) -> Option<ExternalDecl> {
        if let Some(tok) = self.eat_punct(Punct::Semi) {
            return Some(ExternalDecl::Empty(tok.span()));
        }
        // Skip GNU `__extension__` prefix at top level.
        while self.eat_kw(Keyword::Extension).is_some() {}

        if self.at_kw(Keyword::StaticAssert) {
            let sa = self.parse_static_assert()?;
            return Some(ExternalDecl::StaticAssert(sa));
        }
        if self.at_kw(Keyword::Asm) {
            let asm = self.parse_asm_stmt(true)?;
            return Some(ExternalDecl::Asm(asm));
        }

        let start = self.cur_span();
        let leading_attrs = self.parse_attrs();
        if self.at_kw(Keyword::StaticAssert) {
            let sa = self.parse_static_assert()?;
            return Some(ExternalDecl::StaticAssert(sa));
        }
        if self.at_kw(Keyword::Asm) {
            let asm = self.parse_asm_stmt(true)?;
            return Some(ExternalDecl::Asm(asm));
        }

        let mut specs = self.parse_decl_specs(leading_attrs);
        if self.eat_punct(Punct::Semi).is_some() {
            let end = self.prev_span();
            let decl_id = self.alloc_decl_id();
            return Some(ExternalDecl::Decl(Declaration {
                decl_id,
                specs,
                declarators: Vec::new(),
                span: self.merge_span(&start, &end),
            }));
        }

        // Handle implicit-int declarations only when a clear identifier follows.
        if specs.type_specs.is_empty() && !matches!(self.peek_kind(), Some(CTokenKind::Ident(_))) {
            let span = self.cur_span();
            let got = self.describe_cur();
            self.error(
                "E-C-PARSE-03",
                format!("expected declaration, found {got}"),
                span,
            );
            self.sync_external();
            return None;
        }

        let first_decl = self.parse_declarator();
        let mut first_attrs = self.parse_attrs();
        let asm_label = self.try_parse_asm_label();
        first_attrs.extend(self.parse_attrs());

        // Check for function definition (ANSI `{` or K&R declaration list before `{`).
        let is_func = first_decl
            .derived
            .iter()
            .any(|d| matches!(d, DerivedDecl::Func(_) | DerivedDecl::IdentList(_)));
        let is_typedef = specs.storage.contains(&StorageClass::Typedef);

        if is_func && !is_typedef && asm_label.is_none() && self.looks_like_func_body_start() {
            let mut kr_decls = Vec::new();
            while !self.at_punct(Punct::LBrace) && !self.is_eof() {
                let before = self.ts.pos();
                if let Some(d) = self.parse_declaration() {
                    kr_decls.push(d);
                }
                if self.ts.pos() == before {
                    break;
                }
            }
            if let Some(ref name) = first_decl.name {
                self.define_ordinary(name);
            }
            let body = self.parse_func_body(&first_decl, &kr_decls);
            let end = self.prev_span();
            let decl_id = self.alloc_decl_id();
            if !first_attrs.is_empty() {
                specs.attrs.extend(first_attrs);
            }
            return Some(ExternalDecl::FuncDef(Box::new(FuncDef {
                decl_id,
                specs,
                declarator: first_decl,
                kr_decls,
                body,
                span: self.merge_span(&start, &end),
            })));
        }

        // Regular declaration (one or more init-declarators).
        if is_typedef {
            if let Some(ref name) = first_decl.name {
                self.define_typedef(name);
            }
        } else if let Some(ref name) = first_decl.name {
            self.define_ordinary(name);
        }

        let init = if self.eat_punct(Punct::Assign).is_some() {
            Some(self.parse_initializer())
        } else {
            None
        };
        let end_first = self.prev_span();
        first_attrs.extend(self.parse_attrs());
        let first_init = InitDeclarator {
            span: self.merge_span(&first_decl.span, &end_first),
            declarator: first_decl,
            asm_label,
            init,
            attrs: first_attrs,
        };
        let mut declarators = vec![first_init];

        while self.eat_punct(Punct::Comma).is_some() {
            let d = self.parse_declarator();
            if is_typedef {
                if let Some(ref name) = d.name {
                    self.define_typedef(name);
                }
            } else if let Some(ref name) = d.name {
                self.define_ordinary(name);
            }
            let mut da = self.parse_attrs();
            let d_asm = self.try_parse_asm_label();
            da.extend(self.parse_attrs());
            let d_init = if self.eat_punct(Punct::Assign).is_some() {
                Some(self.parse_initializer())
            } else {
                None
            };
            let d_end = self.prev_span();
            da.extend(self.parse_attrs());
            declarators.push(InitDeclarator {
                span: self.merge_span(&d.span, &d_end),
                declarator: d,
                asm_label: d_asm,
                init: d_init,
                attrs: da,
            });
        }

        let _ = self.expect_punct(Punct::Semi, ";");
        let end = self.prev_span();
        let decl_id = self.alloc_decl_id();
        Some(ExternalDecl::Decl(Declaration {
            decl_id,
            specs,
            declarators,
            span: self.merge_span(&start, &end),
        }))
    }

    fn looks_like_func_body_start(&self) -> bool {
        if self.at_punct(Punct::LBrace) {
            return true;
        }
        // K&R style parameter declarations start with a declaration specifier.
        self.starts_decl_spec()
    }

    fn parse_func_body(&mut self, declarator: &Declarator, _kr_decls: &[Declaration]) -> Stmt {
        self.typedef_scopes.push();
        // Register ONLY the function's own parameter list (innermost derived entry)
        // as ordinary identifiers so parameters of a returned function pointer
        // (e.g. `void (*make_cb(int a))(int T)`) do not shadow outer typedefs.
        if let Some(derived) = declarator.derived.first() {
            match derived {
                DerivedDecl::Func(pl) => {
                    for p in &pl.params {
                        if let Some(ref d) = p.declarator {
                            if let Some(ref name) = d.name {
                                self.define_ordinary(name);
                            }
                        }
                    }
                }
                DerivedDecl::IdentList(names) => {
                    for (name, _) in names {
                        self.define_ordinary(name);
                    }
                }
                _ => {}
            }
        }
        let body = self.parse_compound_stmt_inner();
        let _ = self.typedef_scopes.pop();
        body
    }

    fn try_parse_asm_label(&mut self) -> Option<StringLit> {
        self.eat_kw(Keyword::Asm)?;
        let _ = self.expect_punct(Punct::LParen, "(");
        let lit = self.parse_concat_string_lit();
        let _ = self.expect_punct(Punct::RParen, ")");
        lit
    }

    // ========================================================================
    // Attributes (GNU `__attribute__((...))` & C23 `[[...]]`)
    // ========================================================================

    fn parse_attrs(&mut self) -> Vec<CAttr> {
        let mut attrs = Vec::new();
        loop {
            if self.at_kw(Keyword::Attribute) {
                self.parse_gnu_attribute_into(&mut attrs);
            } else if self.at_punct(Punct::LBracket) && self.at_punct_n(1, Punct::LBracket) {
                self.parse_c23_attribute_into(&mut attrs);
            } else {
                break;
            }
        }
        attrs
    }

    fn parse_gnu_attribute_into(&mut self, out: &mut Vec<CAttr>) {
        let kw_tok = self.ts.bump();
        let start = kw_tok.map(|t| t.span()).unwrap_or_else(empty_span);
        if self.eat_punct(Punct::LParen).is_none() {
            return;
        }
        if self.eat_punct(Punct::LParen).is_none() {
            self.skip_balanced_parens();
            return;
        }
        while !self.at_punct(Punct::RParen) && !self.is_eof() {
            if self.eat_punct(Punct::Comma).is_some() {
                continue;
            }
            let before = self.ts.pos();
            if let Some(attr) = self.parse_single_attr(None, &start) {
                out.push(attr);
            }
            if !self.at_punct(Punct::Comma) && !self.at_punct(Punct::RParen) {
                if self.ts.pos() == before {
                    let _ = self.ts.bump();
                } else {
                    break;
                }
            }
        }
        let _ = self.eat_punct(Punct::RParen);
        let _ = self.eat_punct(Punct::RParen);
    }

    fn parse_c23_attribute_into(&mut self, out: &mut Vec<CAttr>) {
        let start = self.cur_span();
        let _ = self.ts.bump(); // [
        let _ = self.ts.bump(); // [
        let mut default_ns: Option<String> = None;

        // Handle `[[using ns : attr1, attr2]]`.
        if matches!(self.peek_kind(), Some(CTokenKind::Ident(s)) if s.as_ref() == "using") {
            let _ = self.ts.bump();
            if let Some(ns) = self.take_attr_name_token() {
                default_ns = Some(ns);
                let _ = self.eat_punct(Punct::Colon);
            }
        }

        while !self.is_eof() {
            if self.at_punct(Punct::RBracket) && self.at_punct_n(1, Punct::RBracket) {
                let _ = self.ts.bump();
                let _ = self.ts.bump();
                break;
            }
            if self.eat_punct(Punct::Comma).is_some() {
                continue;
            }
            let before = self.ts.pos();
            let mut ns = default_ns.clone();
            if matches!(
                self.peek_n_kind(1),
                Some(CTokenKind::Punct(Punct::ColonColon))
            ) {
                if let Some(n) = self.take_attr_name_token() {
                    let _ = self.ts.bump(); // ::
                    ns = Some(n);
                }
            }
            if let Some(attr) = self.parse_single_attr(ns, &start) {
                out.push(attr);
            }
            if self.ts.pos() == before {
                let _ = self.ts.bump();
            }
        }
    }

    fn parse_single_attr(
        &mut self,
        namespace: Option<String>,
        fallback_span: &SourceSpan,
    ) -> Option<CAttr> {
        let tok_span = self.cur_span();
        let raw_name = self.take_attr_name_token()?;
        let name = normalize_attr_name(&raw_name);
        let mut args = Vec::new();
        if self.eat_punct(Punct::LParen).is_some() {
            while !self.at_punct(Punct::RParen) && !self.is_eof() {
                if self.eat_punct(Punct::Comma).is_some() {
                    continue;
                }
                let before = self.ts.pos();
                match self.peek_kind() {
                    Some(CTokenKind::Str(_)) => {
                        if let Some(s) = self.parse_concat_string_lit() {
                            args.push(AttrArg::Str(String::from_utf8_lossy(&s.bytes).into_owned()));
                        }
                    }
                    Some(CTokenKind::Int(lit)) => {
                        let v = lit.value;
                        if matches!(
                            self.peek_n_kind(1),
                            Some(CTokenKind::Punct(Punct::Comma | Punct::RParen))
                        ) {
                            let _ = self.ts.bump();
                            args.push(AttrArg::Int(v));
                        } else {
                            let expr = self.parse_expr_no_comma();
                            args.push(AttrArg::Expr(expr));
                        }
                    }
                    Some(CTokenKind::Ident(s)) => {
                        let id = s.as_ref().to_owned();
                        if matches!(
                            self.peek_n_kind(1),
                            Some(CTokenKind::Punct(Punct::Comma | Punct::RParen))
                        ) {
                            let _ = self.ts.bump();
                            args.push(AttrArg::Ident(id));
                        } else {
                            let expr = self.parse_expr_no_comma();
                            args.push(AttrArg::Expr(expr));
                        }
                    }
                    Some(CTokenKind::Kw(_)) => {
                        if matches!(
                            self.peek_n_kind(1),
                            Some(CTokenKind::Punct(Punct::Comma | Punct::RParen))
                        ) {
                            let raw = self
                                .ts
                                .bump()
                                .map(|t| t.raw.as_ref().to_owned())
                                .unwrap_or_default();
                            args.push(AttrArg::Ident(raw));
                        } else {
                            let expr = self.parse_expr_no_comma();
                            args.push(AttrArg::Expr(expr));
                        }
                    }
                    _ => {
                        let expr = self.parse_expr_no_comma();
                        args.push(AttrArg::Expr(expr));
                    }
                }
                if self.ts.pos() == before {
                    let _ = self.ts.bump();
                }
            }
            let _ = self.eat_punct(Punct::RParen);
        }
        let end = self.prev_span();
        let span = if tok_span.start <= end.end {
            self.merge_span(&tok_span, &end)
        } else {
            fallback_span.clone()
        };
        Some(CAttr {
            namespace,
            name,
            args,
            span,
        })
    }

    fn take_attr_name_token(&mut self) -> Option<String> {
        match self.peek_kind() {
            Some(CTokenKind::Ident(_)) | Some(CTokenKind::Kw(_)) => {
                self.ts.bump().map(|t| t.raw.as_ref().to_owned())
            }
            _ => None,
        }
    }

    fn skip_balanced_parens(&mut self) {
        let mut depth = 1usize;
        while depth > 0 && !self.is_eof() {
            match self.peek_kind() {
                Some(CTokenKind::Punct(Punct::LParen)) => depth += 1,
                Some(CTokenKind::Punct(Punct::RParen)) => depth -= 1,
                _ => {}
            }
            let _ = self.ts.bump();
        }
    }
}

/// Strips matching GNU `__...__` wrappers from attribute names (e.g.
/// `__packed__` -> `"packed"`).
fn normalize_attr_name(raw: &str) -> String {
    if raw.len() > 4 && raw.starts_with("__") && raw.ends_with("__") {
        raw[2..raw.len() - 2].to_owned()
    } else {
        raw.to_owned()
    }
}

fn empty_span() -> SourceSpan {
    SourceSpan {
        file: String::new(),
        start: 0,
        end: 0,
    }
}

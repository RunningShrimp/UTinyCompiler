//! Complete C11/C23/GNU11 recursive-descent and precedence-climbing parser.
//!
//! Reuses `utiny_frontend_kit::{TokenStream, DepthGuard, RecoveryBudget,
//! ScopeStack, diag::syntax_error}` for deterministic parsing, accurate
//! typedef/variable/enum scoping, full GNU/C23 attribute coverage, and bounded
//! error recovery.

use std::collections::BTreeMap;

use utiny_base::diagnostic::{DiagnosticLimits, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_frontend_kit::diag::syntax_error;
use utiny_frontend_kit::{DepthGuard, RecoveryBudget, ScopeStack, TargetSpec, TokenStream};

use crate::c_v2::{
    AlignSpec, ArrayDecl, AsmOperand, AsmStmt, AssignOp, AttrArg, BinaryOp, BlockItem, CAttr,
    CToken, CTokenKind, DeclSpecs, Declaration, Declarator, DerivedDecl, Designator, EnumDef,
    EnumVariant, Expr, ExprKind, ExternalDecl, FieldDecl, FieldDeclarator, ForInit, FuncDef,
    GenericAssoc, InitDeclarator, InitItem, Initializer, Keyword, MacroOriginEntry, OffsetofStep,
    ParamDecl, ParamList, ParsedUnit, Punct, RecordDef, RecordItem, RecordKind, StaticAssert, Stmt,
    StorageClass, StringLit, TranslationUnit, TypeName, TypeQualifiers, TypeSpec, TypeofArg,
    UnaryOp, attach_macro_origins, convert_pp_tokens,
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
    let mut map: BTreeMap<&str, Vec<(usize, u32, u32)>> = BTreeMap::new();
    for tok in tokens {
        if matches!(tok.kind, CTokenKind::Eof) || tok.loc.line == 0 {
            continue;
        }
        let line = tok.loc.line as u32;
        let col = tok.loc.col.max(1) as u32;
        let entry = map.entry(tok.loc.file.as_ref()).or_default();
        if entry
            .last()
            .is_some_and(|&(b, l, _)| l == line && tok.loc.byte_start >= b)
        {
            continue;
        }
        entry.push((tok.loc.byte_start, line, col));
    }
    map.into_iter()
        .map(|(k, mut entries)| {
            entries.sort_by_key(|&(b, l, c)| (b, l, c));
            entries.dedup_by_key(|e| e.0);
            (k.to_owned(), entries)
        })
        .collect()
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

    fn parse_declaration(&mut self) -> Option<Declaration> {
        while self.eat_kw(Keyword::Extension).is_some() {}
        let leading_attrs = self.parse_attrs();
        self.parse_declaration_with_attrs(leading_attrs)
    }

    fn parse_declaration_with_attrs(&mut self, leading_attrs: Vec<CAttr>) -> Option<Declaration> {
        let start = leading_attrs
            .first()
            .map(|a| a.span.clone())
            .unwrap_or_else(|| self.cur_span());
        let specs = self.parse_decl_specs(leading_attrs);
        let is_typedef = specs.storage.contains(&StorageClass::Typedef);

        if self.eat_punct(Punct::Semi).is_some() {
            let end = self.prev_span();
            let decl_id = self.alloc_decl_id();
            return Some(Declaration {
                decl_id,
                specs,
                declarators: Vec::new(),
                span: self.merge_span(&start, &end),
            });
        }

        let mut declarators = Vec::new();
        loop {
            let d = self.parse_declarator();
            if is_typedef {
                if let Some(ref name) = d.name {
                    self.define_typedef(name);
                }
            } else if let Some(ref name) = d.name {
                self.define_ordinary(name);
            }
            let mut da = self.parse_attrs();
            let asm_label = self.try_parse_asm_label();
            da.extend(self.parse_attrs());
            let init = if self.eat_punct(Punct::Assign).is_some() {
                Some(self.parse_initializer())
            } else {
                None
            };
            let d_end = self.prev_span();
            da.extend(self.parse_attrs());
            declarators.push(InitDeclarator {
                span: self.merge_span(&d.span, &d_end),
                declarator: d,
                asm_label,
                init,
                attrs: da,
            });
            if self.eat_punct(Punct::Comma).is_none() {
                break;
            }
        }

        let _ = self.expect_punct(Punct::Semi, ";");
        let end = self.prev_span();
        let decl_id = self.alloc_decl_id();
        Some(Declaration {
            decl_id,
            specs,
            declarators,
            span: self.merge_span(&start, &end),
        })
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
        if matches!(self.peek_kind(), Some(CTokenKind::Ident(s)) if s == "using") {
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
                        let id = s.clone();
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

    // ========================================================================
    // Declaration Specifiers, Records, Enums, Static Assert
    // ========================================================================

    fn starts_decl_spec(&self) -> bool {
        match self.peek_kind() {
            Some(CTokenKind::Kw(kw)) => matches!(
                kw,
                Keyword::Typedef
                    | Keyword::Extern
                    | Keyword::Static
                    | Keyword::ThreadLocal
                    | Keyword::Auto
                    | Keyword::Register
                    | Keyword::Constexpr
                    | Keyword::Inline
                    | Keyword::Noreturn
                    | Keyword::Const
                    | Keyword::Volatile
                    | Keyword::Restrict
                    | Keyword::Atomic
                    | Keyword::Alignas
                    | Keyword::Attribute
                    | Keyword::Extension
                    | Keyword::Void
                    | Keyword::Char
                    | Keyword::Short
                    | Keyword::Int
                    | Keyword::Long
                    | Keyword::Float
                    | Keyword::Double
                    | Keyword::Signed
                    | Keyword::Unsigned
                    | Keyword::Bool
                    | Keyword::Complex
                    | Keyword::Imaginary
                    | Keyword::Int128
                    | Keyword::Float16
                    | Keyword::Float32
                    | Keyword::Float64
                    | Keyword::Float128
                    | Keyword::Float32x
                    | Keyword::Float64x
                    | Keyword::Decimal32
                    | Keyword::Decimal64
                    | Keyword::Decimal128
                    | Keyword::AutoType
                    | Keyword::BitInt
                    | Keyword::Typeof
                    | Keyword::TypeofUnqual
                    | Keyword::Struct
                    | Keyword::Union
                    | Keyword::Enum
            ),
            Some(CTokenKind::Ident(name)) => self.is_typedef_name(name),
            Some(CTokenKind::Punct(Punct::LBracket)) => self.at_punct_n(1, Punct::LBracket),
            _ => false,
        }
    }

    fn parse_decl_specs(&mut self, leading_attrs: Vec<CAttr>) -> DeclSpecs {
        let start = self.cur_span();
        let mut specs = DeclSpecs {
            storage: Vec::new(),
            type_specs: Vec::new(),
            quals: TypeQualifiers::default(),
            func_specs: crate::c_v2::FuncSpecs::default(),
            aligns: Vec::new(),
            attrs: leading_attrs,
            span: start.clone(),
        };
        let mut has_type_spec = false;

        loop {
            if self.at_kw(Keyword::Extension) {
                let _ = self.ts.bump();
                continue;
            }
            if self.at_kw(Keyword::Attribute)
                || (self.at_punct(Punct::LBracket) && self.at_punct_n(1, Punct::LBracket))
            {
                specs.attrs.extend(self.parse_attrs());
                continue;
            }
            match self.peek_kind() {
                Some(CTokenKind::Kw(kw)) => match *kw {
                    // Storage classes
                    Keyword::Typedef => {
                        let _ = self.ts.bump();
                        specs.storage.push(StorageClass::Typedef);
                    }
                    Keyword::Extern => {
                        let _ = self.ts.bump();
                        specs.storage.push(StorageClass::Extern);
                    }
                    Keyword::Static => {
                        let _ = self.ts.bump();
                        specs.storage.push(StorageClass::Static);
                    }
                    Keyword::ThreadLocal => {
                        let _ = self.ts.bump();
                        specs.storage.push(StorageClass::ThreadLocal);
                    }
                    Keyword::Auto => {
                        let _ = self.ts.bump();
                        specs.storage.push(StorageClass::Auto);
                    }
                    Keyword::Register => {
                        let _ = self.ts.bump();
                        specs.storage.push(StorageClass::Register);
                    }
                    Keyword::Constexpr => {
                        let _ = self.ts.bump();
                        specs.storage.push(StorageClass::Constexpr);
                    }
                    // Function specifiers
                    Keyword::Inline => {
                        let _ = self.ts.bump();
                        specs.func_specs.is_inline = true;
                    }
                    Keyword::Noreturn => {
                        let _ = self.ts.bump();
                        specs.func_specs.is_noreturn = true;
                    }
                    // Qualifiers
                    Keyword::Const => {
                        let _ = self.ts.bump();
                        specs.quals.is_const = true;
                    }
                    Keyword::Volatile => {
                        let _ = self.ts.bump();
                        specs.quals.is_volatile = true;
                    }
                    Keyword::Restrict => {
                        let _ = self.ts.bump();
                        specs.quals.is_restrict = true;
                    }
                    Keyword::Atomic => {
                        let _ = self.ts.bump();
                        if self.at_punct(Punct::LParen) && !has_type_spec {
                            let _ = self.ts.bump();
                            let tn = self.parse_type_name();
                            let _ = self.expect_punct(Punct::RParen, ")");
                            specs.type_specs.push(TypeSpec::AtomicType(Box::new(tn)));
                            has_type_spec = true;
                        } else {
                            specs.quals.is_atomic = true;
                        }
                    }
                    // Alignas
                    Keyword::Alignas => {
                        let _ = self.ts.bump();
                        let _ = self.expect_punct(Punct::LParen, "(");
                        if self.starts_decl_spec() {
                            let tn = self.parse_type_name();
                            specs.aligns.push(AlignSpec::Type(Box::new(tn)));
                        } else {
                            let e = self.parse_expr_no_comma();
                            specs.aligns.push(AlignSpec::Expr(Box::new(e)));
                        }
                        let _ = self.expect_punct(Punct::RParen, ")");
                    }
                    // Primitive type specifiers
                    Keyword::Void => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Void);
                        has_type_spec = true;
                    }
                    Keyword::Char => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Char);
                        has_type_spec = true;
                    }
                    Keyword::Short => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Short);
                        has_type_spec = true;
                    }
                    Keyword::Int => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Int);
                        has_type_spec = true;
                    }
                    Keyword::Long => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Long);
                        has_type_spec = true;
                    }
                    Keyword::Float => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Float);
                        has_type_spec = true;
                    }
                    Keyword::Double => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Double);
                        has_type_spec = true;
                    }
                    Keyword::Signed => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Signed);
                        has_type_spec = true;
                    }
                    Keyword::Unsigned => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Unsigned);
                        has_type_spec = true;
                    }
                    Keyword::Bool => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Bool);
                        has_type_spec = true;
                    }
                    Keyword::Complex => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Complex);
                        has_type_spec = true;
                    }
                    Keyword::Imaginary => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Imaginary);
                        has_type_spec = true;
                    }
                    Keyword::Int128 => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Int128);
                        has_type_spec = true;
                    }
                    Keyword::Float16 => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Float16);
                        has_type_spec = true;
                    }
                    Keyword::Float32 => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Float32);
                        has_type_spec = true;
                    }
                    Keyword::Float64 => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Float64);
                        has_type_spec = true;
                    }
                    Keyword::Float128 => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Float128);
                        has_type_spec = true;
                    }
                    Keyword::Float32x => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Float32x);
                        has_type_spec = true;
                    }
                    Keyword::Float64x => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Float64x);
                        has_type_spec = true;
                    }
                    Keyword::Decimal32 => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Decimal32);
                        has_type_spec = true;
                    }
                    Keyword::Decimal64 => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Decimal64);
                        has_type_spec = true;
                    }
                    Keyword::Decimal128 => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Decimal128);
                        has_type_spec = true;
                    }
                    Keyword::AutoType => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::AutoType);
                        has_type_spec = true;
                    }
                    Keyword::BitInt => {
                        let _ = self.ts.bump();
                        let _ = self.expect_punct(Punct::LParen, "(");
                        let e = self.parse_expr_no_comma();
                        let _ = self.expect_punct(Punct::RParen, ")");
                        specs.type_specs.push(TypeSpec::BitInt(Box::new(e)));
                        has_type_spec = true;
                    }
                    Keyword::Typeof | Keyword::TypeofUnqual => {
                        let unqual = *kw == Keyword::TypeofUnqual;
                        let _ = self.ts.bump();
                        let _ = self.expect_punct(Punct::LParen, "(");
                        let arg = if self.starts_decl_spec() {
                            TypeofArg::Type(self.parse_type_name())
                        } else {
                            TypeofArg::Expr(self.parse_expr())
                        };
                        let _ = self.expect_punct(Punct::RParen, ")");
                        specs
                            .type_specs
                            .push(TypeSpec::Typeof(Box::new(arg), unqual));
                        has_type_spec = true;
                    }
                    Keyword::Struct => {
                        let r = self.parse_record_def(RecordKind::Struct);
                        specs.type_specs.push(TypeSpec::Record(r));
                        has_type_spec = true;
                    }
                    Keyword::Union => {
                        let r = self.parse_record_def(RecordKind::Union);
                        specs.type_specs.push(TypeSpec::Record(r));
                        has_type_spec = true;
                    }
                    Keyword::Enum => {
                        let e = self.parse_enum_def();
                        specs.type_specs.push(TypeSpec::Enum(e));
                        has_type_spec = true;
                    }
                    _ => break,
                },
                Some(CTokenKind::Ident(name)) if !has_type_spec && self.is_typedef_name(name) => {
                    let n = name.clone();
                    let _ = self.ts.bump();
                    specs.type_specs.push(TypeSpec::TypedefName(n));
                    has_type_spec = true;
                }
                _ => break,
            }
        }
        let end = self.prev_span();
        specs.span = self.merge_span(&start, &end);
        specs
    }

    fn parse_record_def(&mut self, kind: RecordKind) -> RecordDef {
        let start = self.cur_span();
        let start_pp_idx = self.current_pp_index();
        let _ = self.ts.bump(); // struct | union
        let mut attrs = self.parse_attrs();
        let tag = if let Some(CTokenKind::Ident(name)) = self.peek_kind() {
            let n = name.clone();
            let _ = self.ts.bump();
            Some(n)
        } else {
            None
        };
        attrs.extend(self.parse_attrs());

        let items = if self.eat_punct(Punct::LBrace).is_some() {
            let mut list = Vec::new();
            if self.enter_depth() {
                while !self.at_punct(Punct::RBrace) && !self.is_eof() {
                    if self.eat_punct(Punct::Semi).is_some() {
                        continue;
                    }
                    while self.eat_kw(Keyword::Extension).is_some() {}
                    if self.at_kw(Keyword::StaticAssert) {
                        if let Some(sa) = self.parse_static_assert() {
                            list.push(RecordItem::StaticAssert(sa));
                        }
                        continue;
                    }
                    let before = self.ts.pos();
                    if let Some(field) = self.parse_field_decl() {
                        list.push(RecordItem::Field(field));
                    }
                    if self.ts.pos() == before {
                        self.sync_stmt();
                    }
                }
                self.leave_depth();
            }
            let _ = self.expect_punct(Punct::RBrace, "}");
            attrs.extend(self.parse_attrs());
            Some(list)
        } else {
            None
        };
        let end = self.prev_span();
        let record_id = self.alloc_record_id(start_pp_idx);
        RecordDef {
            record_id,
            kind,
            tag,
            items,
            attrs,
            span: self.merge_span(&start, &end),
        }
    }

    fn parse_field_decl(&mut self) -> Option<FieldDecl> {
        let start = self.cur_span();
        let leading = self.parse_attrs();
        let specs = self.parse_decl_specs(leading);

        if self.eat_punct(Punct::Semi).is_some() {
            let end = self.prev_span();
            return Some(FieldDecl {
                specs,
                declarators: Vec::new(),
                attrs: Vec::new(),
                span: self.merge_span(&start, &end),
            });
        }

        let mut declarators = Vec::new();
        loop {
            let d_start = self.cur_span();
            let (declarator, bit_width) = if self.eat_punct(Punct::Colon).is_some() {
                let bw = self.parse_expr_no_comma();
                (None, Some(bw))
            } else {
                let d = self.parse_declarator();
                let bw = if self.eat_punct(Punct::Colon).is_some() {
                    Some(self.parse_expr_no_comma())
                } else {
                    None
                };
                (Some(d), bw)
            };
            let da = self.parse_attrs();
            let d_end = self.prev_span();
            declarators.push(FieldDeclarator {
                declarator,
                bit_width,
                attrs: da,
                span: self.merge_span(&d_start, &d_end),
            });
            if self.eat_punct(Punct::Comma).is_none() {
                break;
            }
        }
        let attrs = self.parse_attrs();
        let _ = self.expect_punct(Punct::Semi, ";");
        let end = self.prev_span();
        Some(FieldDecl {
            specs,
            declarators,
            attrs,
            span: self.merge_span(&start, &end),
        })
    }

    fn parse_enum_def(&mut self) -> EnumDef {
        let start = self.cur_span();
        let _ = self.ts.bump(); // enum
        let mut attrs = self.parse_attrs();
        let tag = if let Some(CTokenKind::Ident(name)) = self.peek_kind() {
            let n = name.clone();
            let _ = self.ts.bump();
            Some(n)
        } else {
            None
        };
        attrs.extend(self.parse_attrs());

        let underlying = if self.at_punct(Punct::Colon) && self.lookahead_is_enum_underlying() {
            let _ = self.ts.bump();
            Some(Box::new(self.parse_type_name()))
        } else {
            None
        };

        let variants = if self.eat_punct(Punct::LBrace).is_some() {
            let mut list = Vec::new();
            while !self.at_punct(Punct::RBrace) && !self.is_eof() {
                let v_start = self.cur_span();
                let name = match self.peek_kind() {
                    Some(CTokenKind::Ident(s)) => {
                        let n = s.clone();
                        let _ = self.ts.bump();
                        n
                    }
                    _ => {
                        let span = self.cur_span();
                        let got = self.describe_cur();
                        self.error(
                            "E-C-ENUM-01",
                            format!("expected enumerator, found {got}"),
                            span,
                        );
                        break;
                    }
                };
                // Enum constants share the ordinary identifier namespace and shadow typedefs.
                self.define_ordinary(&name);
                let v_attrs = self.parse_attrs();
                let value = if self.eat_punct(Punct::Assign).is_some() {
                    Some(self.parse_expr_no_comma())
                } else {
                    None
                };
                let v_end = self.prev_span();
                list.push(EnumVariant {
                    name,
                    value,
                    attrs: v_attrs,
                    span: self.merge_span(&v_start, &v_end),
                });
                if self.eat_punct(Punct::Comma).is_none() {
                    break;
                }
            }
            let _ = self.expect_punct(Punct::RBrace, "}");
            attrs.extend(self.parse_attrs());
            Some(list)
        } else {
            None
        };
        let end = self.prev_span();
        let enum_id = self.alloc_enum_id();
        EnumDef {
            enum_id,
            tag,
            underlying,
            variants,
            attrs,
            span: self.merge_span(&start, &end),
        }
    }

    fn parse_static_assert(&mut self) -> Option<StaticAssert> {
        let start = self.cur_span();
        let _ = self.ts.bump(); // _Static_assert / static_assert
        let _ = self.expect_punct(Punct::LParen, "(");
        let cond = self.parse_expr_no_comma();
        let message = if self.eat_punct(Punct::Comma).is_some() {
            self.parse_concat_string_lit()
        } else {
            None
        };
        let _ = self.expect_punct(Punct::RParen, ")");
        let _ = self.expect_punct(Punct::Semi, ";");
        let end = self.prev_span();
        Some(StaticAssert {
            cond: Box::new(cond),
            message,
            span: self.merge_span(&start, &end),
        })
    }

    // ========================================================================
    // Declarators (concrete, abstract, spiral, K&R, parameter lists)
    // ========================================================================

    fn parse_declarator(&mut self) -> Declarator {
        self.parse_declarator_impl(false)
    }

    fn parse_maybe_abstract_declarator(&mut self) -> Declarator {
        self.parse_declarator_impl(true)
    }

    fn parse_declarator_impl(&mut self, allow_abstract: bool) -> Declarator {
        if !self.enter_depth() {
            return Declarator {
                name: None,
                span: self.cur_span(),
                derived: Vec::new(),
                attrs: Vec::new(),
            };
        }

        // Collect outer pointer prefixes (reversed when applied inside-out).
        let mut ptrs: Vec<(TypeQualifiers, Vec<CAttr>)> = Vec::new();
        while self.eat_punct(Punct::Star).is_some() {
            let (quals, attrs) = self.parse_ptr_quals_and_attrs();
            ptrs.push((quals, attrs));
        }

        let mut base = self.parse_direct_declarator(allow_abstract);
        for (quals, attrs) in ptrs.into_iter().rev() {
            base.derived.push(DerivedDecl::Pointer(quals, attrs));
        }
        base.attrs.extend(self.parse_attrs());

        self.leave_depth();
        base
    }

    fn parse_ptr_quals_and_attrs(&mut self) -> (TypeQualifiers, Vec<CAttr>) {
        let mut quals = TypeQualifiers::default();
        let mut attrs = Vec::new();
        loop {
            match self.peek_kind() {
                Some(CTokenKind::Kw(Keyword::Const)) => {
                    let _ = self.ts.bump();
                    quals.is_const = true;
                }
                Some(CTokenKind::Kw(Keyword::Volatile)) => {
                    let _ = self.ts.bump();
                    quals.is_volatile = true;
                }
                Some(CTokenKind::Kw(Keyword::Restrict)) => {
                    let _ = self.ts.bump();
                    quals.is_restrict = true;
                }
                Some(CTokenKind::Kw(Keyword::Atomic)) => {
                    let _ = self.ts.bump();
                    quals.is_atomic = true;
                }
                Some(CTokenKind::Kw(Keyword::Attribute)) => {
                    self.parse_gnu_attribute_into(&mut attrs);
                }
                Some(CTokenKind::Punct(Punct::LBracket)) if self.at_punct_n(1, Punct::LBracket) => {
                    self.parse_c23_attribute_into(&mut attrs);
                }
                _ => break,
            }
        }
        (quals, attrs)
    }

    fn parse_direct_declarator(&mut self, allow_abstract: bool) -> Declarator {
        let mut leading_attrs = self.parse_attrs();
        let mut name: Option<String> = None;
        let mut span = self.cur_span();
        let mut outer_derived: Vec<DerivedDecl> = Vec::new();

        if let Some(CTokenKind::Ident(s)) = self.peek_kind() {
            let n = s.clone();
            let tok = self.ts.bump();
            name = Some(n);
            if let Some(t) = tok {
                span = t.span();
            }
        } else if self.at_punct(Punct::LParen) && !self.is_abstract_param_list_start(allow_abstract)
        {
            let _ = self.ts.bump();
            leading_attrs.extend(self.parse_attrs());
            let inner = self.parse_declarator_impl(allow_abstract);
            let _ = self.expect_punct(Punct::RParen, ")");
            name = inner.name;
            span = inner.span;
            outer_derived = inner.derived;
            leading_attrs.extend(inner.attrs);
        }

        let mut suffixes: Vec<DerivedDecl> = Vec::new();
        loop {
            if self.eat_punct(Punct::LBracket).is_some() {
                let arr = self.parse_array_decl_suffix();
                suffixes.push(DerivedDecl::Array(arr));
            } else if self.eat_punct(Punct::LParen).is_some() {
                let derived = self.parse_param_or_ident_list();
                suffixes.push(derived);
            } else {
                break;
            }
        }

        // Spiral order (inside-out from identifier): wrapped inner derived parts
        // apply BEFORE the suffixes outside the parentheses.
        let mut derived = outer_derived;
        derived.extend(suffixes);

        Declarator {
            name,
            span,
            derived,
            attrs: leading_attrs,
        }
    }

    fn lookahead_is_enum_underlying(&self) -> bool {
        let mut tmp = self.ts.clone();
        let _ = tmp.bump(); // skip `:`
        match tmp.peek().map(|t| &t.kind) {
            Some(CTokenKind::Kw(kw)) => matches!(
                kw,
                Keyword::Char
                    | Keyword::Short
                    | Keyword::Int
                    | Keyword::Long
                    | Keyword::Signed
                    | Keyword::Unsigned
                    | Keyword::Bool
                    | Keyword::Int128
                    | Keyword::BitInt
                    | Keyword::Typeof
                    | Keyword::TypeofUnqual
                    | Keyword::Const
                    | Keyword::Volatile
                    | Keyword::Atomic
                    | Keyword::Attribute
                    | Keyword::Extension
            ),
            Some(CTokenKind::Ident(s)) => self.is_typedef_name(s),
            Some(CTokenKind::Punct(Punct::LBracket)) => {
                matches!(
                    tmp.peek_nth(1).map(|t| &t.kind),
                    Some(CTokenKind::Punct(Punct::LBracket))
                )
            }
            _ => false,
        }
    }

    fn is_abstract_param_list_start(&self, allow_abstract: bool) -> bool {
        if !allow_abstract {
            return false;
        }
        // Only treat `(` as a parameter list in abstract contexts when the
        // next token clearly starts a parameter list (empty `()`, `...`, or decl-spec).
        match self.peek_n_kind(1) {
            Some(CTokenKind::Punct(Punct::RParen | Punct::Ellipsis)) => true,
            Some(CTokenKind::Punct(Punct::LBracket)) => self.at_punct_n(2, Punct::LBracket),
            Some(CTokenKind::Punct(Punct::Star | Punct::LParen)) => false,
            Some(CTokenKind::Kw(kw)) => matches!(
                kw,
                Keyword::Void
                    | Keyword::Char
                    | Keyword::Short
                    | Keyword::Int
                    | Keyword::Long
                    | Keyword::Float
                    | Keyword::Double
                    | Keyword::Signed
                    | Keyword::Unsigned
                    | Keyword::Bool
                    | Keyword::Complex
                    | Keyword::Imaginary
                    | Keyword::Int128
                    | Keyword::Float16
                    | Keyword::Float32
                    | Keyword::Float64
                    | Keyword::Float128
                    | Keyword::Float32x
                    | Keyword::Float64x
                    | Keyword::Decimal32
                    | Keyword::Decimal64
                    | Keyword::Decimal128
                    | Keyword::AutoType
                    | Keyword::BitInt
                    | Keyword::Typeof
                    | Keyword::TypeofUnqual
                    | Keyword::Struct
                    | Keyword::Union
                    | Keyword::Enum
                    | Keyword::Const
                    | Keyword::Volatile
                    | Keyword::Restrict
                    | Keyword::Atomic
                    | Keyword::Register
                    | Keyword::Alignas
                    | Keyword::Attribute
                    | Keyword::Extension
                    | Keyword::Auto
                    | Keyword::Static
                    | Keyword::Extern
                    | Keyword::Inline
                    | Keyword::Noreturn
                    | Keyword::ThreadLocal
                    | Keyword::Constexpr
            ),
            Some(CTokenKind::Ident(s)) => self.is_typedef_name(s),
            _ => false,
        }
    }

    fn parse_array_decl_suffix(&mut self) -> ArrayDecl {
        let mut quals = TypeQualifiers::default();
        let mut is_static = false;
        let mut attrs = Vec::new();
        loop {
            match self.peek_kind() {
                Some(CTokenKind::Kw(Keyword::Static)) => {
                    let _ = self.ts.bump();
                    is_static = true;
                }
                Some(CTokenKind::Kw(Keyword::Const)) => {
                    let _ = self.ts.bump();
                    quals.is_const = true;
                }
                Some(CTokenKind::Kw(Keyword::Volatile)) => {
                    let _ = self.ts.bump();
                    quals.is_volatile = true;
                }
                Some(CTokenKind::Kw(Keyword::Restrict)) => {
                    let _ = self.ts.bump();
                    quals.is_restrict = true;
                }
                Some(CTokenKind::Kw(Keyword::Atomic)) => {
                    let _ = self.ts.bump();
                    quals.is_atomic = true;
                }
                Some(CTokenKind::Kw(Keyword::Attribute)) => {
                    self.parse_gnu_attribute_into(&mut attrs);
                }
                _ => break,
            }
        }
        let mut is_vla_star = false;
        let size = if self.at_punct(Punct::Star) && self.at_punct_n(1, Punct::RBracket) {
            let _ = self.ts.bump();
            is_vla_star = true;
            None
        } else if self.at_punct(Punct::RBracket) {
            None
        } else {
            Some(Box::new(self.parse_expr_no_comma()))
        };
        let _ = self.expect_punct(Punct::RBracket, "]");
        attrs.extend(self.parse_attrs());
        ArrayDecl {
            quals,
            is_static,
            is_vla_star,
            size,
            attrs,
        }
    }

    fn parse_param_or_ident_list(&mut self) -> DerivedDecl {
        if self.eat_punct(Punct::RParen).is_some() {
            return DerivedDecl::Func(ParamList {
                params: Vec::new(),
                variadic: false,
                is_kr_empty: true,
            });
        }
        // Detect K&R identifier list: non-typedef ident followed by `,` or `)`.
        if let Some(CTokenKind::Ident(s)) = self.peek_kind() {
            if !self.is_typedef_name(s)
                && matches!(
                    self.peek_n_kind(1),
                    Some(CTokenKind::Punct(Punct::Comma | Punct::RParen))
                )
            {
                let mut names = Vec::new();
                while let Some(CTokenKind::Ident(id)) = self.peek_kind() {
                    let n = id.clone();
                    let sp = self.ts.bump().map(|t| t.span()).unwrap_or_else(empty_span);
                    names.push((n, sp));
                    if self.eat_punct(Punct::Comma).is_none() {
                        break;
                    }
                }
                let _ = self.expect_punct(Punct::RParen, ")");
                return DerivedDecl::IdentList(names);
            }
        }

        self.typedef_scopes.push();
        let mut params = Vec::new();
        let mut variadic = false;
        while !self.at_punct(Punct::RParen) && !self.is_eof() {
            if self.eat_punct(Punct::Ellipsis).is_some() {
                variadic = true;
                break;
            }
            let p_start = self.cur_span();
            let leading = self.parse_attrs();
            let specs = self.parse_decl_specs(leading);
            let declarator = if !self.at_punct(Punct::Comma) && !self.at_punct(Punct::RParen) {
                Some(self.parse_maybe_abstract_declarator())
            } else {
                None
            };
            if let Some(ref d) = declarator {
                if let Some(ref name) = d.name {
                    self.define_ordinary(name);
                }
            }
            let attrs = self.parse_attrs();
            let p_end = self.prev_span();
            params.push(ParamDecl {
                specs,
                declarator,
                attrs,
                span: self.merge_span(&p_start, &p_end),
            });
            if self.eat_punct(Punct::Comma).is_none() {
                break;
            }
        }
        let _ = self.typedef_scopes.pop();
        let _ = self.expect_punct(Punct::RParen, ")");
        DerivedDecl::Func(ParamList {
            params,
            variadic,
            is_kr_empty: false,
        })
    }

    fn parse_type_name(&mut self) -> TypeName {
        let start = self.cur_span();
        let leading = self.parse_attrs();
        let specs = self.parse_decl_specs(leading);
        let declarator = if matches!(
            self.peek_kind(),
            Some(CTokenKind::Punct(
                Punct::Star | Punct::LParen | Punct::LBracket
            ))
        ) {
            Some(self.parse_maybe_abstract_declarator())
        } else {
            None
        };
        let end = self.prev_span();
        let type_name_id = self.alloc_type_name_id();
        TypeName {
            type_name_id,
            specs,
            declarator,
            span: self.merge_span(&start, &end),
        }
    }

    // ========================================================================
    // Initializers
    // ========================================================================

    fn parse_initializer(&mut self) -> Initializer {
        if !self.enter_depth() {
            let sp = self.cur_span();
            return Initializer::Expr(self.alloc_expr(ExprKind::Error, sp));
        }
        let res = if self.at_punct(Punct::LBrace) {
            self.parse_init_list()
        } else {
            Initializer::Expr(self.parse_expr_no_comma())
        };
        self.leave_depth();
        res
    }

    fn parse_init_list(&mut self) -> Initializer {
        let start = self.cur_span();
        let _ = self.expect_punct(Punct::LBrace, "{");
        let mut items = Vec::new();
        while !self.at_punct(Punct::RBrace) && !self.is_eof() {
            let i_start = self.cur_span();
            let mut designators = Vec::new();
            loop {
                let d_start = self.cur_span();
                if self.eat_punct(Punct::Dot).is_some() {
                    if let Some(CTokenKind::Ident(name)) = self.peek_kind() {
                        let n = name.clone();
                        let sp = self.ts.bump().map(|t| t.span()).unwrap_or_else(empty_span);
                        designators.push(Designator::Field(n, sp));
                    } else {
                        break;
                    }
                } else if self.eat_punct(Punct::LBracket).is_some() {
                    let lo = self.parse_expr_no_comma();
                    if self.eat_punct(Punct::Ellipsis).is_some() {
                        let hi = self.parse_expr_no_comma();
                        let _ = self.expect_punct(Punct::RBracket, "]");
                        let end = self.prev_span();
                        designators.push(Designator::IndexRange(
                            lo,
                            hi,
                            self.merge_span(&d_start, &end),
                        ));
                    } else {
                        let _ = self.expect_punct(Punct::RBracket, "]");
                        let end = self.prev_span();
                        designators.push(Designator::Index(lo, self.merge_span(&d_start, &end)));
                    }
                } else {
                    break;
                }
            }
            if !designators.is_empty() {
                // Both `= init` (C99+) and legacy GCC `: init` are accepted.
                if self.eat_punct(Punct::Assign).is_none() {
                    let _ = self.eat_punct(Punct::Colon);
                }
            }
            let before = self.ts.pos();
            let init = self.parse_initializer();
            let i_end = self.prev_span();
            items.push(InitItem {
                designators,
                init,
                span: self.merge_span(&i_start, &i_end),
            });
            if self.eat_punct(Punct::Comma).is_none() {
                if self.ts.pos() == before && !self.at_punct(Punct::RBrace) {
                    let _ = self.ts.bump();
                }
                break;
            }
        }
        let _ = self.expect_punct(Punct::RBrace, "}");
        let end = self.prev_span();
        Initializer::List(items, self.merge_span(&start, &end))
    }

    // ========================================================================
    // Statements
    // ========================================================================

    fn parse_compound_stmt(&mut self) -> Stmt {
        self.typedef_scopes.push();
        let stmt = self.parse_compound_stmt_inner();
        let _ = self.typedef_scopes.pop();
        stmt
    }

    fn parse_compound_stmt_inner(&mut self) -> Stmt {
        let start = self.cur_span();
        if !self.enter_depth() {
            self.sync_stmt();
            return Stmt::Error(start);
        }
        let _ = self.expect_punct(Punct::LBrace, "{");
        let items = self.parse_block_items();
        let _ = self.expect_punct(Punct::RBrace, "}");
        self.leave_depth();
        let end = self.prev_span();
        Stmt::Compound(items, self.merge_span(&start, &end))
    }

    fn parse_block_items(&mut self) -> Vec<BlockItem> {
        let mut items = Vec::new();
        while self.at_kw(Keyword::GnuLabel) {
            let start = self.cur_span();
            let _ = self.ts.bump();
            let mut names = Vec::new();
            loop {
                if let Some(CTokenKind::Ident(name)) = self.peek_kind().cloned() {
                    let _ = self.ts.bump();
                    names.push(name);
                } else {
                    let sp = self.cur_span();
                    let found = self.describe_cur();
                    self.error(
                        "E-C-PARSE-01",
                        format!("expected label identifier after `__label__`, found `{found}`"),
                        sp,
                    );
                    break;
                }
                if self.eat_punct(Punct::Comma).is_none() {
                    break;
                }
            }
            let _ = self.expect_punct(Punct::Semi, ";");
            let end = self.prev_span();
            if !names.is_empty() {
                items.push(BlockItem::LocalLabels(names, self.merge_span(&start, &end)));
            }
        }
        while !self.at_punct(Punct::RBrace) && !self.is_eof() {
            let before = self.ts.pos();
            while self.eat_kw(Keyword::Extension).is_some() {}
            if self.at_kw(Keyword::StaticAssert) {
                if let Some(sa) = self.parse_static_assert() {
                    items.push(BlockItem::StaticAssert(sa));
                }
            } else {
                let leading_attrs = self.parse_attrs();
                if self.at_kw(Keyword::StaticAssert) {
                    if let Some(sa) = self.parse_static_assert() {
                        items.push(BlockItem::StaticAssert(sa));
                    }
                } else if self.starts_decl_spec() && !self.is_label_stmt() {
                    if let Some(decl) = self.parse_declaration_with_attrs(leading_attrs) {
                        items.push(BlockItem::Decl(decl));
                    }
                } else {
                    let stmt = self.parse_stmt_with_attrs(leading_attrs);
                    items.push(BlockItem::Stmt(stmt));
                }
            }
            if self.ts.pos() == before {
                self.sync_stmt();
            }
        }
        items
    }

    fn is_label_stmt(&self) -> bool {
        matches!(self.peek_kind(), Some(CTokenKind::Ident(_))) && self.at_punct_n(1, Punct::Colon)
    }

    fn parse_labeled_item(&mut self) -> Stmt {
        let attrs = self.parse_attrs();
        if self.at_punct(Punct::RBrace) {
            return Stmt::Expr(None, self.cur_span());
        }
        if self.starts_decl_spec() && !self.is_label_stmt() {
            let sp = self.cur_span();
            if let Some(decl) = self.parse_declaration_with_attrs(attrs) {
                return Stmt::Decl(decl);
            }
            return Stmt::Error(sp);
        }
        self.parse_stmt_with_attrs(attrs)
    }

    fn parse_stmt(&mut self) -> Stmt {
        let attrs = self.parse_attrs();
        self.parse_stmt_with_attrs(attrs)
    }

    fn parse_stmt_with_attrs(&mut self, leading_attrs: Vec<CAttr>) -> Stmt {
        if !self.enter_depth() {
            let sp = self.cur_span();
            self.sync_stmt();
            return Stmt::Error(sp);
        }
        let stmt = self.parse_stmt_inner(leading_attrs);
        self.leave_depth();
        stmt
    }

    fn parse_stmt_inner(&mut self, _leading_attrs: Vec<CAttr>) -> Stmt {
        let start = self.cur_span();
        if self.at_punct(Punct::LBrace) {
            return self.parse_compound_stmt();
        }
        if self.eat_punct(Punct::Semi).is_some() {
            return Stmt::Expr(None, start);
        }
        if self.is_label_stmt() {
            let name = self
                .ts
                .bump()
                .map(|t| t.raw.as_ref().to_owned())
                .unwrap_or_default();
            let _ = self.ts.bump(); // :
            let attrs = self.parse_attrs();
            let inner = if self.at_punct(Punct::RBrace) {
                Stmt::Expr(None, self.cur_span())
            } else if self.starts_decl_spec() && !self.is_label_stmt() {
                let sp = self.cur_span();
                if let Some(decl) = self.parse_declaration_with_attrs(Vec::new()) {
                    Stmt::Decl(decl)
                } else {
                    Stmt::Error(sp)
                }
            } else {
                self.parse_stmt()
            };
            let end = self.prev_span();
            return Stmt::Label(name, attrs, Box::new(inner), self.merge_span(&start, &end));
        }
        if self.eat_kw(Keyword::If).is_some() {
            let _ = self.expect_punct(Punct::LParen, "(");
            let cond = self.parse_expr();
            let _ = self.expect_punct(Punct::RParen, ")");
            let then_branch = Box::new(self.parse_stmt());
            let else_branch = if self.eat_kw(Keyword::Else).is_some() {
                Some(Box::new(self.parse_stmt()))
            } else {
                None
            };
            let end = self.prev_span();
            return Stmt::If {
                cond,
                then_branch,
                else_branch,
                span: self.merge_span(&start, &end),
            };
        }
        if self.eat_kw(Keyword::Switch).is_some() {
            let _ = self.expect_punct(Punct::LParen, "(");
            let cond = self.parse_expr();
            let _ = self.expect_punct(Punct::RParen, ")");
            let body = Box::new(self.parse_stmt());
            let end = self.prev_span();
            return Stmt::Switch {
                cond,
                body,
                span: self.merge_span(&start, &end),
            };
        }
        if self.eat_kw(Keyword::Case).is_some() {
            let low = self.parse_expr_no_comma();
            let high = if self.eat_punct(Punct::Ellipsis).is_some() {
                Some(self.parse_expr_no_comma())
            } else {
                None
            };
            let _ = self.expect_punct(Punct::Colon, ":");
            let inner = Box::new(self.parse_labeled_item());
            let end = self.prev_span();
            return Stmt::Case {
                low,
                high,
                stmt: inner,
                span: self.merge_span(&start, &end),
            };
        }
        if self.eat_kw(Keyword::Default).is_some() {
            let _ = self.expect_punct(Punct::Colon, ":");
            let inner = Box::new(self.parse_labeled_item());
            let end = self.prev_span();
            return Stmt::Default(inner, self.merge_span(&start, &end));
        }
        if self.eat_kw(Keyword::While).is_some() {
            let _ = self.expect_punct(Punct::LParen, "(");
            let cond = self.parse_expr();
            let _ = self.expect_punct(Punct::RParen, ")");
            let body = Box::new(self.parse_stmt());
            let end = self.prev_span();
            return Stmt::While {
                cond,
                body,
                span: self.merge_span(&start, &end),
            };
        }
        if self.eat_kw(Keyword::Do).is_some() {
            let body = Box::new(self.parse_stmt());
            if self.eat_kw(Keyword::While).is_none() {
                let sp = self.cur_span();
                self.error("E-C-PARSE-04", "expected `while` in `do ... while`", sp);
            }
            let _ = self.expect_punct(Punct::LParen, "(");
            let cond = self.parse_expr();
            let _ = self.expect_punct(Punct::RParen, ")");
            let _ = self.expect_punct(Punct::Semi, ";");
            let end = self.prev_span();
            return Stmt::DoWhile {
                body,
                cond,
                span: self.merge_span(&start, &end),
            };
        }
        if self.eat_kw(Keyword::For).is_some() {
            self.typedef_scopes.push();
            let _ = self.expect_punct(Punct::LParen, "(");
            let init = if self.eat_punct(Punct::Semi).is_some() {
                None
            } else if self.starts_decl_spec() {
                self.parse_declaration().map(|d| Box::new(ForInit::Decl(d)))
            } else {
                let e = self.parse_expr();
                let _ = self.expect_punct(Punct::Semi, ";");
                Some(Box::new(ForInit::Expr(e)))
            };
            let cond = if self.at_punct(Punct::Semi) {
                None
            } else {
                Some(self.parse_expr())
            };
            let _ = self.expect_punct(Punct::Semi, ";");
            let step = if self.at_punct(Punct::RParen) {
                None
            } else {
                Some(self.parse_expr())
            };
            let _ = self.expect_punct(Punct::RParen, ")");
            let body = Box::new(self.parse_stmt());
            let _ = self.typedef_scopes.pop();
            let end = self.prev_span();
            return Stmt::For {
                init,
                cond,
                step,
                body,
                span: self.merge_span(&start, &end),
            };
        }
        if self.eat_kw(Keyword::Goto).is_some() {
            if self.eat_punct(Punct::Star).is_some() {
                let e = self.parse_expr();
                let _ = self.expect_punct(Punct::Semi, ";");
                let end = self.prev_span();
                return Stmt::GotoExpr(e, self.merge_span(&start, &end));
            }
            let target = match self.peek_kind() {
                Some(CTokenKind::Ident(_)) => self
                    .ts
                    .bump()
                    .map(|t| t.raw.as_ref().to_owned())
                    .unwrap_or_default(),
                _ => {
                    let sp = self.cur_span();
                    self.error("E-C-PARSE-05", "expected label name after `goto`", sp);
                    String::new()
                }
            };
            let _ = self.expect_punct(Punct::Semi, ";");
            let end = self.prev_span();
            return Stmt::Goto(target, self.merge_span(&start, &end));
        }
        if self.eat_kw(Keyword::Continue).is_some() {
            let _ = self.expect_punct(Punct::Semi, ";");
            let end = self.prev_span();
            return Stmt::Continue(self.merge_span(&start, &end));
        }
        if self.eat_kw(Keyword::Break).is_some() {
            let _ = self.expect_punct(Punct::Semi, ";");
            let end = self.prev_span();
            return Stmt::Break(self.merge_span(&start, &end));
        }
        if self.eat_kw(Keyword::Return).is_some() {
            let expr = if self.at_punct(Punct::Semi) {
                None
            } else {
                Some(self.parse_expr())
            };
            let _ = self.expect_punct(Punct::Semi, ";");
            let end = self.prev_span();
            return Stmt::Return(expr, self.merge_span(&start, &end));
        }
        if self.at_kw(Keyword::Asm) {
            if let Some(asm) = self.parse_asm_stmt(false) {
                return Stmt::Asm(asm);
            }
            return Stmt::Error(start);
        }

        let expr = self.parse_expr();
        let _ = self.expect_punct(Punct::Semi, ";");
        let end = self.prev_span();
        Stmt::Expr(Some(expr), self.merge_span(&start, &end))
    }

    // ========================================================================
    // GNU asm / asm goto
    // ========================================================================

    fn parse_asm_stmt(&mut self, file_scope: bool) -> Option<AsmStmt> {
        let start = self.cur_span();
        let _ = self.ts.bump(); // asm
        let mut is_volatile = false;
        let mut is_inline = false;
        let mut is_goto = false;
        if !file_scope {
            loop {
                match self.peek_kind() {
                    Some(CTokenKind::Kw(Keyword::Volatile)) => {
                        let _ = self.ts.bump();
                        is_volatile = true;
                    }
                    Some(CTokenKind::Kw(Keyword::Inline)) => {
                        let _ = self.ts.bump();
                        is_inline = true;
                    }
                    Some(CTokenKind::Kw(Keyword::Goto)) => {
                        let _ = self.ts.bump();
                        is_goto = true;
                    }
                    _ => break,
                }
            }
        }
        let _ = self.expect_punct(Punct::LParen, "(");
        let template = self
            .parse_concat_string_lit()
            .map(|s| String::from_utf8_lossy(&s.bytes).into_owned())
            .unwrap_or_default();

        let mut outputs = Vec::new();
        let mut inputs = Vec::new();
        let mut clobbers = Vec::new();
        let mut goto_labels = Vec::new();

        if !file_scope {
            let mut pending_colons = 0u8;
            if self.eat_asm_colon(&mut pending_colons) {
                outputs = self.parse_asm_operands(pending_colons);
            }
            if self.eat_asm_colon(&mut pending_colons) {
                inputs = self.parse_asm_operands(pending_colons);
            }
            if self.eat_asm_colon(&mut pending_colons) {
                while !self.at_asm_colon(pending_colons)
                    && !self.at_punct(Punct::RParen)
                    && !self.is_eof()
                {
                    if let Some(s) = self.parse_concat_string_lit() {
                        clobbers.push(String::from_utf8_lossy(&s.bytes).into_owned());
                    }
                    if self.eat_punct(Punct::Comma).is_none() {
                        break;
                    }
                }
            }
            if is_goto && self.eat_asm_colon(&mut pending_colons) {
                while let Some(CTokenKind::Ident(_)) = self.peek_kind() {
                    let lbl = self
                        .ts
                        .bump()
                        .map(|t| t.raw.as_ref().to_owned())
                        .unwrap_or_default();
                    goto_labels.push(lbl);
                    if self.eat_punct(Punct::Comma).is_none() {
                        break;
                    }
                }
            }
        }

        let _ = self.expect_punct(Punct::RParen, ")");
        let _ = self.expect_punct(Punct::Semi, ";");
        let end = self.prev_span();
        Some(AsmStmt {
            is_volatile,
            is_inline,
            is_goto,
            template,
            outputs,
            inputs,
            clobbers,
            goto_labels,
            span: self.merge_span(&start, &end),
        })
    }

    fn at_asm_colon(&self, pending: u8) -> bool {
        pending > 0 || self.at_punct(Punct::Colon) || self.at_punct(Punct::ColonColon)
    }

    fn eat_asm_colon(&mut self, pending: &mut u8) -> bool {
        if *pending > 0 {
            *pending -= 1;
            return true;
        }
        if self.eat_punct(Punct::Colon).is_some() {
            return true;
        }
        if self.eat_punct(Punct::ColonColon).is_some() {
            *pending += 1;
            return true;
        }
        false
    }

    fn parse_asm_operands(&mut self, pending_colons: u8) -> Vec<AsmOperand> {
        let mut ops = Vec::new();
        if self.at_asm_colon(pending_colons) || self.at_punct(Punct::RParen) {
            return ops;
        }
        while !self.is_eof() {
            let o_start = self.cur_span();
            let name = if self.eat_punct(Punct::LBracket).is_some() {
                let n = self.ts.bump().map(|t| t.raw.as_ref().to_owned());
                let _ = self.expect_punct(Punct::RBracket, "]");
                n
            } else {
                None
            };
            let constraint = self
                .parse_concat_string_lit()
                .map(|s| String::from_utf8_lossy(&s.bytes).into_owned())
                .unwrap_or_default();
            let _ = self.expect_punct(Punct::LParen, "(");
            let expr = self.parse_expr();
            let _ = self.expect_punct(Punct::RParen, ")");
            let o_end = self.prev_span();
            ops.push(AsmOperand {
                name,
                constraint,
                expr,
                span: self.merge_span(&o_start, &o_end),
            });
            if self.eat_punct(Punct::Comma).is_none() {
                break;
            }
        }
        ops
    }

    // ========================================================================
    // Expressions (precedence climbing)
    // ========================================================================

    fn parse_expr(&mut self) -> Expr {
        let lhs = self.parse_expr_no_comma();
        self.parse_comma_from(lhs)
    }

    fn parse_comma_from(&mut self, mut lhs: Expr) -> Expr {
        while self.eat_punct(Punct::Comma).is_some() {
            let rhs = self.parse_expr_no_comma();
            let span = self.merge_span(&lhs.span, &rhs.span);
            lhs = self.alloc_expr(ExprKind::Comma(Box::new(lhs), Box::new(rhs)), span);
        }
        lhs
    }

    fn parse_expr_from_primary(&mut self, primary: Expr) -> Expr {
        if self.at_punct(Punct::RParen) {
            return primary;
        }
        let e = self.parse_postfix_from(primary);
        let e = self.parse_binary_from(e, 1);
        let e = self.parse_cond_from(e);
        let e = self.parse_assign_from(e);
        self.parse_comma_from(e)
    }

    fn parse_expr_no_comma(&mut self) -> Expr {
        self.parse_assign_expr()
    }

    fn parse_assign_expr(&mut self) -> Expr {
        let lhs = self.parse_cond_expr();
        self.parse_assign_from(lhs)
    }

    fn peek_assign_op(&self) -> Option<AssignOp> {
        match self.peek_kind() {
            Some(CTokenKind::Punct(Punct::Assign)) => Some(AssignOp::Assign),
            Some(CTokenKind::Punct(Punct::PlusEq)) => Some(AssignOp::Add),
            Some(CTokenKind::Punct(Punct::MinusEq)) => Some(AssignOp::Sub),
            Some(CTokenKind::Punct(Punct::StarEq)) => Some(AssignOp::Mul),
            Some(CTokenKind::Punct(Punct::SlashEq)) => Some(AssignOp::Div),
            Some(CTokenKind::Punct(Punct::PercentEq)) => Some(AssignOp::Rem),
            Some(CTokenKind::Punct(Punct::AndEq)) => Some(AssignOp::BitAnd),
            Some(CTokenKind::Punct(Punct::OrEq)) => Some(AssignOp::BitOr),
            Some(CTokenKind::Punct(Punct::XorEq)) => Some(AssignOp::BitXor),
            Some(CTokenKind::Punct(Punct::LShiftEq)) => Some(AssignOp::Shl),
            Some(CTokenKind::Punct(Punct::RShiftEq)) => Some(AssignOp::Shr),
            _ => None,
        }
    }

    fn parse_assign_from(&mut self, lhs: Expr) -> Expr {
        let mut stack: Vec<(Expr, AssignOp)> = Vec::new();
        let mut cur = lhs;
        while let Some(assign_op) = self.peek_assign_op() {
            let _ = self.ts.bump();
            if !self.enter_depth() {
                for _ in 0..stack.len() {
                    self.leave_depth();
                }
                let sp = self.cur_span();
                self.sync_stmt();
                return self.alloc_expr(ExprKind::Error, sp);
            }
            stack.push((cur, assign_op));
            cur = self.parse_cond_expr();
        }
        while let Some((prev, op)) = stack.pop() {
            let span = self.merge_span(&prev.span, &cur.span);
            cur = self.alloc_expr(ExprKind::Assign(op, Box::new(prev), Box::new(cur)), span);
            self.leave_depth();
        }
        cur
    }

    fn parse_cond_expr(&mut self) -> Expr {
        let cond = self.parse_binary_expr(1);
        self.parse_cond_from(cond)
    }

    fn parse_cond_from(&mut self, cond: Expr) -> Expr {
        let mut stack: Vec<(Expr, Option<Box<Expr>>)> = Vec::new();
        let mut cur = cond;
        while self.eat_punct(Punct::Question).is_some() {
            if !self.enter_depth() {
                for _ in 0..stack.len() {
                    self.leave_depth();
                }
                let sp = self.cur_span();
                self.sync_stmt();
                return self.alloc_expr(ExprKind::Error, sp);
            }
            // GNU omitted middle expression: `a ?: b`.
            let then_expr = if self.at_punct(Punct::Colon) {
                None
            } else {
                Some(Box::new(self.parse_expr()))
            };
            let _ = self.expect_punct(Punct::Colon, ":");
            stack.push((cur, then_expr));
            cur = self.parse_binary_expr(1);
        }
        while let Some((c, then_expr)) = stack.pop() {
            let span = self.merge_span(&c.span, &cur.span);
            cur = self.alloc_expr(
                ExprKind::Conditional {
                    cond: Box::new(c),
                    then_expr,
                    else_expr: Box::new(cur),
                },
                span,
            );
            self.leave_depth();
        }
        cur
    }

    fn parse_binary_expr(&mut self, min_prec: u8) -> Expr {
        let lhs = self.parse_cast_expr();
        self.parse_binary_from(lhs, min_prec)
    }

    fn parse_binary_from(&mut self, mut lhs: Expr, min_prec: u8) -> Expr {
        while let Some((op, prec)) = self.peek_binary_op() {
            if prec < min_prec {
                break;
            }
            let _ = self.ts.bump();
            let rhs = self.parse_binary_expr(prec + 1);
            let span = self.merge_span(&lhs.span, &rhs.span);
            lhs = self.alloc_expr(ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)), span);
        }
        lhs
    }

    fn peek_binary_op(&self) -> Option<(BinaryOp, u8)> {
        let p = match self.peek_kind()? {
            CTokenKind::Punct(p) => *p,
            _ => return None,
        };
        let pair = match p {
            Punct::OrOr => (BinaryOp::LogOr, 1),
            Punct::AndAnd => (BinaryOp::LogAnd, 2),
            Punct::Or => (BinaryOp::BitOr, 3),
            Punct::Xor => (BinaryOp::BitXor, 4),
            Punct::And => (BinaryOp::BitAnd, 5),
            Punct::Eq => (BinaryOp::Eq, 6),
            Punct::Ne => (BinaryOp::Ne, 6),
            Punct::Lt => (BinaryOp::Lt, 7),
            Punct::Gt => (BinaryOp::Gt, 7),
            Punct::Le => (BinaryOp::Le, 7),
            Punct::Ge => (BinaryOp::Ge, 7),
            Punct::LShift => (BinaryOp::Shl, 8),
            Punct::RShift => (BinaryOp::Shr, 8),
            Punct::Plus => (BinaryOp::Add, 9),
            Punct::Minus => (BinaryOp::Sub, 9),
            Punct::Star => (BinaryOp::Mul, 10),
            Punct::Slash => (BinaryOp::Div, 10),
            Punct::Percent => (BinaryOp::Rem, 10),
            _ => return None,
        };
        Some(pair)
    }

    fn parse_cast_expr(&mut self) -> Expr {
        if !self.enter_depth() {
            let sp = self.cur_span();
            return self.alloc_expr(ExprKind::Error, sp);
        }
        let expr = if self.at_punct(Punct::LParen) && self.lookahead_is_type_name() {
            let start = self.cur_span();
            let _ = self.ts.bump(); // (
            let tn = self.parse_type_name();
            let _ = self.expect_punct(Punct::RParen, ")");
            if self.at_punct(Punct::LBrace) {
                let init = self.parse_init_list();
                let end = self.prev_span();
                let cl = self.alloc_expr(
                    ExprKind::CompoundLiteral(Box::new(tn), Box::new(init)),
                    self.merge_span(&start, &end),
                );
                self.parse_postfix_from(cl)
            } else {
                let inner = self.parse_cast_expr();
                let span = self.merge_span(&start, &inner.span);
                self.alloc_expr(ExprKind::Cast(Box::new(tn), Box::new(inner)), span)
            }
        } else {
            self.parse_unary_expr()
        };
        self.leave_depth();
        expr
    }

    fn lookahead_is_type_name(&self) -> bool {
        let mut tmp = self.ts.clone();
        let _ = tmp.bump(); // skip `(`
        while matches!(
            tmp.peek().map(|t| &t.kind),
            Some(CTokenKind::Kw(Keyword::Extension))
        ) {
            let _ = tmp.bump();
        }
        match tmp.peek().map(|t| &t.kind) {
            Some(CTokenKind::Kw(kw)) => matches!(
                kw,
                Keyword::Void
                    | Keyword::Char
                    | Keyword::Short
                    | Keyword::Int
                    | Keyword::Long
                    | Keyword::Float
                    | Keyword::Double
                    | Keyword::Signed
                    | Keyword::Unsigned
                    | Keyword::Bool
                    | Keyword::Complex
                    | Keyword::Imaginary
                    | Keyword::Int128
                    | Keyword::Float16
                    | Keyword::Float32
                    | Keyword::Float64
                    | Keyword::Float128
                    | Keyword::Float32x
                    | Keyword::Float64x
                    | Keyword::Decimal32
                    | Keyword::Decimal64
                    | Keyword::Decimal128
                    | Keyword::AutoType
                    | Keyword::BitInt
                    | Keyword::Typeof
                    | Keyword::TypeofUnqual
                    | Keyword::Struct
                    | Keyword::Union
                    | Keyword::Enum
                    | Keyword::Const
                    | Keyword::Volatile
                    | Keyword::Restrict
                    | Keyword::Atomic
                    | Keyword::Attribute
            ),
            Some(CTokenKind::Ident(s)) => self.is_typedef_name(s),
            Some(CTokenKind::Punct(Punct::LBracket)) => {
                matches!(
                    tmp.peek_nth(1).map(|t| &t.kind),
                    Some(CTokenKind::Punct(Punct::LBracket))
                )
            }
            _ => false,
        }
    }

    fn parse_unary_expr(&mut self) -> Expr {
        enum Prefix {
            Unary(UnaryOp, SourceSpan),
            Sizeof(SourceSpan),
            Alignof(SourceSpan),
            Extension,
        }

        let mut prefixes: Vec<Prefix> = Vec::new();
        let mut expr: Option<Expr> = None;

        while expr.is_none() {
            let start = self.cur_span();
            if self.eat_kw(Keyword::Extension).is_some() {
                if !self.enter_depth() {
                    for _ in 0..prefixes.len() {
                        self.leave_depth();
                    }
                    self.sync_stmt();
                    return self.alloc_expr(ExprKind::Error, start);
                }
                prefixes.push(Prefix::Extension);
                if self.at_punct(Punct::LParen) && self.lookahead_is_type_name() {
                    expr = Some(self.parse_cast_expr());
                }
                continue;
            }
            if self.eat_punct(Punct::PlusPlus).is_some() {
                if !self.enter_depth() {
                    for _ in 0..prefixes.len() {
                        self.leave_depth();
                    }
                    self.sync_stmt();
                    return self.alloc_expr(ExprKind::Error, start);
                }
                prefixes.push(Prefix::Unary(UnaryOp::PreInc, start));
                continue;
            }
            if self.eat_punct(Punct::MinusMinus).is_some() {
                if !self.enter_depth() {
                    for _ in 0..prefixes.len() {
                        self.leave_depth();
                    }
                    self.sync_stmt();
                    return self.alloc_expr(ExprKind::Error, start);
                }
                prefixes.push(Prefix::Unary(UnaryOp::PreDec, start));
                continue;
            }
            if self.eat_punct(Punct::AndAnd).is_some() {
                // GNU label-as-value `&&label`.
                let lbl = match self.peek_kind() {
                    Some(CTokenKind::Ident(_)) => self
                        .ts
                        .bump()
                        .map(|t| t.raw.as_ref().to_owned())
                        .unwrap_or_default(),
                    _ => {
                        self.error(
                            "E-C-PARSE-06",
                            "expected label name after `&&`",
                            self.cur_span(),
                        );
                        String::new()
                    }
                };
                let end = self.prev_span();
                expr =
                    Some(self.alloc_expr(ExprKind::LabelAddr(lbl), self.merge_span(&start, &end)));
                break;
            }
            let unary = match self.peek_kind() {
                Some(CTokenKind::Punct(Punct::And)) => Some(UnaryOp::AddrOf),
                Some(CTokenKind::Punct(Punct::Star)) => Some(UnaryOp::Deref),
                Some(CTokenKind::Punct(Punct::Plus)) => Some(UnaryOp::Plus),
                Some(CTokenKind::Punct(Punct::Minus)) => Some(UnaryOp::Minus),
                Some(CTokenKind::Punct(Punct::Tilde)) => Some(UnaryOp::BitNot),
                Some(CTokenKind::Punct(Punct::Bang)) => Some(UnaryOp::LogNot),
                Some(CTokenKind::Ident(s)) if s == "__real__" => Some(UnaryOp::RealPart),
                Some(CTokenKind::Ident(s)) if s == "__imag__" => Some(UnaryOp::ImagPart),
                _ => None,
            };
            if let Some(op) = unary {
                let _ = self.ts.bump();
                if !self.enter_depth() {
                    for _ in 0..prefixes.len() {
                        self.leave_depth();
                    }
                    self.sync_stmt();
                    return self.alloc_expr(ExprKind::Error, start);
                }
                prefixes.push(Prefix::Unary(op, start));
                if self.at_punct(Punct::LParen) && self.lookahead_is_type_name() {
                    expr = Some(self.parse_cast_expr());
                }
                continue;
            }
            if self.eat_kw(Keyword::Sizeof).is_some() {
                if self.at_punct(Punct::LParen) && self.lookahead_is_type_name() {
                    let lparen_span = self.cur_span();
                    let _ = self.ts.bump();
                    let tn = self.parse_type_name();
                    let _ = self.expect_punct(Punct::RParen, ")");
                    if self.at_punct(Punct::LBrace) {
                        let init = self.parse_init_list();
                        let end = self.prev_span();
                        let cl = self.alloc_expr(
                            ExprKind::CompoundLiteral(Box::new(tn), Box::new(init)),
                            self.merge_span(&lparen_span, &end),
                        );
                        let post = self.parse_postfix_from(cl);
                        let sp = self.merge_span(&start, &post.span);
                        expr = Some(self.alloc_expr(ExprKind::SizeofExpr(Box::new(post)), sp));
                    } else {
                        let end = self.prev_span();
                        expr = Some(self.alloc_expr(
                            ExprKind::SizeofType(Box::new(tn)),
                            self.merge_span(&start, &end),
                        ));
                    }
                    break;
                }
                if !self.enter_depth() {
                    for _ in 0..prefixes.len() {
                        self.leave_depth();
                    }
                    self.sync_stmt();
                    return self.alloc_expr(ExprKind::Error, start);
                }
                prefixes.push(Prefix::Sizeof(start));
                continue;
            }
            if self.eat_kw(Keyword::Alignof).is_some() {
                if self.at_punct(Punct::LParen) && self.lookahead_is_type_name() {
                    let lparen_span = self.cur_span();
                    let _ = self.ts.bump();
                    let tn = self.parse_type_name();
                    let _ = self.expect_punct(Punct::RParen, ")");
                    if self.at_punct(Punct::LBrace) {
                        let init = self.parse_init_list();
                        let end = self.prev_span();
                        let cl = self.alloc_expr(
                            ExprKind::CompoundLiteral(Box::new(tn), Box::new(init)),
                            self.merge_span(&lparen_span, &end),
                        );
                        let post = self.parse_postfix_from(cl);
                        let sp = self.merge_span(&start, &post.span);
                        expr = Some(self.alloc_expr(ExprKind::AlignofExpr(Box::new(post)), sp));
                    } else {
                        let end = self.prev_span();
                        expr = Some(self.alloc_expr(
                            ExprKind::AlignofType(Box::new(tn)),
                            self.merge_span(&start, &end),
                        ));
                    }
                    break;
                }
                if !self.enter_depth() {
                    for _ in 0..prefixes.len() {
                        self.leave_depth();
                    }
                    self.sync_stmt();
                    return self.alloc_expr(ExprKind::Error, start);
                }
                prefixes.push(Prefix::Alignof(start));
                continue;
            }

            let primary = self.parse_primary_expr();
            expr = Some(self.parse_postfix_from(primary));
        }

        let mut cur = expr.unwrap();
        for p in prefixes.into_iter().rev() {
            match p {
                Prefix::Extension => {}
                Prefix::Unary(op, start) => {
                    let sp = self.merge_span(&start, &cur.span);
                    cur = self.alloc_expr(ExprKind::Unary(op, Box::new(cur)), sp);
                }
                Prefix::Sizeof(start) => {
                    let sp = self.merge_span(&start, &cur.span);
                    cur = self.alloc_expr(ExprKind::SizeofExpr(Box::new(cur)), sp);
                }
                Prefix::Alignof(start) => {
                    let sp = self.merge_span(&start, &cur.span);
                    cur = self.alloc_expr(ExprKind::AlignofExpr(Box::new(cur)), sp);
                }
            }
            self.leave_depth();
        }
        cur
    }

    fn parse_postfix_from(&mut self, mut expr: Expr) -> Expr {
        loop {
            if self.eat_punct(Punct::LBracket).is_some() {
                let idx = self.parse_expr();
                let _ = self.expect_punct(Punct::RBracket, "]");
                let end = self.prev_span();
                let sp = self.merge_span(&expr.span, &end);
                expr = self.alloc_expr(ExprKind::Index(Box::new(expr), Box::new(idx)), sp);
            } else if self.eat_punct(Punct::LParen).is_some() {
                let mut args = Vec::new();
                while !self.at_punct(Punct::RParen) && !self.is_eof() {
                    args.push(self.parse_expr_no_comma());
                    if self.eat_punct(Punct::Comma).is_none() {
                        break;
                    }
                }
                let _ = self.expect_punct(Punct::RParen, ")");
                let end = self.prev_span();
                let sp = self.merge_span(&expr.span, &end);
                expr = self.alloc_expr(ExprKind::Call(Box::new(expr), args), sp);
            } else if self.eat_punct(Punct::Dot).is_some() {
                let member = match self.peek_kind() {
                    Some(CTokenKind::Ident(_)) => self
                        .ts
                        .bump()
                        .map(|t| t.raw.as_ref().to_owned())
                        .unwrap_or_default(),
                    _ => {
                        let sp = self.cur_span();
                        let got = self.describe_cur();
                        self.error(
                            "E-C-PARSE-07",
                            format!("expected member name after `.`, found {got}"),
                            sp,
                        );
                        String::new()
                    }
                };
                let end = self.prev_span();
                let sp = self.merge_span(&expr.span, &end);
                expr = self.alloc_expr(ExprKind::Member(Box::new(expr), member), sp);
            } else if self.eat_punct(Punct::Arrow).is_some() {
                let member = match self.peek_kind() {
                    Some(CTokenKind::Ident(_)) => self
                        .ts
                        .bump()
                        .map(|t| t.raw.as_ref().to_owned())
                        .unwrap_or_default(),
                    _ => {
                        let sp = self.cur_span();
                        let got = self.describe_cur();
                        self.error(
                            "E-C-PARSE-07",
                            format!("expected member name after `->`, found {got}"),
                            sp,
                        );
                        String::new()
                    }
                };
                let end = self.prev_span();
                let sp = self.merge_span(&expr.span, &end);
                expr = self.alloc_expr(ExprKind::PtrMember(Box::new(expr), member), sp);
            } else if self.eat_punct(Punct::PlusPlus).is_some() {
                let end = self.prev_span();
                let sp = self.merge_span(&expr.span, &end);
                expr = self.alloc_expr(ExprKind::PostInc(Box::new(expr)), sp);
            } else if self.eat_punct(Punct::MinusMinus).is_some() {
                let end = self.prev_span();
                let sp = self.merge_span(&expr.span, &end);
                expr = self.alloc_expr(ExprKind::PostDec(Box::new(expr)), sp);
            } else {
                break;
            }
        }
        expr
    }

    fn parse_primary_expr(&mut self) -> Expr {
        let start = self.cur_span();
        match self.peek_kind() {
            Some(CTokenKind::Ident(_)) => {
                let tok = self.ts.bump().unwrap();
                let name = match &tok.kind {
                    CTokenKind::Ident(s) => s.clone(),
                    _ => String::new(),
                };
                self.alloc_expr(ExprKind::Ident(name), tok.span())
            }
            Some(CTokenKind::Int(_)) => {
                let tok = self.ts.bump().unwrap();
                let lit = match &tok.kind {
                    CTokenKind::Int(l) => l.clone(),
                    _ => unreachable!(),
                };
                self.alloc_expr(ExprKind::Int(lit), tok.span())
            }
            Some(CTokenKind::Float(_)) => {
                let tok = self.ts.bump().unwrap();
                let lit = match &tok.kind {
                    CTokenKind::Float(l) => l.clone(),
                    _ => unreachable!(),
                };
                self.alloc_expr(ExprKind::Float(lit), tok.span())
            }
            Some(CTokenKind::Char(_)) => {
                let tok = self.ts.bump().unwrap();
                let lit = match &tok.kind {
                    CTokenKind::Char(l) => l.clone(),
                    _ => unreachable!(),
                };
                self.alloc_expr(ExprKind::Char(lit), tok.span())
            }
            Some(CTokenKind::Str(_)) => {
                let mut parts = Vec::new();
                while let Some(CTokenKind::Str(_)) = self.peek_kind() {
                    if let Some(tok) = self.ts.bump() {
                        if let CTokenKind::Str(lit) = &tok.kind {
                            parts.push(lit.clone());
                        }
                    }
                }
                let end = self.prev_span();
                self.alloc_expr(ExprKind::Str(parts), self.merge_span(&start, &end))
            }
            Some(CTokenKind::Kw(Keyword::True)) => {
                let _ = self.ts.bump();
                self.alloc_expr(ExprKind::Bool(true), start)
            }
            Some(CTokenKind::Kw(Keyword::False)) => {
                let _ = self.ts.bump();
                self.alloc_expr(ExprKind::Bool(false), start)
            }
            Some(CTokenKind::Kw(Keyword::Nullptr)) => {
                let _ = self.ts.bump();
                self.alloc_expr(ExprKind::Nullptr, start)
            }
            Some(CTokenKind::Kw(Keyword::Generic)) => self.parse_generic_expr(),
            Some(CTokenKind::Kw(Keyword::BuiltinVaArg)) => {
                let _ = self.ts.bump();
                let _ = self.expect_punct(Punct::LParen, "(");
                let ap = self.parse_expr_no_comma();
                let _ = self.expect_punct(Punct::Comma, ",");
                let ty = self.parse_type_name();
                let _ = self.expect_punct(Punct::RParen, ")");
                let end = self.prev_span();
                self.alloc_expr(
                    ExprKind::VaArg(Box::new(ap), Box::new(ty)),
                    self.merge_span(&start, &end),
                )
            }
            Some(CTokenKind::Kw(Keyword::BuiltinOffsetof)) => {
                let _ = self.ts.bump();
                let _ = self.expect_punct(Punct::LParen, "(");
                let ty = self.parse_type_name();
                let _ = self.expect_punct(Punct::Comma, ",");
                let mut steps = Vec::new();
                if let Some(CTokenKind::Ident(_)) = self.peek_kind() {
                    let f = self
                        .ts
                        .bump()
                        .map(|t| t.raw.as_ref().to_owned())
                        .unwrap_or_default();
                    steps.push(OffsetofStep::Field(f));
                }
                loop {
                    if self.eat_punct(Punct::Dot).is_some() {
                        if let Some(CTokenKind::Ident(_)) = self.peek_kind() {
                            let f = self
                                .ts
                                .bump()
                                .map(|t| t.raw.as_ref().to_owned())
                                .unwrap_or_default();
                            steps.push(OffsetofStep::Field(f));
                        }
                    } else if self.eat_punct(Punct::LBracket).is_some() {
                        let e = self.parse_expr();
                        let _ = self.expect_punct(Punct::RBracket, "]");
                        steps.push(OffsetofStep::Index(e));
                    } else {
                        break;
                    }
                }
                let _ = self.expect_punct(Punct::RParen, ")");
                let end = self.prev_span();
                self.alloc_expr(
                    ExprKind::Offsetof(Box::new(ty), steps),
                    self.merge_span(&start, &end),
                )
            }
            Some(CTokenKind::Kw(Keyword::BuiltinTypesCompatibleP)) => {
                let _ = self.ts.bump();
                let _ = self.expect_punct(Punct::LParen, "(");
                let a = self.parse_type_name();
                let _ = self.expect_punct(Punct::Comma, ",");
                let b = self.parse_type_name();
                let _ = self.expect_punct(Punct::RParen, ")");
                let end = self.prev_span();
                self.alloc_expr(
                    ExprKind::TypesCompatibleP(Box::new(a), Box::new(b)),
                    self.merge_span(&start, &end),
                )
            }
            Some(CTokenKind::Kw(Keyword::BuiltinChooseExpr)) => {
                let _ = self.ts.bump();
                let _ = self.expect_punct(Punct::LParen, "(");
                let c = self.parse_expr_no_comma();
                let _ = self.expect_punct(Punct::Comma, ",");
                let t = self.parse_expr_no_comma();
                let _ = self.expect_punct(Punct::Comma, ",");
                let e = self.parse_expr_no_comma();
                let _ = self.expect_punct(Punct::RParen, ")");
                let end = self.prev_span();
                self.alloc_expr(
                    ExprKind::ChooseExpr(Box::new(c), Box::new(t), Box::new(e)),
                    self.merge_span(&start, &end),
                )
            }
            Some(CTokenKind::Punct(Punct::LParen)) => {
                // Check for GNU statement expression `({ ... })`.
                if self.at_punct_n(1, Punct::LBrace) {
                    let _ = self.ts.bump();
                    let _ = self.ts.bump();
                    if !self.enter_depth() {
                        self.sync_stmt();
                        return self.alloc_expr(ExprKind::Error, start);
                    }
                    self.typedef_scopes.push();
                    let items = self.parse_block_items();
                    let _ = self.typedef_scopes.pop();
                    let _ = self.expect_punct(Punct::RBrace, "}");
                    let _ = self.expect_punct(Punct::RParen, ")");
                    self.leave_depth();
                    let end = self.prev_span();
                    return self
                        .alloc_expr(ExprKind::StmtExpr(items), self.merge_span(&start, &end));
                }
                // Iteratively peel consecutive plain `(` so 256+ nested parens
                // enforce DepthGuard without overflowing the call stack.
                let mut open_spans = Vec::new();
                while self.at_punct(Punct::LParen)
                    && !self.at_punct_n(1, Punct::LBrace)
                    && !self.lookahead_is_type_name()
                {
                    if !self.enter_depth() {
                        for _ in 0..open_spans.len() {
                            self.leave_depth();
                        }
                        self.sync_stmt();
                        return self.alloc_expr(ExprKind::Error, start);
                    }
                    open_spans.push(self.cur_span());
                    let _ = self.ts.bump();
                }
                let mut inner = self.parse_expr();
                let total = open_spans.len();
                for (rev_idx, open) in open_spans.into_iter().rev().enumerate() {
                    let _ = self.expect_punct(Punct::RParen, ")");
                    let end = self.prev_span();
                    let sp = self.merge_span(&open, &end);
                    inner = self.alloc_expr(ExprKind::Paren(Box::new(inner)), sp);
                    self.leave_depth();
                    if rev_idx + 1 < total {
                        inner = self.parse_expr_from_primary(inner);
                    }
                }
                inner
            }
            _ => {
                let desc = self.describe_cur();
                self.error(
                    "E-C-EXPR-01",
                    format!("expected expression, found {desc}"),
                    start.clone(),
                );
                self.alloc_expr(ExprKind::Error, start)
            }
        }
    }

    fn parse_generic_expr(&mut self) -> Expr {
        let start = self.cur_span();
        let _ = self.ts.bump(); // _Generic
        let _ = self.expect_punct(Punct::LParen, "(");
        let controlling = self.parse_expr_no_comma();
        let mut assocs = Vec::new();
        while self.eat_punct(Punct::Comma).is_some() {
            let a_start = self.cur_span();
            let ty = if self.eat_kw(Keyword::Default).is_some() {
                None
            } else {
                Some(self.parse_type_name())
            };
            let _ = self.expect_punct(Punct::Colon, ":");
            let expr = self.parse_expr_no_comma();
            let a_end = self.prev_span();
            assocs.push(GenericAssoc {
                ty,
                expr,
                span: self.merge_span(&a_start, &a_end),
            });
        }
        let _ = self.expect_punct(Punct::RParen, ")");
        let end = self.prev_span();
        self.alloc_expr(
            ExprKind::Generic {
                controlling: Box::new(controlling),
                assocs,
            },
            self.merge_span(&start, &end),
        )
    }

    fn parse_concat_string_lit(&mut self) -> Option<StringLit> {
        let mut acc: Option<StringLit> = None;
        while let Some(CTokenKind::Str(_)) = self.peek_kind() {
            if let Some(tok) = self.ts.bump() {
                if let CTokenKind::Str(lit) = &tok.kind {
                    match &mut acc {
                        None => acc = Some(lit.clone()),
                        Some(existing) => {
                            existing.bytes.extend_from_slice(&lit.bytes);
                            existing.raw.push_str(&lit.raw);
                        }
                    }
                }
            }
        }
        acc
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

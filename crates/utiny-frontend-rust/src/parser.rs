//! Rust 2024 Recursive-Descent + Pratt Expression Parser with bounded multi-error recovery.

use utiny_frontends_common::DepthGuard;

use super::ast::{
    AssocTypeDecl, Attr, BinOp, Block, CrateFile, EnumItem, Expr, ExprKind, FieldDef, FieldPattern,
    FnItem, FnParam, GenericArg, GenericParam, GenericParamKind, Generics, ImplAssocItem, ImplItem,
    Item, ItemKind, LitExpr, MatchArm, PathSegment, Pattern, PatternKind, SelfKind, Stmt, StmtKind,
    StructItem, StructKind, TraitItem, TupleFieldDef, TypeBound, TypeExpr, TypeExprKind, TypePath,
    UnaryOp, UseTree, UseTreeKind, VariantDef, VariantKind, Visibility, WherePredicate,
};
use super::lexer::{MacroOrigin, Token, TokenKind, is_rust_keyword};
use std::sync::Arc;
use utiny_base::diagnostic::{Diagnostic, DiagnosticLimits, RelatedSpan, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;

// --- at_fn_start ---
impl<'a> Parser<'a> {
    fn at_fn_start(&self) -> bool {
        let mut offset = 0;
        loop {
            let tok = self.peek_n(offset);
            if tok.is_kw("const") || tok.is_kw("async") || tok.is_kw("unsafe") {
                offset += 1;
            } else if tok.is_kw("extern") {
                offset += 1;
                if matches!(self.peek_n(offset).kind, TokenKind::StrLit(_)) {
                    offset += 1;
                }
            } else {
                return tok.is_kw("fn");
            }
        }
    }

    fn parse_use_tree(&mut self) -> Option<UseTree> {
        let start = self.cur_span().start;
        let _leading = self.eat(&TokenKind::ColonColon);
        let mut prefix = Vec::new();

        loop {
            if self.eat(&TokenKind::Star) {
                let end = self.prev_end(start);
                return Some(UseTree {
                    prefix,
                    kind: UseTreeKind::Glob,
                    span: self.span_from(start, end),
                });
            }
            if self.eat(&TokenKind::LBrace) {
                let mut children = Vec::new();
                while !self.at_eof() && !self.at(&TokenKind::RBrace) {
                    if let Some(child) = self.parse_use_tree() {
                        children.push(child);
                    } else {
                        break;
                    }
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RBrace, "`}`");
                let end = self.prev_end(start);
                return Some(UseTree {
                    prefix,
                    kind: UseTreeKind::Group(children),
                    span: self.span_from(start, end),
                });
            }
            let (seg, _) = self.expect_ident("use path segment")?;
            prefix.push(seg);
            if self.eat(&TokenKind::ColonColon) {
                continue;
            }
            let alias = if self.eat_kw("as") {
                self.expect_ident("import alias").map(|(a, _)| a)
            } else {
                None
            };
            let end = self.prev_end(start);
            return Some(UseTree {
                prefix,
                kind: UseTreeKind::Simple(alias),
                span: self.span_from(start, end),
            });
        }
    }

    fn parse_generics(&mut self) -> Generics {
        if !self.eat(&TokenKind::Lt) {
            return Generics::empty();
        }
        let mut params = Vec::new();
        while !self.at_eof() && !self.at(&TokenKind::Gt) && !self.at(&TokenKind::Shr) {
            let pstart = self.cur_span().start;
            if let TokenKind::Lifetime(lt_name) = self.peek().kind.clone() {
                self.advance();
                let mut bounds = Vec::new();
                if self.eat(&TokenKind::Colon) {
                    while let TokenKind::Lifetime(b) = self.peek().kind.clone() {
                        self.advance();
                        bounds.push(b);
                        if !self.eat(&TokenKind::Plus) {
                            break;
                        }
                    }
                }
                let pend = self.prev_end(pstart);
                params.push(GenericParam {
                    kind: GenericParamKind::Lifetime {
                        name: lt_name,
                        bounds,
                    },
                    span: self.span_from(pstart, pend),
                });
            } else if self.eat_kw("const") {
                let Some((name, _)) = self.expect_ident("const generic parameter") else {
                    break;
                };
                self.expect(&TokenKind::Colon, "`:`");
                let ty = self.parse_type_expr();
                let pend = self.prev_end(pstart);
                params.push(GenericParam {
                    kind: GenericParamKind::Const { name, ty },
                    span: self.span_from(pstart, pend),
                });
            } else {
                let Some((name, _)) = self.expect_ident("type parameter") else {
                    break;
                };
                let bounds = if self.eat(&TokenKind::Colon) {
                    self.parse_type_bounds()
                } else {
                    Vec::new()
                };
                let default = if self.eat(&TokenKind::Eq) {
                    Some(self.parse_type_expr())
                } else {
                    None
                };
                let pend = self.prev_end(pstart);
                params.push(GenericParam {
                    kind: GenericParamKind::Type {
                        name,
                        bounds,
                        default,
                    },
                    span: self.span_from(pstart, pend),
                });
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        if !self.eat_gt_in_generics() {
            self.syntax_error(
                "expected `>` to close generic parameters",
                self.cur_span(),
                "close `<...>` generic parameter list with `>`",
            );
        }
        Generics {
            params,
            where_clause: Vec::new(),
        }
    }

    fn parse_where_clause(&mut self) -> Vec<WherePredicate> {
        if !self.eat_kw("where") {
            return Vec::new();
        }
        let mut preds = Vec::new();
        while !self.at_eof()
            && !self.at(&TokenKind::LBrace)
            && !self.at(&TokenKind::Semi)
            && !self.at(&TokenKind::Eq)
        {
            let start = self.cur_span().start;
            // Lifetime predicate `'a: 'b`
            if let TokenKind::Lifetime(_) = self.peek().kind {
                let lt_tok = self.advance();
                if self.eat(&TokenKind::Colon) {
                    while matches!(self.peek().kind, TokenKind::Lifetime(_)) {
                        self.advance();
                        if !self.eat(&TokenKind::Plus) {
                            break;
                        }
                    }
                }
                let _ = lt_tok;
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                continue;
            }
            let target_ty = self.parse_type_expr();
            self.expect(&TokenKind::Colon, "`:`");
            let bounds = self.parse_type_bounds();
            let end = self.prev_end(start);
            preds.push(WherePredicate {
                target_ty,
                bounds,
                span: self.span_from(start, end),
            });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        preds
    }

    fn parse_type_bounds(&mut self) -> Vec<TypeBound> {
        let mut bounds = Vec::new();
        loop {
            let start = self.cur_span().start;
            if let TokenKind::Lifetime(_) = self.peek().kind {
                self.advance();
                if !self.eat(&TokenKind::Plus) {
                    break;
                }
                continue;
            }
            let _maybe_sized = self.eat(&TokenKind::Question);
            let is_hrtb = if self.at_kw("for") && self.peek_n(1).kind == TokenKind::Lt {
                self.advance();
                let _ = self.parse_generics();
                true
            } else {
                false
            };
            if !matches!(
                self.peek().kind,
                TokenKind::Ident(_) | TokenKind::ColonColon
            ) {
                break;
            }
            let path = self.parse_type_path();
            // Handle `Fn(&'a i32) -> R` sugar in trait bounds
            if self.at(&TokenKind::LParen) {
                self.skip_balanced_group();
                if self.eat(&TokenKind::Arrow) {
                    let _ = self.parse_type_expr();
                }
            }
            let end = self.prev_end(start);
            bounds.push(TypeBound {
                is_hrtb,
                path,
                span: self.span_from(start, end),
            });
            if !self.eat(&TokenKind::Plus) {
                break;
            }
        }
        bounds
    }
}

// --- looks_like_struct_literal ---
impl<'a> Parser<'a> {
    fn looks_like_struct_literal(&self) -> bool {
        // After `{`: empty `{}`, `..expr`, `ident :`, or `ident ,` or `ident }`
        match &self.peek_n(1).kind {
            TokenKind::RBrace | TokenKind::DotDot => true,
            TokenKind::Ident(name) if !is_rust_keyword(name) => matches!(
                self.peek_n(2).kind,
                TokenKind::Colon | TokenKind::Comma | TokenKind::RBrace
            ),
            _ => false,
        }
    }

    fn parse_labeled_expr(
        &mut self,
        label: Option<String>,
        start: usize,
        origin: Option<Arc<MacroOrigin>>,
    ) -> Expr {
        if self.eat_kw("loop") {
            let body = self.parse_block();
            let end = self.prev_end(start);
            return Expr {
                kind: ExprKind::Loop { label, body },
                span: self.span_from(start, end),
                origin,
            };
        }
        if self.eat_kw("while") {
            if self.eat_kw("let") {
                let pat = self.parse_pattern();
                self.expect(&TokenKind::Eq, "`=`");
                let scrutinee = self.parse_expr(false);
                let body = self.parse_block();
                let end = self.prev_end(start);
                return Expr {
                    kind: ExprKind::WhileLet {
                        label,
                        pat,
                        scrutinee: Box::new(scrutinee),
                        body,
                    },
                    span: self.span_from(start, end),
                    origin,
                };
            }
            let cond = self.parse_expr(false);
            let body = self.parse_block();
            let end = self.prev_end(start);
            return Expr {
                kind: ExprKind::While {
                    label,
                    cond: Box::new(cond),
                    body,
                },
                span: self.span_from(start, end),
                origin,
            };
        }
        if self.eat_kw("for") {
            let pat = self.parse_pattern();
            if !self.eat_kw("in") {
                self.syntax_error(
                    "expected `in` in `for` loop",
                    self.cur_span(),
                    "write `for item in iterable { ... }`",
                );
            }
            let iter = self.parse_expr(false);
            let body = self.parse_block();
            let end = self.prev_end(start);
            return Expr {
                kind: ExprKind::For {
                    label,
                    pat,
                    iter: Box::new(iter),
                    body,
                },
                span: self.span_from(start, end),
                origin,
            };
        }
        let block = self.parse_block();
        let end = self.prev_end(start);
        Expr {
            kind: ExprKind::Block { label, block },
            span: self.span_from(start, end),
            origin,
        }
    }

    fn parse_if_expr(&mut self, start: usize, origin: Option<Arc<MacroOrigin>>) -> Expr {
        self.eat_kw("if");
        if self.eat_kw("let") {
            let pat = self.parse_pattern();
            self.expect(&TokenKind::Eq, "`=`");
            let scrutinee = self.parse_expr(false);
            let then_block = self.parse_block();
            let else_branch = if self.eat_kw("else") {
                if self.at_kw("if") {
                    let es = self.cur_span().start;
                    let eo = self.cur_origin();
                    Some(Box::new(self.parse_if_expr(es, eo)))
                } else {
                    let b = self.parse_block();
                    let sp = b.span.clone();
                    Some(Box::new(Expr {
                        kind: ExprKind::Block {
                            label: None,
                            block: b,
                        },
                        span: sp,
                        origin: origin.clone(),
                    }))
                }
            } else {
                None
            };
            let end = self.prev_end(start);
            return Expr {
                kind: ExprKind::IfLet {
                    pat,
                    scrutinee: Box::new(scrutinee),
                    then_block,
                    else_branch,
                },
                span: self.span_from(start, end),
                origin,
            };
        }

        let cond = self.parse_expr(false);
        let then_block = self.parse_block();
        let else_branch = if self.eat_kw("else") {
            if self.at_kw("if") {
                let es = self.cur_span().start;
                let eo = self.cur_origin();
                Some(Box::new(self.parse_if_expr(es, eo)))
            } else {
                let b = self.parse_block();
                let sp = b.span.clone();
                Some(Box::new(Expr {
                    kind: ExprKind::Block {
                        label: None,
                        block: b,
                    },
                    span: sp,
                    origin: origin.clone(),
                }))
            }
        } else {
            None
        };
        let end = self.prev_end(start);
        Expr {
            kind: ExprKind::If {
                cond: Box::new(cond),
                then_block,
                else_branch,
            },
            span: self.span_from(start, end),
            origin,
        }
    }

    fn parse_match_expr(&mut self, start: usize, origin: Option<Arc<MacroOrigin>>) -> Expr {
        self.eat_kw("match");
        let scrutinee = self.parse_expr(false);
        self.expect(&TokenKind::LBrace, "`{`");
        let mut arms = Vec::new();
        while !self.at_eof() && !self.at(&TokenKind::RBrace) {
            let before = self.pos;
            let astart = self.cur_span().start;
            let pat = self.parse_pattern();
            let guard = if self.eat_kw("if") {
                Some(self.parse_expr(true))
            } else {
                None
            };
            self.expect(&TokenKind::FatArrow, "`=>`");
            let body = self.parse_expr(true);
            let is_blk = expr_is_block_like(&body.kind);
            if !self.eat(&TokenKind::Comma) && !is_blk && !self.at(&TokenKind::RBrace) {
                self.syntax_error(
                    "expected `,` after match arm",
                    self.cur_span(),
                    "separate match arms with `,`",
                );
            }
            let aend = self.prev_end(astart);
            arms.push(MatchArm {
                pat,
                guard,
                body,
                span: self.span_from(astart, aend),
            });
            if self.pos == before && !self.at(&TokenKind::RBrace) {
                self.advance();
            }
        }
        self.expect(&TokenKind::RBrace, "`}`");
        let end = self.prev_end(start);
        Expr {
            kind: ExprKind::Match {
                scrutinee: Box::new(scrutinee),
                arms,
            },
            span: self.span_from(start, end),
            origin,
        }
    }

    fn parse_closure_expr(
        &mut self,
        start: usize,
        origin: Option<Arc<MacroOrigin>>,
        allow_struct: bool,
    ) -> Expr {
        let is_move = self.eat_kw("move");
        let mut params = Vec::new();
        if self.eat(&TokenKind::OrOr) {
            // zero-parameter closure `|| ...`
        } else {
            self.expect(&TokenKind::Pipe, "`|`");
            while !self.at_eof() && !self.at(&TokenKind::Pipe) {
                let pstart = self.cur_span().start;
                let pat = self.parse_pattern_mode(false);
                let ty = if self.eat(&TokenKind::Colon) {
                    Some(self.parse_type_expr())
                } else {
                    None
                };
                let pend = self.prev_end(pstart);
                params.push((pat, ty, self.span_from(pstart, pend)));
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::Pipe, "`|`");
        }
        let ret_ty = if self.eat(&TokenKind::Arrow) {
            Some(self.parse_type_expr())
        } else {
            None
        };
        let body = if ret_ty.is_some() {
            let b = self.parse_block();
            let sp = b.span.clone();
            Expr {
                kind: ExprKind::Block {
                    label: None,
                    block: b,
                },
                span: sp,
                origin: origin.clone(),
            }
        } else {
            self.parse_expr(allow_struct)
        };
        let end = self.prev_end(start);
        Expr {
            kind: ExprKind::Closure {
                is_move,
                params,
                ret_ty,
                body: Box::new(body),
            },
            span: self.span_from(start, end),
            origin,
        }
    }
}

// --- max_parse_depth ---
const MAX_PARSE_DEPTH: usize = 96;

pub fn parse_file(
    file: &str,
    tokens: Vec<Token>,
    limits: DiagnosticLimits,
    bag: &mut DiagnosticBag,
) -> CrateFile {
    let mut p = Parser {
        file: file.to_owned(),
        tokens,
        pos: 0,
        pending_gt: false,
        depth: DepthGuard::new(MAX_PARSE_DEPTH),
        recovery_steps: 0,
        max_recovery_steps: limits.max_recovery_steps,
        bag,
    };
    p.parse_crate_file()
}

struct Parser<'a> {
    file: String,
    tokens: Vec<Token>,
    pos: usize,
    pending_gt: bool,
    depth: DepthGuard,
    recovery_steps: usize,
    max_recovery_steps: usize,
    bag: &'a mut DiagnosticBag,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().expect("tokens has Eof"))
    }

    fn peek_n(&self, offset: usize) -> &Token {
        self.tokens
            .get(self.pos + offset)
            .unwrap_or_else(|| self.tokens.last().expect("tokens has Eof"))
    }

    fn cur_span(&self) -> SourceSpan {
        self.peek().span.clone()
    }

    fn cur_origin(&self) -> Option<Arc<MacroOrigin>> {
        self.peek().origin.clone()
    }

    fn at_eof(&self) -> bool {
        !self.pending_gt && matches!(self.peek().kind, TokenKind::Eof)
    }

    fn at(&self, kind: &TokenKind) -> bool {
        if self.pending_gt {
            return matches!(kind, TokenKind::Gt);
        }
        &self.peek().kind == kind
    }

    fn at_kw(&self, kw: &str) -> bool {
        !self.pending_gt && self.peek().is_kw(kw)
    }

    fn advance(&mut self) -> Token {
        if self.pending_gt {
            self.pending_gt = false;
            let sp = self.cur_span();
            return Token {
                kind: TokenKind::Gt,
                span: sp,
                origin: self.cur_origin(),
            };
        }
        let tok = self.peek().clone();
        if !matches!(tok.kind, TokenKind::Eof) {
            self.pos += 1;
        }
        tok
    }

    fn eat(&mut self, kind: &TokenKind) -> bool {
        if self.at(kind) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn eat_kw(&mut self, kw: &str) -> bool {
        if self.at_kw(kw) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn eat_gt_in_generics(&mut self) -> bool {
        if self.pending_gt {
            self.pending_gt = false;
            return true;
        }
        match self.peek().kind {
            TokenKind::Gt => {
                self.advance();
                true
            }
            TokenKind::Shr => {
                self.pos += 1;
                self.pending_gt = true;
                true
            }
            _ => false,
        }
    }

    fn expect(&mut self, kind: &TokenKind, expected_desc: &str) -> bool {
        if self.eat(kind) {
            true
        } else {
            self.syntax_error(
                format!(
                    "expected {expected_desc}, found `{}`",
                    self.peek().display_text()
                ),
                self.cur_span(),
                format!("insert {expected_desc} here"),
            );
            false
        }
    }

    fn expect_ident(&mut self, desc: &str) -> Option<(String, SourceSpan)> {
        if !self.pending_gt {
            if let TokenKind::Ident(ref name) = self.peek().kind {
                let n = name.clone();
                let sp = self.cur_span();
                self.advance();
                return Some((n, sp));
            }
        }
        self.syntax_error(
            format!("expected {desc}, found `{}`", self.peek().display_text()),
            self.cur_span(),
            format!("provide a valid identifier for {desc}"),
        );
        None
    }

    fn syntax_error(&mut self, msg: impl Into<String>, span: SourceSpan, help: impl Into<String>) {
        let origin = self.cur_origin();
        let mut d = Diagnostic::user_source_with_span("E-RUST-SYNTAX", "parse", msg, span, help);
        if let Some(orig) = origin {
            d.related.push(
                RelatedSpan::new(
                    orig.def_span.file.clone(),
                    orig.def_span.start,
                    orig.def_span.end,
                    format!("in expansion of macro `{}`", orig.macro_name),
                )
                .with_kind("macro_expansion"),
            );
        }
        self.bag.push_boxed(d);
    }

    fn recover_to_item_boundary(&mut self) {
        self.pending_gt = false;
        let mut steps = 0;
        while !self.at_eof() && self.recovery_steps < self.max_recovery_steps && steps < 64 {
            if matches!(
                self.peek().kind,
                TokenKind::Semi | TokenKind::RBrace | TokenKind::Pound
            ) || self.is_item_start()
            {
                if matches!(self.peek().kind, TokenKind::Semi | TokenKind::RBrace) {
                    self.advance();
                }
                break;
            }
            self.advance();
            steps += 1;
            self.recovery_steps += 1;
        }
    }

    fn recover_to_stmt_boundary(&mut self) {
        self.pending_gt = false;
        let mut steps = 0;
        while !self.at_eof() && self.recovery_steps < self.max_recovery_steps && steps < 64 {
            if matches!(self.peek().kind, TokenKind::Semi | TokenKind::RBrace) {
                if self.peek().kind == TokenKind::Semi {
                    self.advance();
                }
                break;
            }
            self.advance();
            steps += 1;
            self.recovery_steps += 1;
        }
    }

    fn depth_enter_or_error(&mut self) -> bool {
        if !self.depth.enter() {
            self.syntax_error(
                "nesting depth exceeds parser recursion limit",
                self.cur_span(),
                "simplify deeply nested expressions, types, or blocks",
            );
            return false;
        }
        true
    }

    fn is_item_start(&self) -> bool {
        if self.pending_gt {
            return false;
        }
        match &self.peek().kind {
            TokenKind::Ident(s) => matches!(
                s.as_str(),
                "pub"
                    | "fn"
                    | "struct"
                    | "enum"
                    | "trait"
                    | "impl"
                    | "type"
                    | "const"
                    | "static"
                    | "mod"
                    | "use"
                    | "extern"
                    | "unsafe"
                    | "async"
                    | "union"
            ),
            _ => false,
        }
    }

    fn parse_crate_file(&mut self) -> CrateFile {
        let mut inner_attrs = Vec::new();
        while self.at(&TokenKind::Pound) && self.peek_n(1).kind == TokenKind::Bang {
            if let Some(a) = self.parse_attr(true) {
                inner_attrs.push(a);
            } else {
                break;
            }
        }
        let mut items = Vec::new();
        while !self.at_eof() {
            let before = self.pos;
            if let Some(item) = self.parse_item() {
                if !is_cfg_test_disabled(&item.attrs) {
                    items.push(item);
                }
            }
            if self.pos == before && !self.at_eof() {
                self.advance();
            }
        }
        CrateFile {
            file: self.file.clone(),
            inner_attrs,
            items,
        }
    }
}

// --- parse_call_args ---
impl<'a> Parser<'a> {
    fn parse_call_args(&mut self) -> Vec<Expr> {
        let mut args = Vec::new();
        while !self.at_eof() && !self.at(&TokenKind::RParen) {
            args.push(self.parse_expr(true));
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RParen, "`)`");
        args
    }
}

// --- parse_enum_item ---
impl<'a> Parser<'a> {
    fn parse_enum_item(&mut self) -> Option<EnumItem> {
        let start = self.cur_span().start;
        self.eat_kw("enum");
        let (name, _) = self.expect_ident("enum name")?;
        let mut generics = self.parse_generics();
        generics.where_clause = self.parse_where_clause();
        if !self.expect(&TokenKind::LBrace, "`{`") {
            return None;
        }
        let mut variants = Vec::new();
        while !self.at_eof() && !self.at(&TokenKind::RBrace) {
            let _attrs = self.parse_outer_attrs();
            let vstart = self.cur_span().start;
            let Some((vname, _)) = self.expect_ident("enum variant name") else {
                self.recover_to_stmt_boundary();
                break;
            };
            let vkind = if self.eat(&TokenKind::LParen) {
                let mut tys = Vec::new();
                while !self.at_eof() && !self.at(&TokenKind::RParen) {
                    tys.push(self.parse_type_expr());
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RParen, "`)`");
                VariantKind::Tuple(tys)
            } else if self.eat(&TokenKind::LBrace) {
                let mut fields = Vec::new();
                while !self.at_eof() && !self.at(&TokenKind::RBrace) {
                    let _fattrs = self.parse_outer_attrs();
                    let fstart = self.cur_span().start;
                    let fvis = self.parse_visibility();
                    let Some((fname, _)) = self.expect_ident("variant field name") else {
                        break;
                    };
                    self.expect(&TokenKind::Colon, "`:`");
                    let fty = self.parse_type_expr();
                    let fend = self.prev_end(fstart);
                    fields.push(FieldDef {
                        vis: fvis,
                        name: fname,
                        ty: fty,
                        span: self.span_from(fstart, fend),
                    });
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RBrace, "`}`");
                VariantKind::Struct(fields)
            } else {
                VariantKind::Unit
            };
            let discriminant = if self.eat(&TokenKind::Eq) {
                Some(self.parse_expr(true))
            } else {
                None
            };
            let vend = self.prev_end(vstart);
            variants.push(VariantDef {
                name: vname,
                kind: vkind,
                discriminant,
                span: self.span_from(vstart, vend),
            });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RBrace, "`}`");
        let end = self.prev_end(start);
        Some(EnumItem {
            name,
            generics,
            variants,
            span: self.span_from(start, end),
        })
    }

    fn parse_trait_item(&mut self) -> Option<TraitItem> {
        let start = self.cur_span().start;
        self.eat_kw("trait");
        let (name, _) = self.expect_ident("trait name")?;
        let mut generics = self.parse_generics();
        let supertraits = if self.eat(&TokenKind::Colon) {
            self.parse_type_bounds()
        } else {
            Vec::new()
        };
        generics.where_clause = self.parse_where_clause();
        if !self.expect(&TokenKind::LBrace, "`{`") {
            return None;
        }
        let mut assoc_types = Vec::new();
        let mut methods = Vec::new();
        while !self.at_eof() && !self.at(&TokenKind::RBrace) {
            let before = self.pos;
            let _attrs = self.parse_outer_attrs();
            if self.eat_kw("type") {
                let astart = self.cur_span().start;
                if let Some((aname, _)) = self.expect_ident("associated type name") {
                    let bounds = if self.eat(&TokenKind::Colon) {
                        self.parse_type_bounds()
                    } else {
                        Vec::new()
                    };
                    let default = if self.eat(&TokenKind::Eq) {
                        Some(self.parse_type_expr())
                    } else {
                        None
                    };
                    self.expect(&TokenKind::Semi, "`;`");
                    let aend = self.prev_end(astart);
                    assoc_types.push(AssocTypeDecl {
                        name: aname,
                        bounds,
                        default,
                        span: self.span_from(astart, aend),
                    });
                }
            } else if self.eat_kw("const") {
                let _ = self.expect_ident("associated const name");
                let _ = self.eat(&TokenKind::Colon);
                let _ = self.parse_type_expr();
                if self.eat(&TokenKind::Eq) {
                    let _ = self.parse_expr(true);
                }
                self.expect(&TokenKind::Semi, "`;`");
            } else if self.at_fn_start() {
                if let Some(m) = self.parse_fn_item(false) {
                    methods.push(m);
                }
            } else {
                self.syntax_error(
                    format!(
                        "unexpected token `{}` inside trait block",
                        self.peek().display_text()
                    ),
                    self.cur_span(),
                    "declare trait methods or associated types",
                );
                self.recover_to_stmt_boundary();
            }
            if self.pos == before && !self.at(&TokenKind::RBrace) {
                self.advance();
            }
        }
        self.expect(&TokenKind::RBrace, "`}`");
        let end = self.prev_end(start);
        Some(TraitItem {
            name,
            generics,
            supertraits,
            assoc_types,
            methods,
            span: self.span_from(start, end),
        })
    }

    fn parse_impl_item(&mut self) -> Option<ImplItem> {
        let start = self.cur_span().start;
        self.eat_kw("impl");
        let mut generics = self.parse_generics();
        let first_ty = self.parse_type_expr();
        let (trait_ref, self_ty) = if self.eat_kw("for") {
            let tr = match first_ty.kind {
                TypeExprKind::Path(tp) => Some(tp),
                _ => {
                    self.syntax_error(
                        "expected trait path before `for` in `impl` header",
                        first_ty.span.clone(),
                        "write `impl TraitName for TypeName { ... }`",
                    );
                    None
                }
            };
            (tr, self.parse_type_expr())
        } else {
            (None, first_ty)
        };
        generics.where_clause = self.parse_where_clause();
        if !self.expect(&TokenKind::LBrace, "`{`") {
            return None;
        }
        let mut items = Vec::new();
        while !self.at_eof() && !self.at(&TokenKind::RBrace) {
            let before = self.pos;
            let attrs = self.parse_outer_attrs();
            let ivis = self.parse_visibility();
            if self.eat_kw("type") {
                let astart = self.cur_span().start;
                if let Some((aname, _)) = self.expect_ident("associated type name") {
                    self.expect(&TokenKind::Eq, "`=`");
                    let ty = self.parse_type_expr();
                    self.expect(&TokenKind::Semi, "`;`");
                    let aend = self.prev_end(astart);
                    if !is_cfg_test_disabled(&attrs) {
                        items.push(ImplAssocItem::TypeAlias {
                            name: aname,
                            ty,
                            span: self.span_from(astart, aend),
                        });
                    }
                }
            } else if self.at_kw("const") && !self.peek_n(1).is_kw("fn") {
                let cstart = self.cur_span().start;
                self.advance();
                if let Some((cname, _)) = self.expect_ident("associated const name") {
                    self.expect(&TokenKind::Colon, "`:`");
                    let ty = self.parse_type_expr();
                    self.expect(&TokenKind::Eq, "`=`");
                    let expr = self.parse_expr(true);
                    self.expect(&TokenKind::Semi, "`;`");
                    let cend = self.prev_end(cstart);
                    if !is_cfg_test_disabled(&attrs) {
                        items.push(ImplAssocItem::Const {
                            name: cname,
                            ty,
                            expr,
                            span: self.span_from(cstart, cend),
                        });
                    }
                }
            } else if self.at_fn_start() {
                if let Some(func) = self.parse_fn_item(true) {
                    if !is_cfg_test_disabled(&attrs) {
                        items.push(ImplAssocItem::Fn(func, ivis));
                    }
                }
            } else {
                self.syntax_error(
                    format!(
                        "unexpected token `{}` inside impl block",
                        self.peek().display_text()
                    ),
                    self.cur_span(),
                    "declare methods, associated types, or associated constants in `impl`",
                );
                self.recover_to_stmt_boundary();
            }
            if self.pos == before && !self.at(&TokenKind::RBrace) {
                self.advance();
            }
        }
        self.expect(&TokenKind::RBrace, "`}`");
        let end = self.prev_end(start);
        Some(ImplItem {
            generics,
            trait_ref,
            self_ty,
            items,
            span: self.span_from(start, end),
        })
    }

    fn parse_type_expr(&mut self) -> TypeExpr {
        let start = self.cur_span().start;
        if !self.depth_enter_or_error() {
            return TypeExpr {
                kind: TypeExprKind::Infer,
                span: self.cur_span(),
            };
        }
        let res = self.parse_type_expr_inner(start);
        self.depth.leave();
        res
    }
}

// --- parse_expr_bp ---
impl<'a> Parser<'a> {
    fn parse_expr_bp(&mut self, min_bp: u8, allow_struct: bool) -> Expr {
        if !self.depth_enter_or_error() {
            return Expr {
                kind: ExprKind::Error,
                span: self.cur_span(),
                origin: self.cur_origin(),
            };
        }
        let mut lhs = self.parse_prefix_expr(allow_struct);

        loop {
            // Postfix / infix operators
            if self.at(&TokenKind::Question) {
                let start = lhs.span.start;
                let origin = lhs.origin.clone().or_else(|| self.cur_origin());
                self.advance();
                let end = self.prev_end(start);
                lhs = Expr {
                    kind: ExprKind::Try(Box::new(lhs)),
                    span: self.span_from(start, end),
                    origin,
                };
                continue;
            }
            if self.at(&TokenKind::Dot) {
                let start = lhs.span.start;
                let origin = lhs.origin.clone().or_else(|| self.cur_origin());
                self.advance();
                if self.eat_kw("await") {
                    let end = self.prev_end(start);
                    lhs = Expr {
                        kind: ExprKind::Await(Box::new(lhs)),
                        span: self.span_from(start, end),
                        origin,
                    };
                    continue;
                }
                if let TokenKind::IntLit { value, .. } = self.peek().kind.clone() {
                    self.advance();
                    let end = self.prev_end(start);
                    lhs = Expr {
                        kind: ExprKind::TupleIndex {
                            receiver: Box::new(lhs),
                            index: value as usize,
                        },
                        span: self.span_from(start, end),
                        origin,
                    };
                    continue;
                }
                if let Some((name, mspan)) = self.expect_ident("field or method name") {
                    let turbofish = if self.at(&TokenKind::ColonColon)
                        && self.peek_n(1).kind == TokenKind::Lt
                    {
                        self.advance();
                        self.parse_generic_args()
                    } else {
                        Vec::new()
                    };
                    if self.eat(&TokenKind::LParen) {
                        let args = self.parse_call_args();
                        let end = self.prev_end(start);
                        lhs = Expr {
                            kind: ExprKind::MethodCall {
                                receiver: Box::new(lhs),
                                method: name,
                                turbofish,
                                args,
                                method_span: mspan,
                            },
                            span: self.span_from(start, end),
                            origin,
                        };
                    } else {
                        let end = self.prev_end(start);
                        lhs = Expr {
                            kind: ExprKind::Field {
                                receiver: Box::new(lhs),
                                field: name,
                            },
                            span: self.span_from(start, end),
                            origin,
                        };
                    }
                }
                continue;
            }
            if self.at(&TokenKind::LParen) && !expr_is_block_like(&lhs.kind) {
                let start = lhs.span.start;
                let origin = lhs.origin.clone().or_else(|| self.cur_origin());
                self.advance();
                let args = self.parse_call_args();
                let end = self.prev_end(start);
                lhs = Expr {
                    kind: ExprKind::Call {
                        callee: Box::new(lhs),
                        args,
                    },
                    span: self.span_from(start, end),
                    origin,
                };
                continue;
            }
            if self.at(&TokenKind::LBracket) && !expr_is_block_like(&lhs.kind) {
                let start = lhs.span.start;
                let origin = lhs.origin.clone().or_else(|| self.cur_origin());
                self.advance();
                let idx = self.parse_expr(true);
                self.expect(&TokenKind::RBracket, "`]`");
                let end = self.prev_end(start);
                lhs = Expr {
                    kind: ExprKind::Index {
                        receiver: Box::new(lhs),
                        index: Box::new(idx),
                    },
                    span: self.span_from(start, end),
                    origin,
                };
                continue;
            }

            // Rust statement-boundary rule: after a block-like expression (`if`/`match`/
            // `loop`/`while`/`for`/block), infix operators and casts do NOT continue the
            // expression — a following operator starts a new expression/statement.
            if expr_is_block_like(&lhs.kind) {
                break;
            }

            // `as Type` cast (precedence 22)
            if self.at_kw("as") && min_bp <= 22 {
                let start = lhs.span.start;
                let origin = lhs.origin.clone().or_else(|| self.cur_origin());
                self.advance();
                let ty = self.parse_type_expr();
                let end = self.prev_end(start);
                lhs = Expr {
                    kind: ExprKind::Cast {
                        expr: Box::new(lhs),
                        ty,
                    },
                    span: self.span_from(start, end),
                    origin,
                };
                continue;
            }

            // Range operators `..` / `..=` (precedence 4)
            if (self.at(&TokenKind::DotDot) || self.at(&TokenKind::DotDotEq)) && min_bp <= 4 {
                let start = lhs.span.start;
                let origin = lhs.origin.clone().or_else(|| self.cur_origin());
                let inclusive = self.at(&TokenKind::DotDotEq);
                self.advance();
                let end_expr = if self.can_start_expr() {
                    Some(Box::new(self.parse_expr_bp(5, allow_struct)))
                } else {
                    None
                };
                let end = self.prev_end(start);
                lhs = Expr {
                    kind: ExprKind::Range {
                        start: Some(Box::new(lhs)),
                        end: end_expr,
                        inclusive,
                    },
                    span: self.span_from(start, end),
                    origin,
                };
                continue;
            }

            // Assignment operators (right-associative, precedence 2)
            if let Some(assign_op) = self.peek_assign_op() {
                if min_bp <= 2 {
                    let start = lhs.span.start;
                    let origin = lhs.origin.clone().or_else(|| self.cur_origin());
                    self.advance();
                    let rhs = self.parse_expr_bp(2, allow_struct);
                    let end = self.prev_end(start);
                    lhs = Expr {
                        kind: ExprKind::Assign {
                            op: assign_op,
                            lhs: Box::new(lhs),
                            rhs: Box::new(rhs),
                        },
                        span: self.span_from(start, end),
                        origin,
                    };
                    continue;
                }
            }

            // Standard binary operators
            let Some((op, l_bp, r_bp)) = self.peek_bin_op() else {
                break;
            };
            if l_bp < min_bp {
                break;
            }
            let start = lhs.span.start;
            let origin = lhs.origin.clone().or_else(|| self.cur_origin());
            self.advance();
            let rhs = self.parse_expr_bp(r_bp, allow_struct);
            let end = self.prev_end(start);
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: self.span_from(start, end),
                origin,
            };
        }

        self.depth.leave();
        lhs
    }

    fn peek_assign_op(&self) -> Option<Option<BinOp>> {
        if self.pending_gt {
            return None;
        }
        match self.peek().kind {
            TokenKind::Eq => Some(None),
            TokenKind::PlusEq => Some(Some(BinOp::Add)),
            TokenKind::MinusEq => Some(Some(BinOp::Sub)),
            TokenKind::StarEq => Some(Some(BinOp::Mul)),
            TokenKind::SlashEq => Some(Some(BinOp::Div)),
            TokenKind::PercentEq => Some(Some(BinOp::Rem)),
            TokenKind::AmpEq => Some(Some(BinOp::BitAnd)),
            TokenKind::PipeEq => Some(Some(BinOp::BitOr)),
            TokenKind::CaretEq => Some(Some(BinOp::BitXor)),
            TokenKind::ShlEq => Some(Some(BinOp::Shl)),
            TokenKind::ShrEq => Some(Some(BinOp::Shr)),
            _ => None,
        }
    }

    fn peek_bin_op(&self) -> Option<(BinOp, u8, u8)> {
        if self.pending_gt {
            return None;
        }
        let (op, prec) = match self.peek().kind {
            TokenKind::OrOr => (BinOp::Or, 6),
            TokenKind::AndAnd => (BinOp::And, 8),
            TokenKind::EqEq => (BinOp::Eq, 10),
            TokenKind::NotEq => (BinOp::Ne, 10),
            TokenKind::Lt => (BinOp::Lt, 10),
            TokenKind::Le => (BinOp::Le, 10),
            TokenKind::Gt => (BinOp::Gt, 10),
            TokenKind::Ge => (BinOp::Ge, 10),
            TokenKind::Pipe => (BinOp::BitOr, 12),
            TokenKind::Caret => (BinOp::BitXor, 14),
            TokenKind::Amp => (BinOp::BitAnd, 16),
            TokenKind::Shl => (BinOp::Shl, 18),
            TokenKind::Shr => (BinOp::Shr, 18),
            TokenKind::Plus => (BinOp::Add, 20),
            TokenKind::Minus => (BinOp::Sub, 20),
            TokenKind::Star => (BinOp::Mul, 24),
            TokenKind::Slash => (BinOp::Div, 24),
            TokenKind::Percent => (BinOp::Rem, 24),
            _ => return None,
        };
        Some((op, prec, prec + 1))
    }

    fn can_start_expr(&self) -> bool {
        if self.at_eof() {
            return false;
        }
        !matches!(
            self.peek().kind,
            TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::RBrace
                | TokenKind::Comma
                | TokenKind::Semi
                | TokenKind::Colon
                | TokenKind::FatArrow
                | TokenKind::Eq
        )
    }
}

// --- parse_fn_item ---
impl<'a> Parser<'a> {
    fn parse_fn_item(&mut self, require_body: bool) -> Option<FnItem> {
        let start = self.cur_span().start;
        let mut is_const = false;
        let mut is_async = false;
        let mut is_unsafe = false;
        let mut is_extern = false;
        loop {
            if self.eat_kw("const") {
                is_const = true;
            } else if self.eat_kw("async") {
                is_async = true;
            } else if self.eat_kw("unsafe") {
                is_unsafe = true;
            } else if self.eat_kw("extern") {
                is_extern = true;
                if matches!(self.peek().kind, TokenKind::StrLit(_)) {
                    self.advance();
                }
            } else {
                break;
            }
        }
        if !self.eat_kw("fn") {
            return None;
        }
        let (name, _) = self.expect_ident("function name")?;
        let mut generics = self.parse_generics();
        self.expect(&TokenKind::LParen, "`(`");
        let mut params = Vec::new();
        while !self.at_eof() && !self.at(&TokenKind::RParen) {
            if let Some(p) = self.parse_fn_param() {
                params.push(p);
            } else {
                break;
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RParen, "`)`");
        let ret_ty = if self.eat(&TokenKind::Arrow) {
            Some(self.parse_type_expr())
        } else {
            None
        };
        generics.where_clause = self.parse_where_clause();
        let sig_end = self.prev_end(start);
        let sig_span = self.span_from(start, sig_end);

        let body = if self.at(&TokenKind::LBrace) {
            Some(self.parse_block())
        } else if self.eat(&TokenKind::Semi) {
            None
        } else {
            if require_body {
                self.syntax_error(
                    "expected `{` for function body",
                    self.cur_span(),
                    "provide a `{ ... }` function body",
                );
            }
            None
        };
        let end = self.prev_end(start);
        Some(FnItem {
            name,
            is_const,
            is_async,
            is_unsafe,
            is_extern,
            generics,
            params,
            ret_ty,
            body,
            sig_span,
            span: self.span_from(start, end),
        })
    }

    fn parse_fn_param(&mut self) -> Option<FnParam> {
        let start = self.cur_span().start;
        // `&self`, `&'a self`, `&mut self`, `&'a mut self`
        if self.at(&TokenKind::Amp) {
            let mut look = 1;
            if matches!(self.peek_n(look).kind, TokenKind::Lifetime(_)) {
                look += 1;
            }
            if self.peek_n(look).is_kw("mut") {
                look += 1;
            }
            if self.peek_n(look).is_kw("self") {
                self.advance();
                let lifetime = if let TokenKind::Lifetime(lt) = self.peek().kind.clone() {
                    self.advance();
                    Some(lt)
                } else {
                    None
                };
                let is_mut = self.eat_kw("mut");
                self.advance(); // `self`
                let end = self.prev_end(start);
                let sp = self.span_from(start, end);
                let self_ty = TypeExpr {
                    kind: TypeExprKind::Ref {
                        lifetime,
                        mutable: is_mut,
                        inner: Box::new(TypeExpr {
                            kind: TypeExprKind::Path(TypePath {
                                segments: vec![PathSegment {
                                    name: "Self".to_owned(),
                                    args: Vec::new(),
                                    span: sp.clone(),
                                }],
                                span: sp.clone(),
                            }),
                            span: sp.clone(),
                        }),
                    },
                    span: sp.clone(),
                };
                return Some(FnParam {
                    pat: Pattern {
                        kind: PatternKind::Binding {
                            by_ref: false,
                            mutable: false,
                            mut_span: None,
                            name: "self".to_owned(),
                            subpat: None,
                        },
                        span: sp.clone(),
                    },
                    ty: self_ty,
                    is_self: true,
                    self_kind: Some(SelfKind::Ref { is_mut }),
                    span: sp,
                });
            }
        }
        // `self` / `mut self` / `self: Type`
        if self.at_kw("self") || (self.at_kw("mut") && self.peek_n(1).is_kw("self")) {
            let mut_span = if self.at_kw("mut") {
                let ms = self.cur_span();
                self.advance();
                Some(ms)
            } else {
                None
            };
            let is_mut = mut_span.is_some();
            self.advance(); // `self`
            let ty = if self.eat(&TokenKind::Colon) {
                self.parse_type_expr()
            } else {
                let end = self.prev_end(start);
                let sp = self.span_from(start, end);
                TypeExpr {
                    kind: TypeExprKind::Path(TypePath {
                        segments: vec![PathSegment {
                            name: "Self".to_owned(),
                            args: Vec::new(),
                            span: sp.clone(),
                        }],
                        span: sp.clone(),
                    }),
                    span: sp,
                }
            };
            let end = self.prev_end(start);
            let sp = self.span_from(start, end);
            return Some(FnParam {
                pat: Pattern {
                    kind: PatternKind::Binding {
                        by_ref: false,
                        mutable: is_mut,
                        mut_span,
                        name: "self".to_owned(),
                        subpat: None,
                    },
                    span: sp.clone(),
                },
                ty,
                is_self: true,
                self_kind: Some(SelfKind::Value { is_mut }),
                span: sp,
            });
        }

        let pat = self.parse_pattern();
        self.expect(&TokenKind::Colon, "`:`");
        let ty = self.parse_type_expr();
        let end = self.prev_end(start);
        Some(FnParam {
            pat,
            ty,
            is_self: false,
            self_kind: None,
            span: self.span_from(start, end),
        })
    }

    fn parse_struct_item(&mut self) -> Option<StructItem> {
        let start = self.cur_span().start;
        self.eat_kw("struct");
        let (name, _) = self.expect_ident("struct name")?;
        let mut generics = self.parse_generics();
        generics.where_clause = self.parse_where_clause();
        let kind = if self.eat(&TokenKind::LBrace) {
            let mut fields = Vec::new();
            while !self.at_eof() && !self.at(&TokenKind::RBrace) {
                let _attrs = self.parse_outer_attrs();
                let fstart = self.cur_span().start;
                let fvis = self.parse_visibility();
                let Some((fname, _)) = self.expect_ident("struct field name") else {
                    self.recover_to_stmt_boundary();
                    break;
                };
                self.expect(&TokenKind::Colon, "`:`");
                let fty = self.parse_type_expr();
                let fend = self.prev_end(fstart);
                fields.push(FieldDef {
                    vis: fvis,
                    name: fname,
                    ty: fty,
                    span: self.span_from(fstart, fend),
                });
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::RBrace, "`}`");
            StructKind::Named(fields)
        } else if self.eat(&TokenKind::LParen) {
            let mut fields = Vec::new();
            while !self.at_eof() && !self.at(&TokenKind::RParen) {
                let _attrs = self.parse_outer_attrs();
                let fstart = self.cur_span().start;
                let fvis = self.parse_visibility();
                let fty = self.parse_type_expr();
                let fend = self.prev_end(fstart);
                fields.push(TupleFieldDef {
                    vis: fvis,
                    ty: fty,
                    span: self.span_from(fstart, fend),
                });
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::RParen, "`)`");
            if generics.where_clause.is_empty() {
                generics.where_clause = self.parse_where_clause();
            }
            self.expect(&TokenKind::Semi, "`;`");
            StructKind::Tuple(fields)
        } else {
            self.expect(&TokenKind::Semi, "`;` or `{`");
            StructKind::Unit
        };
        let end = self.prev_end(start);
        Some(StructItem {
            name,
            generics,
            kind,
            span: self.span_from(start, end),
        })
    }
}

// --- parse_item_after_attrs ---
impl<'a> Parser<'a> {
    fn parse_item_after_attrs(
        &mut self,
        attrs: Vec<Attr>,
        start: usize,
        origin: Option<Arc<MacroOrigin>>,
    ) -> Option<Item> {
        let vis = self.parse_visibility();

        if self.eat_kw("mod") {
            let (name, _) = self.expect_ident("module name")?;
            if self.eat(&TokenKind::Semi) {
                let end = self.prev_end(start);
                return Some(Item {
                    attrs,
                    vis,
                    kind: ItemKind::Mod { name, items: None },
                    span: self.span_from(start, end),
                    origin,
                });
            }
            if self.expect(&TokenKind::LBrace, "`{` or `;`") {
                let mut inner_items = Vec::new();
                while !self.at_eof() && !self.at(&TokenKind::RBrace) {
                    let before = self.pos;
                    if let Some(it) = self.parse_item() {
                        if !is_cfg_test_disabled(&it.attrs) {
                            inner_items.push(it);
                        }
                    }
                    if self.pos == before && !self.at(&TokenKind::RBrace) {
                        self.advance();
                    }
                }
                self.expect(&TokenKind::RBrace, "`}`");
                let end = self.prev_end(start);
                return Some(Item {
                    attrs,
                    vis,
                    kind: ItemKind::Mod {
                        name,
                        items: Some(inner_items),
                    },
                    span: self.span_from(start, end),
                    origin,
                });
            }
            return None;
        }

        if self.eat_kw("use") {
            let tree = self.parse_use_tree()?;
            self.expect(&TokenKind::Semi, "`;`");
            let end = self.prev_end(start);
            return Some(Item {
                attrs,
                vis,
                kind: ItemKind::Use(tree),
                span: self.span_from(start, end),
                origin,
            });
        }

        if self.at_kw("extern") && self.peek_n(1).is_kw("crate") {
            self.advance();
            self.advance();
            let (name, _) = self.expect_ident("crate name")?;
            let alias = if self.eat_kw("as") {
                self.expect_ident("crate alias").map(|(a, _)| a)
            } else {
                None
            };
            self.expect(&TokenKind::Semi, "`;`");
            let end = self.prev_end(start);
            return Some(Item {
                attrs,
                vis,
                kind: ItemKind::ExternCrate { name, alias },
                span: self.span_from(start, end),
                origin,
            });
        }

        if self.eat_kw("union") {
            let _ = self.expect_ident("union name");
            let _ = self.parse_generics();
            let _ = self.parse_where_clause();
            if self.at(&TokenKind::LBrace) {
                self.skip_balanced_group();
            }
            let end = self.prev_end(start);
            return Some(Item {
                attrs,
                vis,
                kind: ItemKind::Unsupported {
                    reason: "`union` untagged memory access is outside the Safe Rust 2024 specification (recognized_unsupported)".to_owned(),
                },
                span: self.span_from(start, end),
                origin,
            });
        }

        if self.at_kw("struct") {
            let st = self.parse_struct_item()?;
            let span = st.span.clone();
            return Some(Item {
                attrs,
                vis,
                kind: ItemKind::Struct(st),
                span,
                origin,
            });
        }

        if self.at_kw("enum") {
            let en = self.parse_enum_item()?;
            let span = en.span.clone();
            return Some(Item {
                attrs,
                vis,
                kind: ItemKind::Enum(en),
                span,
                origin,
            });
        }

        if self.at_kw("trait") || (self.at_kw("unsafe") && self.peek_n(1).is_kw("trait")) {
            let is_unsafe = self.eat_kw("unsafe");
            let tr = self.parse_trait_item()?;
            let span = tr.span.clone();
            if is_unsafe {
                return Some(Item {
                    attrs,
                    vis,
                    kind: ItemKind::Unsupported {
                        reason: "`unsafe trait` is outside the Safe Rust 2024 specification (recognized_unsupported)".to_owned(),
                    },
                    span,
                    origin,
                });
            }
            return Some(Item {
                attrs,
                vis,
                kind: ItemKind::Trait(tr),
                span,
                origin,
            });
        }

        if self.at_kw("impl") || (self.at_kw("unsafe") && self.peek_n(1).is_kw("impl")) {
            let is_unsafe = self.eat_kw("unsafe");
            let imp = self.parse_impl_item()?;
            let span = imp.span.clone();
            if is_unsafe {
                return Some(Item {
                    attrs,
                    vis,
                    kind: ItemKind::Unsupported {
                        reason: "`unsafe impl` is outside the Safe Rust 2024 specification (recognized_unsupported)".to_owned(),
                    },
                    span,
                    origin,
                });
            }
            return Some(Item {
                attrs,
                vis,
                kind: ItemKind::Impl(imp),
                span,
                origin,
            });
        }

        if self.eat_kw("type") {
            let (name, _) = self.expect_ident("type alias name")?;
            let mut generics = self.parse_generics();
            generics.where_clause = self.parse_where_clause();
            let ty = if self.eat(&TokenKind::Eq) {
                Some(self.parse_type_expr())
            } else {
                None
            };
            self.expect(&TokenKind::Semi, "`;`");
            let end = self.prev_end(start);
            return Some(Item {
                attrs,
                vis,
                kind: ItemKind::TypeAlias { name, generics, ty },
                span: self.span_from(start, end),
                origin,
            });
        }

        if self.at_kw("const") && !self.peek_n(1).is_kw("fn") && !self.peek_n(1).is_kw("unsafe") {
            self.advance();
            let (name, _) = self.expect_ident("constant name")?;
            self.expect(&TokenKind::Colon, "`:`");
            let ty = self.parse_type_expr();
            let expr = if self.eat(&TokenKind::Eq) {
                Some(self.parse_expr(true))
            } else {
                None
            };
            self.expect(&TokenKind::Semi, "`;`");
            let end = self.prev_end(start);
            return Some(Item {
                attrs,
                vis,
                kind: ItemKind::Const { name, ty, expr },
                span: self.span_from(start, end),
                origin,
            });
        }

        if self.eat_kw("static") {
            let is_mut = self.eat_kw("mut");
            let (name, _) = self.expect_ident("static name")?;
            self.expect(&TokenKind::Colon, "`:`");
            let ty = self.parse_type_expr();
            self.expect(&TokenKind::Eq, "`=`");
            let expr = self.parse_expr(true);
            self.expect(&TokenKind::Semi, "`;`");
            let end = self.prev_end(start);
            return Some(Item {
                attrs,
                vis,
                kind: ItemKind::Static {
                    is_mut,
                    name,
                    ty,
                    expr,
                },
                span: self.span_from(start, end),
                origin,
            });
        }

        // Function (with optional `const`, `async`, `unsafe`, `extern "ABI"`)
        if self.at_fn_start() {
            let func = self.parse_fn_item(true)?;
            let span = func.span.clone();
            return Some(Item {
                attrs,
                vis,
                kind: ItemKind::Fn(func),
                span,
                origin,
            });
        }

        // `extern "C" { ... }` block (recognized_unsupported)
        if self.at_kw("extern") {
            self.advance();
            if matches!(self.peek().kind, TokenKind::StrLit(_)) {
                self.advance();
            }
            if self.at(&TokenKind::LBrace) {
                self.skip_balanced_group();
            }
            let end = self.prev_end(start);
            return Some(Item {
                attrs,
                vis,
                kind: ItemKind::Unsupported {
                    reason: "`extern` FFI blocks are outside the Safe Rust 2024 specification (recognized_unsupported)".to_owned(),
                },
                span: self.span_from(start, end),
                origin,
            });
        }

        // Item-position unexpanded macro call (e.g. unknown macro or empty `;`)
        if self.eat(&TokenKind::Semi) {
            return None;
        }

        self.syntax_error(
            format!("expected item, found `{}`", self.peek().display_text()),
            self.cur_span(),
            "declare a valid Rust item (`fn`, `struct`, `enum`, `trait`, `impl`, `mod`, `use`, `const`, or `type`)",
        );
        self.recover_to_item_boundary();
        None
    }
}

// --- parse_matches_macro_args_fn ---
/// Helper to parse `matches!(expr, pat [if guard])`.
pub fn parse_matches_macro_args(
    file: &str,
    tokens: &[Token],
    limits: DiagnosticLimits,
    bag: &mut DiagnosticBag,
) -> Option<(Expr, Pattern, Option<Expr>)> {
    if tokens.is_empty() {
        return None;
    }
    let mut toks = tokens.to_vec();
    let end_span = toks.last().unwrap().span.clone();
    toks.push(Token {
        kind: TokenKind::Eof,
        span: SourceSpan {
            file: end_span.file,
            start: end_span.end,
            end: end_span.end,
        },
        origin: None,
    });
    let mut p = Parser {
        file: file.to_owned(),
        tokens: toks,
        pos: 0,
        pending_gt: false,
        depth: DepthGuard::new(MAX_PARSE_DEPTH),
        recovery_steps: 0,
        max_recovery_steps: limits.max_recovery_steps,
        bag,
    };
    let scrutinee = p.parse_expr(true);
    if !p.expect(&TokenKind::Comma, "`,`") {
        return None;
    }
    let pat = p.parse_pattern();
    let guard = if p.eat_kw("if") {
        Some(p.parse_expr(true))
    } else {
        None
    };
    let _ = p.eat(&TokenKind::Comma);
    Some((scrutinee, pat, guard))
}

// --- parse_outer_attrs ---
impl<'a> Parser<'a> {
    fn parse_outer_attrs(&mut self) -> Vec<Attr> {
        let mut attrs = Vec::new();
        while self.at(&TokenKind::Pound) && self.peek_n(1).kind == TokenKind::LBracket {
            if let Some(a) = self.parse_attr(false) {
                attrs.push(a);
            } else {
                break;
            }
        }
        attrs
    }

    fn parse_attr(&mut self, inner: bool) -> Option<Attr> {
        let start = self.cur_span().start;
        self.expect(&TokenKind::Pound, "`#`");
        if inner {
            self.expect(&TokenKind::Bang, "`!`");
        }
        if !self.expect(&TokenKind::LBracket, "`[`") {
            return None;
        }
        let mut raw_tokens = Vec::new();
        let mut depth = 1_usize;
        while !self.at_eof() && depth > 0 {
            let tok = self.advance();
            match tok.kind {
                TokenKind::LBracket => {
                    depth += 1;
                    raw_tokens.push(tok);
                }
                TokenKind::RBracket => {
                    depth -= 1;
                    if depth > 0 {
                        raw_tokens.push(tok);
                    }
                }
                _ => raw_tokens.push(tok),
            }
        }
        let end = self
            .tokens
            .get(self.pos.saturating_sub(1))
            .map_or(start, |t| t.span.end);
        let name = match raw_tokens.first().map(|t| &t.kind) {
            Some(TokenKind::Ident(s)) => s.clone(),
            _ => String::new(),
        };
        let mut args = Vec::new();
        if raw_tokens.len() >= 3 && raw_tokens[1].kind == TokenKind::LParen {
            for t in &raw_tokens[2..] {
                if let TokenKind::Ident(s) = &t.kind {
                    args.push(s.clone());
                }
            }
        }
        Some(Attr {
            name,
            args,
            raw_tokens,
            span: SourceSpan {
                file: self.file.clone(),
                start,
                end,
            },
        })
    }

    fn parse_visibility(&mut self) -> Visibility {
        if !self.eat_kw("pub") {
            return Visibility::Private;
        }
        if self.eat(&TokenKind::LParen) {
            let vis = if self.eat_kw("crate") {
                Visibility::PubCrate
            } else if self.eat_kw("super") {
                Visibility::PubSuper
            } else if self.eat_kw("self") {
                Visibility::PubSelf
            } else if self.eat_kw("in") {
                let mut segs = Vec::new();
                if let Some((first, _)) = self.expect_ident("visibility path") {
                    segs.push(first);
                    while self.eat(&TokenKind::ColonColon) {
                        if let Some((seg, _)) = self.expect_ident("visibility path segment") {
                            segs.push(seg);
                        }
                    }
                }
                Visibility::PubIn(segs)
            } else {
                Visibility::Pub
            };
            self.expect(&TokenKind::RParen, "`)`");
            vis
        } else {
            Visibility::Pub
        }
    }

    fn parse_item(&mut self) -> Option<Item> {
        if !self.depth_enter_or_error() {
            self.recover_to_item_boundary();
            return None;
        }
        let res = self.parse_item_inner();
        self.depth.leave();
        res
    }

    fn parse_item_inner(&mut self) -> Option<Item> {
        let start = self.cur_span().start;
        let origin = self.cur_origin();
        let attrs = self.parse_outer_attrs();

        // Check custom proc-macro attributes (recognized_unsupported)
        if let Some(pm_attr) = attrs.iter().find(|a| {
            matches!(
                a.name.as_str(),
                "proc_macro" | "proc_macro_derive" | "proc_macro_attribute"
            )
        }) {
            let reason = format!(
                "custom procedural macro `#[{}]` is outside the Safe Rust 2024 specification (recognized_unsupported)",
                pm_attr.name
            );
            let pm_span = pm_attr.span.clone();
            // Still consume the attached item cleanly so parsing recovers
            let _ = self.parse_item_after_attrs(Vec::new(), start, origin.clone());
            return Some(Item {
                attrs,
                vis: Visibility::Private,
                kind: ItemKind::Unsupported { reason },
                span: pm_span,
                origin,
            });
        }

        self.parse_item_after_attrs(attrs, start, origin)
    }
}

// --- parse_prefix_expr ---
impl<'a> Parser<'a> {
    fn parse_prefix_expr(&mut self, allow_struct: bool) -> Expr {
        let start = self.cur_span().start;
        let origin = self.cur_origin();

        // Labeled loop or block: `'lbl: loop/while/for/{`
        if let TokenKind::Lifetime(lbl) = self.peek().kind.clone() {
            if self.peek_n(1).kind == TokenKind::Colon {
                self.advance();
                self.advance();
                return self.parse_labeled_expr(Some(lbl), start, origin);
            }
        }

        if self.at_kw("loop") || self.at_kw("while") || self.at_kw("for") {
            return self.parse_labeled_expr(None, start, origin);
        }

        if self.at_kw("if") {
            return self.parse_if_expr(start, origin);
        }

        if self.at_kw("match") {
            return self.parse_match_expr(start, origin);
        }

        if self.eat_kw("return") {
            let val = if self.can_start_expr() && !self.at(&TokenKind::Semi) {
                Some(Box::new(self.parse_expr(true)))
            } else {
                None
            };
            let end = self.prev_end(start);
            return Expr {
                kind: ExprKind::Return(val),
                span: self.span_from(start, end),
                origin,
            };
        }

        if self.eat_kw("break") {
            let label = if let TokenKind::Lifetime(l) = self.peek().kind.clone() {
                self.advance();
                Some(l)
            } else {
                None
            };
            let value = if self.can_start_expr() && !self.at(&TokenKind::Semi) {
                Some(Box::new(self.parse_expr(allow_struct)))
            } else {
                None
            };
            let end = self.prev_end(start);
            return Expr {
                kind: ExprKind::Break { label, value },
                span: self.span_from(start, end),
                origin,
            };
        }

        if self.eat_kw("continue") {
            let label = if let TokenKind::Lifetime(l) = self.peek().kind.clone() {
                self.advance();
                Some(l)
            } else {
                None
            };
            let end = self.prev_end(start);
            return Expr {
                kind: ExprKind::Continue { label },
                span: self.span_from(start, end),
                origin,
            };
        }

        if self.at_kw("unsafe") && self.peek_n(1).kind == TokenKind::LBrace {
            self.advance();
            let block = self.parse_block();
            let end = self.prev_end(start);
            return Expr {
                kind: ExprKind::UnsafeBlock(block),
                span: self.span_from(start, end),
                origin,
            };
        }

        if self.at_kw("async") && self.peek_n(1).kind == TokenKind::LBrace {
            self.advance();
            let block = self.parse_block();
            let end = self.prev_end(start);
            return Expr {
                kind: ExprKind::AsyncBlock(block),
                span: self.span_from(start, end),
                origin,
            };
        }

        // Closures: `move |...| ...`, `|...| ...`, `|| ...`
        if (self.at_kw("move") && matches!(self.peek_n(1).kind, TokenKind::Pipe | TokenKind::OrOr))
            || self.at(&TokenKind::Pipe)
            || self.at(&TokenKind::OrOr)
        {
            return self.parse_closure_expr(start, origin, allow_struct);
        }

        // Prefix range `..end`, `..=end`, `..`
        if self.at(&TokenKind::DotDot) || self.at(&TokenKind::DotDotEq) {
            let inclusive = self.at(&TokenKind::DotDotEq);
            self.advance();
            let end_expr = if self.can_start_expr() {
                Some(Box::new(self.parse_expr_bp(5, allow_struct)))
            } else {
                None
            };
            let end = self.prev_end(start);
            return Expr {
                kind: ExprKind::Range {
                    start: None,
                    end: end_expr,
                    inclusive,
                },
                span: self.span_from(start, end),
                origin,
            };
        }

        // Unary prefix operators
        if let Some(expr) = self.parse_prefix_unary(start, origin.clone(), allow_struct) {
            return expr;
        }

        // Block `{ ... }`
        if self.at(&TokenKind::LBrace) {
            let block = self.parse_block();
            let span = block.span.clone();
            return Expr {
                kind: ExprKind::Block { label: None, block },
                span,
                origin,
            };
        }

        // Parenthesized expression or tuple `(a, b)` or unit `()`
        if self.eat(&TokenKind::LParen) {
            if self.eat(&TokenKind::RParen) {
                return Expr {
                    kind: ExprKind::Tuple(Vec::new()),
                    span: self.span_from(start, self.prev_end(start)),
                    origin,
                };
            }
            let first = self.parse_expr(true);
            if self.eat(&TokenKind::Comma) {
                let mut elems = vec![first];
                while !self.at_eof() && !self.at(&TokenKind::RParen) {
                    elems.push(self.parse_expr(true));
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RParen, "`)`");
                let end = self.prev_end(start);
                return Expr {
                    kind: ExprKind::Tuple(elems),
                    span: self.span_from(start, end),
                    origin,
                };
            }
            self.expect(&TokenKind::RParen, "`)`");
            return first;
        }

        // Array literal `[a, b, c]` or `[val; N]`
        if self.eat(&TokenKind::LBracket) {
            if self.eat(&TokenKind::RBracket) {
                return Expr {
                    kind: ExprKind::Array(Vec::new()),
                    span: self.span_from(start, self.prev_end(start)),
                    origin,
                };
            }
            let first = self.parse_expr(true);
            if self.eat(&TokenKind::Semi) {
                let len = self.parse_expr(true);
                self.expect(&TokenKind::RBracket, "`]`");
                let end = self.prev_end(start);
                return Expr {
                    kind: ExprKind::ArrayRepeat {
                        elem: Box::new(first),
                        len: Box::new(len),
                    },
                    span: self.span_from(start, end),
                    origin,
                };
            }
            let mut elems = vec![first];
            while self.eat(&TokenKind::Comma) && !self.at(&TokenKind::RBracket) {
                elems.push(self.parse_expr(true));
            }
            self.expect(&TokenKind::RBracket, "`]`");
            let end = self.prev_end(start);
            return Expr {
                kind: ExprKind::Array(elems),
                span: self.span_from(start, end),
                origin,
            };
        }

        // Literals
        if let Some(lit) = self.try_parse_expr_lit() {
            let end = self.prev_end(start);
            return Expr {
                kind: ExprKind::Lit(lit),
                span: self.span_from(start, end),
                origin,
            };
        }

        // Paths, macro invocations, struct literals
        if let Some(expr) = self.parse_prefix_path(start, origin.clone(), allow_struct) {
            return expr;
        }

        self.syntax_error(
            format!(
                "expected expression, found `{}`",
                self.peek().display_text()
            ),
            self.cur_span(),
            "provide a valid Rust expression",
        );
        if !matches!(
            self.peek().kind,
            TokenKind::Semi
                | TokenKind::RBrace
                | TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::Comma
                | TokenKind::Eof
        ) {
            self.advance();
        }
        Expr {
            kind: ExprKind::Error,
            span: self.span_from(start, self.prev_end(start)),
            origin,
        }
    }
}

// --- prefix_path ---
impl<'a> Parser<'a> {
    fn parse_prefix_path(
        &mut self,
        start: usize,
        origin: Option<Arc<MacroOrigin>>,
        allow_struct: bool,
    ) -> Option<Expr> {
        if matches!(
            self.peek().kind,
            TokenKind::Ident(_) | TokenKind::ColonColon
        ) {
            let _leading = self.eat(&TokenKind::ColonColon);
            let mut segments = Vec::new();
            loop {
                let sstart = self.cur_span().start;
                let Some((name, _)) = self.expect_ident("identifier") else {
                    break;
                };
                let mut args = Vec::new();
                // Turbofish `::<T>`
                if self.at(&TokenKind::ColonColon) && self.peek_n(1).kind == TokenKind::Lt {
                    self.advance();
                    args = self.parse_generic_args();
                }
                let send = self.prev_end(sstart);
                segments.push(PathSegment {
                    name,
                    args,
                    span: self.span_from(sstart, send),
                });
                if !self.eat(&TokenKind::ColonColon) {
                    break;
                }
            }

            // Built-in or remaining macro call `name!(...)` / `name![...]` / `name!{...}`
            if self.eat(&TokenKind::Bang) {
                let mac_name = segments.last().map(|s| s.name.clone()).unwrap_or_default();
                let arg_tokens = self.collect_delimited_tokens();
                let end = self.prev_end(start);
                return Some(Expr {
                    kind: ExprKind::MacroCall {
                        name: mac_name,
                        args: arg_tokens,
                    },
                    span: self.span_from(start, end),
                    origin,
                });
            }

            // Struct literal `Path { x, y: expr, ..base }`
            if allow_struct && self.at(&TokenKind::LBrace) && self.looks_like_struct_literal() {
                self.advance(); // `{`
                let mut fields = Vec::new();
                let mut base = None;
                while !self.at_eof() && !self.at(&TokenKind::RBrace) {
                    if self.eat(&TokenKind::DotDot) {
                        base = Some(Box::new(self.parse_expr(true)));
                        let _ = self.eat(&TokenKind::Comma);
                        break;
                    }
                    let fstart = self.cur_span().start;
                    let Some((fname, fspan)) = self.expect_ident("field name") else {
                        break;
                    };
                    let fexpr = if self.eat(&TokenKind::Colon) {
                        self.parse_expr(true)
                    } else {
                        Expr {
                            kind: ExprKind::Path {
                                segments: vec![PathSegment {
                                    name: fname.clone(),
                                    args: Vec::new(),
                                    span: fspan.clone(),
                                }],
                            },
                            span: fspan.clone(),
                            origin: origin.clone(),
                        }
                    };
                    let fend = self.prev_end(fstart);
                    fields.push((fname, fexpr, self.span_from(fstart, fend)));
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RBrace, "`}`");
                let end = self.prev_end(start);
                let path = segments.into_iter().map(|s| s.name).collect();
                return Some(Expr {
                    kind: ExprKind::StructLit { path, fields, base },
                    span: self.span_from(start, end),
                    origin,
                });
            }

            let end = self.prev_end(start);
            return Some(Expr {
                kind: ExprKind::Path { segments },
                span: self.span_from(start, end),
                origin,
            });
        }
        None
    }
}

// --- prefix_unary ---
impl<'a> Parser<'a> {
    fn parse_prefix_unary(
        &mut self,
        start: usize,
        origin: Option<Arc<MacroOrigin>>,
        allow_struct: bool,
    ) -> Option<Expr> {
        if self.eat(&TokenKind::Minus) {
            let expr = self.parse_expr_bp(26, allow_struct);
            let end = self.prev_end(start);
            return Some(Expr {
                kind: ExprKind::Unary {
                    op: UnaryOp::Neg,
                    expr: Box::new(expr),
                },
                span: self.span_from(start, end),
                origin,
            });
        }
        if self.eat(&TokenKind::Bang) {
            let expr = self.parse_expr_bp(26, allow_struct);
            let end = self.prev_end(start);
            return Some(Expr {
                kind: ExprKind::Unary {
                    op: UnaryOp::Not,
                    expr: Box::new(expr),
                },
                span: self.span_from(start, end),
                origin,
            });
        }
        if self.eat(&TokenKind::Star) {
            let expr = self.parse_expr_bp(26, allow_struct);
            let end = self.prev_end(start);
            return Some(Expr {
                kind: ExprKind::Unary {
                    op: UnaryOp::Deref,
                    expr: Box::new(expr),
                },
                span: self.span_from(start, end),
                origin,
            });
        }
        if self.eat(&TokenKind::Amp) {
            let mutable = self.eat_kw("mut");
            let expr = self.parse_expr_bp(26, allow_struct);
            let end = self.prev_end(start);
            return Some(Expr {
                kind: ExprKind::Ref {
                    mutable,
                    expr: Box::new(expr),
                },
                span: self.span_from(start, end),
                origin,
            });
        }
        // `&&x` parsed as `&(&x)`!
        if self.eat(&TokenKind::AndAnd) {
            let mutable = self.eat_kw("mut");
            let inner = self.parse_expr_bp(26, allow_struct);
            let end = self.prev_end(start);
            let inner_ref = Expr {
                kind: ExprKind::Ref {
                    mutable,
                    expr: Box::new(inner),
                },
                span: self.span_from(start, end),
                origin: origin.clone(),
            };
            return Some(Expr {
                kind: ExprKind::Ref {
                    mutable: false,
                    expr: Box::new(inner_ref),
                },
                span: self.span_from(start, end),
                origin,
            });
        }
        None
    }
}

// --- parse_single_pattern_inner ---
impl<'a> Parser<'a> {
    fn parse_single_pattern_inner(&mut self, start: usize) -> Pattern {
        if self.eat(&TokenKind::DotDot) {
            if let Some(end_lit) = self.try_parse_pattern_lit() {
                let end = self.prev_end(start);
                return Pattern {
                    kind: PatternKind::Range {
                        start: None,
                        end: Some(end_lit),
                        inclusive: false,
                    },
                    span: self.span_from(start, end),
                };
            }
            return Pattern {
                kind: PatternKind::Rest,
                span: self.span_from(start, self.prev_end(start)),
            };
        }
        if self.eat(&TokenKind::DotDotEq) {
            let end_lit = self.try_parse_pattern_lit();
            let end = self.prev_end(start);
            return Pattern {
                kind: PatternKind::Range {
                    start: None,
                    end: end_lit,
                    inclusive: true,
                },
                span: self.span_from(start, end),
            };
        }
        if self.eat(&TokenKind::Amp) {
            let mutable = self.eat_kw("mut");
            let inner = self.parse_single_pattern();
            let end = self.prev_end(start);
            return Pattern {
                kind: PatternKind::Ref {
                    mutable,
                    inner: Box::new(inner),
                },
                span: self.span_from(start, end),
            };
        }
        if self.eat(&TokenKind::LParen) {
            let mut pats = Vec::new();
            while !self.at_eof() && !self.at(&TokenKind::RParen) {
                pats.push(self.parse_pattern());
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::RParen, "`)`");
            let end = self.prev_end(start);
            return Pattern {
                kind: PatternKind::Tuple(pats),
                span: self.span_from(start, end),
            };
        }
        if self.eat(&TokenKind::LBracket) {
            let mut pats = Vec::new();
            while !self.at_eof() && !self.at(&TokenKind::RBracket) {
                pats.push(self.parse_pattern());
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::RBracket, "`]`");
            let end = self.prev_end(start);
            return Pattern {
                kind: PatternKind::Slice(pats),
                span: self.span_from(start, end),
            };
        }
        // Literal or range pattern `a..=b` / `a..b`
        if let Some(lit) = self.try_parse_pattern_lit() {
            if self.eat(&TokenKind::DotDotEq) || self.eat(&TokenKind::DotDotDot) {
                let end_lit = self.try_parse_pattern_lit();
                let end = self.prev_end(start);
                return Pattern {
                    kind: PatternKind::Range {
                        start: Some(lit),
                        end: end_lit,
                        inclusive: true,
                    },
                    span: self.span_from(start, end),
                };
            }
            if self.eat(&TokenKind::DotDot) {
                let end_lit = self.try_parse_pattern_lit();
                let end = self.prev_end(start);
                return Pattern {
                    kind: PatternKind::Range {
                        start: Some(lit),
                        end: end_lit,
                        inclusive: false,
                    },
                    span: self.span_from(start, end),
                };
            }
            let end = self.prev_end(start);
            return Pattern {
                kind: PatternKind::Lit(lit),
                span: self.span_from(start, end),
            };
        }
        if self.at_kw("_") {
            self.advance();
            return Pattern {
                kind: PatternKind::Wildcard,
                span: self.span_from(start, self.prev_end(start)),
            };
        }

        // `[ref] [mut] ident` OR path / tuple-struct / struct pattern
        let by_ref = self.eat_kw("ref");
        let mut_span = if self.at_kw("mut") {
            let ms = self.cur_span();
            self.advance();
            Some(ms)
        } else {
            None
        };
        let mutable = mut_span.is_some();

        let Some((first, _)) = self.expect_ident("pattern") else {
            return Pattern {
                kind: PatternKind::Wildcard,
                span: self.span_from(start, self.prev_end(start)),
            };
        };

        if !by_ref
            && !mutable
            && (self.at(&TokenKind::ColonColon)
                || self.at(&TokenKind::LParen)
                || self.at(&TokenKind::LBrace))
        {
            let mut path = vec![first];
            while self.eat(&TokenKind::ColonColon) {
                if let Some((seg, _)) = self.expect_ident("path segment") {
                    path.push(seg);
                } else {
                    break;
                }
            }
            if self.eat(&TokenKind::LParen) {
                let mut fields = Vec::new();
                while !self.at_eof() && !self.at(&TokenKind::RParen) {
                    fields.push(self.parse_pattern());
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RParen, "`)`");
                let end = self.prev_end(start);
                return Pattern {
                    kind: PatternKind::TupleStruct { path, fields },
                    span: self.span_from(start, end),
                };
            }
            if self.eat(&TokenKind::LBrace) {
                let mut fields = Vec::new();
                let mut has_rest = false;
                while !self.at_eof() && !self.at(&TokenKind::RBrace) {
                    if self.eat(&TokenKind::DotDot) {
                        has_rest = true;
                        let _ = self.eat(&TokenKind::Comma);
                        break;
                    }
                    let fstart = self.cur_span().start;
                    let f_ref = self.eat_kw("ref");
                    let f_mut_span = if self.at_kw("mut") {
                        let ms = self.cur_span();
                        self.advance();
                        Some(ms)
                    } else {
                        None
                    };
                    let Some((fname, fspan)) = self.expect_ident("field pattern") else {
                        break;
                    };
                    let fpat = if !f_ref && f_mut_span.is_none() && self.eat(&TokenKind::Colon) {
                        self.parse_pattern()
                    } else {
                        Pattern {
                            kind: PatternKind::Binding {
                                by_ref: f_ref,
                                mutable: f_mut_span.is_some(),
                                mut_span: f_mut_span,
                                name: fname.clone(),
                                subpat: None,
                            },
                            span: fspan,
                        }
                    };
                    let fend = self.prev_end(fstart);
                    fields.push(FieldPattern {
                        name: fname,
                        pat: fpat,
                        span: self.span_from(fstart, fend),
                    });
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RBrace, "`}`");
                let end = self.prev_end(start);
                return Pattern {
                    kind: PatternKind::Struct {
                        path,
                        fields,
                        has_rest,
                    },
                    span: self.span_from(start, end),
                };
            }
            let end = self.prev_end(start);
            return Pattern {
                kind: PatternKind::Path(path),
                span: self.span_from(start, end),
            };
        }

        let subpat = if self.eat(&TokenKind::At) {
            Some(Box::new(self.parse_single_pattern()))
        } else {
            None
        };
        let end = self.prev_end(start);
        Pattern {
            kind: PatternKind::Binding {
                by_ref,
                mutable,
                mut_span,
                name: first,
                subpat,
            },
            span: self.span_from(start, end),
        }
    }
}

// --- parse_type_expr_inner ---
impl<'a> Parser<'a> {
    fn parse_type_expr_inner(&mut self, start: usize) -> TypeExpr {
        if self.eat(&TokenKind::Bang) {
            return TypeExpr {
                kind: TypeExprKind::Never,
                span: self.span_from(start, self.prev_end(start)),
            };
        }
        if self.eat(&TokenKind::Amp) {
            let lifetime = if let TokenKind::Lifetime(lt) = self.peek().kind.clone() {
                self.advance();
                Some(lt)
            } else {
                None
            };
            let mutable = self.eat_kw("mut");
            let inner = self.parse_type_expr();
            let end = self.prev_end(start);
            return TypeExpr {
                kind: TypeExprKind::Ref {
                    lifetime,
                    mutable,
                    inner: Box::new(inner),
                },
                span: self.span_from(start, end),
            };
        }
        if self.eat(&TokenKind::Star) {
            let mutable = if self.eat_kw("mut") {
                true
            } else {
                self.eat_kw("const");
                false
            };
            let inner = self.parse_type_expr();
            let end = self.prev_end(start);
            return TypeExpr {
                kind: TypeExprKind::RawPtr {
                    mutable,
                    inner: Box::new(inner),
                },
                span: self.span_from(start, end),
            };
        }
        if self.eat(&TokenKind::LBracket) {
            let elem = self.parse_type_expr();
            let kind = if self.eat(&TokenKind::Semi) {
                let len = self.parse_expr(true);
                TypeExprKind::Array {
                    elem: Box::new(elem),
                    len: Box::new(len),
                }
            } else {
                TypeExprKind::Slice(Box::new(elem))
            };
            self.expect(&TokenKind::RBracket, "`]`");
            let end = self.prev_end(start);
            return TypeExpr {
                kind,
                span: self.span_from(start, end),
            };
        }
        if self.eat(&TokenKind::LParen) {
            if self.eat(&TokenKind::RParen) {
                return TypeExpr {
                    kind: TypeExprKind::Unit,
                    span: self.span_from(start, self.prev_end(start)),
                };
            }
            let first = self.parse_type_expr();
            if self.eat(&TokenKind::Comma) {
                let mut elems = vec![first];
                while !self.at_eof() && !self.at(&TokenKind::RParen) {
                    elems.push(self.parse_type_expr());
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RParen, "`)`");
                let end = self.prev_end(start);
                return TypeExpr {
                    kind: TypeExprKind::Tuple(elems),
                    span: self.span_from(start, end),
                };
            }
            self.expect(&TokenKind::RParen, "`)`");
            return first;
        }
        if self.eat_kw("dyn") {
            let bounds = self.parse_type_bounds();
            let end = self.prev_end(start);
            return TypeExpr {
                kind: TypeExprKind::DynTrait(bounds),
                span: self.span_from(start, end),
            };
        }
        if self.eat_kw("impl") {
            let bounds = self.parse_type_bounds();
            let end = self.prev_end(start);
            return TypeExpr {
                kind: TypeExprKind::ImplTrait(bounds),
                span: self.span_from(start, end),
            };
        }
        if self.eat_kw("fn") {
            self.expect(&TokenKind::LParen, "`(`");
            let mut params = Vec::new();
            while !self.at_eof() && !self.at(&TokenKind::RParen) {
                params.push(self.parse_type_expr());
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::RParen, "`)`");
            let ret = if self.eat(&TokenKind::Arrow) {
                Some(Box::new(self.parse_type_expr()))
            } else {
                None
            };
            let end = self.prev_end(start);
            return TypeExpr {
                kind: TypeExprKind::FnPtr { params, ret },
                span: self.span_from(start, end),
            };
        }
        // Qualified path `<T as Trait>::Item`
        if self.eat(&TokenKind::Lt) {
            let self_ty = self.parse_type_expr();
            let _ = self.eat_kw("as");
            let trait_path = self.parse_type_path();
            self.eat_gt_in_generics();
            self.expect(&TokenKind::ColonColon, "`::`");
            let assoc_name = self
                .expect_ident("associated type name")
                .map(|(n, _)| n)
                .unwrap_or_default();
            let end = self.prev_end(start);
            return TypeExpr {
                kind: TypeExprKind::QualifiedAssoc {
                    self_ty: Box::new(self_ty),
                    trait_path,
                    assoc_name,
                },
                span: self.span_from(start, end),
            };
        }
        if self.at_kw("_") {
            self.advance();
            return TypeExpr {
                kind: TypeExprKind::Infer,
                span: self.span_from(start, self.prev_end(start)),
            };
        }
        let path = self.parse_type_path();
        let span = path.span.clone();
        TypeExpr {
            kind: TypeExprKind::Path(path),
            span,
        }
    }

    fn parse_type_path(&mut self) -> TypePath {
        let start = self.cur_span().start;
        let _ = self.eat(&TokenKind::ColonColon);
        let mut segments = Vec::new();
        loop {
            let sstart = self.cur_span().start;
            let Some((name, _)) = self.expect_ident("type name") else {
                break;
            };
            let args = if self.at(&TokenKind::Lt) {
                self.parse_generic_args()
            } else {
                Vec::new()
            };
            let send = self.prev_end(sstart);
            segments.push(PathSegment {
                name,
                args,
                span: self.span_from(sstart, send),
            });
            if !self.eat(&TokenKind::ColonColon) {
                break;
            }
        }
        let end = self.prev_end(start);
        TypePath {
            segments,
            span: self.span_from(start, end),
        }
    }

    fn parse_generic_args(&mut self) -> Vec<GenericArg> {
        if !self.eat(&TokenKind::Lt) {
            return Vec::new();
        }
        let mut args = Vec::new();
        while !self.at_eof() && !self.at(&TokenKind::Gt) && !self.at(&TokenKind::Shr) {
            if let TokenKind::Lifetime(lt) = self.peek().kind.clone() {
                self.advance();
                args.push(GenericArg::Lifetime(lt));
            } else if matches!(self.peek().kind, TokenKind::Ident(_))
                && self.peek_n(1).kind == TokenKind::Eq
            {
                let (name, _) = self.expect_ident("associated type name").unwrap();
                self.advance(); // `=`
                let ty = self.parse_type_expr();
                args.push(GenericArg::AssocBinding { name, ty });
            } else if matches!(
                self.peek().kind,
                TokenKind::IntLit { .. } | TokenKind::Minus
            ) {
                let expr = self.parse_expr(false);
                args.push(GenericArg::Const(expr));
            } else {
                let ty = self.parse_type_expr();
                args.push(GenericArg::Type(ty));
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        if !self.eat_gt_in_generics() {
            self.syntax_error(
                "expected `>` to close generic arguments",
                self.cur_span(),
                "close generic arguments with `>`",
            );
        }
        args
    }

    fn parse_pattern(&mut self) -> Pattern {
        self.parse_pattern_mode(true)
    }

    /// Parses a pattern; `allow_or` controls top-level `A | B` alternation (disabled in
    /// closure parameter lists where `|` is the parameter-list delimiter).
    fn parse_pattern_mode(&mut self, allow_or: bool) -> Pattern {
        let start = self.cur_span().start;
        if allow_or {
            let _ = self.eat(&TokenKind::Pipe); // optional leading `|` in Rust 2024
        }
        let first = self.parse_single_pattern();
        if allow_or && self.at(&TokenKind::Pipe) {
            let mut alts = vec![first];
            while self.eat(&TokenKind::Pipe) {
                alts.push(self.parse_single_pattern());
            }
            let end = self.prev_end(start);
            Pattern {
                kind: PatternKind::Or(alts),
                span: self.span_from(start, end),
            }
        } else {
            first
        }
    }

    fn parse_single_pattern(&mut self) -> Pattern {
        let start = self.cur_span().start;
        if !self.depth_enter_or_error() {
            return Pattern {
                kind: PatternKind::Wildcard,
                span: self.cur_span(),
            };
        }
        let res = self.parse_single_pattern_inner(start);
        self.depth.leave();
        res
    }
}

// --- stmt_attr_dispatch ---
// FIX-09 statement-attribute lookahead helpers, split out of
// `try_parse_pattern_lit.rs` to keep that dispatcher within the layout
// budget.

/// FIX-09: statement-level outer attributes must be handled by the block
/// statement machinery, not routed to `parse_item`. This lookahead decides
/// whether the `#[...]` list at the cursor heads a *local item* (`use`,
/// `struct`, `enum`, `trait`, `impl`, `type`, `const`, `static`, `mod`,
/// `union`, `macro_rules`, `pub ...`, `fn`, or an item-header prefix such as
/// `unsafe`/`async`/`extern "..."` directly followed by `fn`). Plain
/// statements (`x += 1;`, `let ...`, macro calls) return false so they stay
/// on the statement path.
fn stmt_attrs_followed_by_item(p: &Parser<'_>) -> bool {
    if !(p.at(&TokenKind::Pound) && p.peek_n(1).kind == TokenKind::LBracket) {
        return false;
    }
    let mut i = 2usize;
    loop {
        // `i` sits just past the opening `[` of an attribute list; skip to
        // its matching `]` with bracket-depth balancing (peek_n is
        // OOB-safe and clamps to the trailing Eof token).
        let mut depth = 1usize;
        while depth > 0 && !matches!(p.peek_n(i).kind, TokenKind::Eof) {
            match p.peek_n(i).kind {
                TokenKind::LBracket => depth += 1,
                TokenKind::RBracket => depth -= 1,
                _ => {}
            }
            i += 1;
        }
        if p.peek_n(i).kind == TokenKind::Pound && p.peek_n(i + 1).kind == TokenKind::LBracket {
            i += 2;
            continue;
        }
        break;
    }
    item_start_at_offset(p, i)
}

/// Item-head detection at absolute token offset `i`; mirrors
/// `is_local_item_start`, offset-based so it can look past attribute lists.
fn item_start_at_offset(p: &Parser<'_>, i: usize) -> bool {
    let kw_at = |o: usize, kw: &str| p.peek_n(o).is_kw(kw);
    let str_at = |o: usize| matches!(p.peek_n(o).kind, TokenKind::StrLit(_));
    if kw_at(i, "use")
        || kw_at(i, "struct")
        || kw_at(i, "enum")
        || kw_at(i, "trait")
        || kw_at(i, "impl")
        || kw_at(i, "type")
        || kw_at(i, "const")
        || kw_at(i, "static")
        || kw_at(i, "mod")
        || kw_at(i, "union")
        || kw_at(i, "macro_rules")
        || kw_at(i, "pub")
        || kw_at(i, "fn")
    {
        return true;
    }
    for prefix in ["unsafe", "async", "extern"] {
        if kw_at(i, prefix) {
            let mut j = i + 1;
            if prefix == "extern" && str_at(j) {
                j += 1;
            }
            if kw_at(j, "fn") {
                return true;
            }
        }
    }
    false
}

// --- try_parse_expr_lit ---
impl<'a> Parser<'a> {
    fn try_parse_expr_lit(&mut self) -> Option<LitExpr> {
        match &self.peek().kind {
            TokenKind::IntLit { value, suffix, .. } => {
                let v = *value as i128;
                let suf = suffix.clone();
                self.advance();
                Some(LitExpr::Int {
                    value: v,
                    suffix: suf,
                })
            }
            TokenKind::FloatLit {
                value_bits, suffix, ..
            } => {
                let b = *value_bits;
                let suf = suffix.clone();
                self.advance();
                Some(LitExpr::Float {
                    bits: b,
                    suffix: suf,
                })
            }
            TokenKind::CharLit(c) => {
                let ch = *c;
                self.advance();
                Some(LitExpr::Char(ch))
            }
            TokenKind::ByteLit(b) => {
                let byte = *b;
                self.advance();
                Some(LitExpr::Byte(byte))
            }
            TokenKind::StrLit(s) => {
                let st = s.clone();
                self.advance();
                Some(LitExpr::Str(st))
            }
            TokenKind::ByteStrLit(bs) => {
                let v = bs.clone();
                self.advance();
                Some(LitExpr::ByteStr(v))
            }
            TokenKind::Ident(s) if s == "true" => {
                self.advance();
                Some(LitExpr::Bool(true))
            }
            TokenKind::Ident(s) if s == "false" => {
                self.advance();
                Some(LitExpr::Bool(false))
            }
            _ => None,
        }
    }

    fn collect_delimited_tokens(&mut self) -> Vec<Token> {
        let open = self.peek().kind.clone();
        let close = match open {
            TokenKind::LParen => TokenKind::RParen,
            TokenKind::LBracket => TokenKind::RBracket,
            TokenKind::LBrace => TokenKind::RBrace,
            _ => {
                self.syntax_error(
                    "expected `(`, `[`, or `{` after `!` in macro invocation",
                    self.cur_span(),
                    "delimit macro arguments with `(...)`, `[...]`, or `{...}`",
                );
                return Vec::new();
            }
        };
        self.advance();
        let mut out = Vec::new();
        let mut depth = 1_usize;
        while !self.at_eof() && depth > 0 {
            let tok = self.advance();
            if tok.kind == open {
                depth += 1;
                out.push(tok);
            } else if tok.kind == close {
                depth -= 1;
                if depth > 0 {
                    out.push(tok);
                }
            } else {
                out.push(tok);
            }
        }
        out
    }

    fn skip_balanced_group(&mut self) {
        let _ = self.collect_delimited_tokens();
    }

    fn prev_end(&self, fallback: usize) -> usize {
        if self.pos > 0 {
            self.tokens
                .get(self.pos - 1)
                .map_or(fallback, |t| t.span.end.max(fallback))
        } else {
            fallback
        }
    }

    fn span_from(&self, start: usize, end: usize) -> SourceSpan {
        SourceSpan {
            file: self.file.clone(),
            start,
            end: end.max(start),
        }
    }
}

fn expr_is_block_like(kind: &ExprKind) -> bool {
    matches!(
        kind,
        ExprKind::Block { .. }
            | ExprKind::UnsafeBlock(_)
            | ExprKind::AsyncBlock(_)
            | ExprKind::If { .. }
            | ExprKind::IfLet { .. }
            | ExprKind::Match { .. }
            | ExprKind::Loop { .. }
            | ExprKind::While { .. }
            | ExprKind::WhileLet { .. }
            | ExprKind::For { .. }
    )
}

/// Evaluates `#[cfg(...)]` attributes for non-test compilation (`test = false`, `feature = "std"` = true).
pub fn is_cfg_test_disabled(attrs: &[Attr]) -> bool {
    for attr in attrs {
        if attr.name == "cfg" {
            // Simple check: `#[cfg(test)]` -> disabled; `#[cfg(any(test, feature = "std"))]` -> enabled
            if attr.args.len() == 1 && attr.args[0] == "test" {
                return true;
            }
            // `#[cfg(all(test, ...))]` -> disabled
            if attr.args.first().map(String::as_str) == Some("all")
                && attr.args.iter().any(|a| a == "test")
            {
                return true;
            }
        }
    }
    false
}

/// Helper to parse a slice of macro argument tokens as comma-separated expressions.
pub fn parse_macro_arg_exprs(
    file: &str,
    tokens: &[Token],
    limits: DiagnosticLimits,
    bag: &mut DiagnosticBag,
) -> Vec<Expr> {
    if tokens.is_empty() {
        return Vec::new();
    }
    let mut toks = tokens.to_vec();
    let end_span = toks.last().unwrap().span.clone();
    toks.push(Token {
        kind: TokenKind::Eof,
        span: SourceSpan {
            file: end_span.file,
            start: end_span.end,
            end: end_span.end,
        },
        origin: None,
    });
    let mut p = Parser {
        file: file.to_owned(),
        tokens: toks,
        pos: 0,
        pending_gt: false,
        depth: DepthGuard::new(MAX_PARSE_DEPTH),
        recovery_steps: 0,
        max_recovery_steps: limits.max_recovery_steps,
        bag,
    };
    let mut out = Vec::new();
    while !p.at_eof() {
        let before = p.pos;
        out.push(p.parse_expr(true));
        if !p.eat(&TokenKind::Comma) {
            break;
        }
        if p.pos == before {
            break;
        }
    }
    out
}

/// Helper to parse `vec![elem; count]` vs `vec![a, b, c]`.
#[allow(clippy::large_enum_variant)]
pub enum VecMacroArgs {
    Elements(Vec<Expr>),
    Repeat { elem: Expr, count: Expr },
}

pub fn parse_vec_macro_args(
    file: &str,
    tokens: &[Token],
    limits: DiagnosticLimits,
    bag: &mut DiagnosticBag,
) -> VecMacroArgs {
    if tokens.is_empty() {
        return VecMacroArgs::Elements(Vec::new());
    }
    let mut toks = tokens.to_vec();
    let end_span = toks.last().unwrap().span.clone();
    toks.push(Token {
        kind: TokenKind::Eof,
        span: SourceSpan {
            file: end_span.file,
            start: end_span.end,
            end: end_span.end,
        },
        origin: None,
    });
    let mut p = Parser {
        file: file.to_owned(),
        tokens: toks,
        pos: 0,
        pending_gt: false,
        depth: DepthGuard::new(MAX_PARSE_DEPTH),
        recovery_steps: 0,
        max_recovery_steps: limits.max_recovery_steps,
        bag,
    };
    let first = p.parse_expr(true);
    if p.eat(&TokenKind::Semi) {
        let count = p.parse_expr(true);
        return VecMacroArgs::Repeat { elem: first, count };
    }
    let mut elems = vec![first];
    while p.eat(&TokenKind::Comma) && !p.at_eof() {
        let before = p.pos;
        elems.push(p.parse_expr(true));
        if p.pos == before {
            break;
        }
    }
    VecMacroArgs::Elements(elems)
}

// --- try_parse_pattern_lit ---
impl<'a> Parser<'a> {
    fn try_parse_pattern_lit(&mut self) -> Option<LitExpr> {
        if self.at(&TokenKind::Minus) {
            match &self.peek_n(1).kind {
                TokenKind::IntLit { value, suffix, .. } => {
                    let v = -(*value as i128);
                    let suf = suffix.clone();
                    self.advance();
                    self.advance();
                    return Some(LitExpr::Int {
                        value: v,
                        suffix: suf,
                    });
                }
                TokenKind::FloatLit {
                    value_bits, suffix, ..
                } => {
                    let f = -f64::from_bits(*value_bits);
                    let suf = suffix.clone();
                    self.advance();
                    self.advance();
                    return Some(LitExpr::Float {
                        bits: f.to_bits(),
                        suffix: suf,
                    });
                }
                _ => return None,
            }
        }
        match &self.peek().kind {
            TokenKind::IntLit { value, suffix, .. } => {
                let v = *value as i128;
                let suf = suffix.clone();
                self.advance();
                Some(LitExpr::Int {
                    value: v,
                    suffix: suf,
                })
            }
            TokenKind::FloatLit {
                value_bits, suffix, ..
            } => {
                let b = *value_bits;
                let suf = suffix.clone();
                self.advance();
                Some(LitExpr::Float {
                    bits: b,
                    suffix: suf,
                })
            }
            TokenKind::CharLit(c) => {
                let ch = *c;
                self.advance();
                Some(LitExpr::Char(ch))
            }
            TokenKind::ByteLit(b) => {
                let byte = *b;
                self.advance();
                Some(LitExpr::Byte(byte))
            }
            TokenKind::StrLit(s) => {
                let st = s.clone();
                self.advance();
                Some(LitExpr::Str(st))
            }
            TokenKind::ByteStrLit(bs) => {
                let v = bs.clone();
                self.advance();
                Some(LitExpr::ByteStr(v))
            }
            TokenKind::Ident(s) if s == "true" => {
                self.advance();
                Some(LitExpr::Bool(true))
            }
            TokenKind::Ident(s) if s == "false" => {
                self.advance();
                Some(LitExpr::Bool(false))
            }
            _ => None,
        }
    }

    fn parse_block(&mut self) -> Block {
        let start = self.cur_span().start;
        self.expect(&TokenKind::LBrace, "`{`");
        let mut stmts = Vec::new();
        let mut tail = None;
        while !self.at_eof() && !self.at(&TokenKind::RBrace) {
            let before = self.pos;
            if self.eat(&TokenKind::Semi) {
                continue;
            }
            let mut pending_attrs: Vec<Attr> = Vec::new();
            if self.at(&TokenKind::Pound)
                && self.peek_n(1).kind == TokenKind::LBracket
                && !stmt_attrs_followed_by_item(self)
            {
                pending_attrs = self.parse_outer_attrs();
            }
            if self.at_kw("let") {
                let s = self.parse_let_stmt();
                if !is_cfg_test_disabled(&pending_attrs) {
                    stmts.push(s);
                }
            } else if self.is_local_item_start() {
                let is = self.cur_span().start;
                if let Some(it) = self.parse_item() {
                    if !is_cfg_test_disabled(&it.attrs) {
                        let ie = self.prev_end(is);
                        stmts.push(Stmt {
                            kind: StmtKind::Item(Box::new(it)),
                            span: self.span_from(is, ie),
                        });
                    }
                }
            } else {
                let es = self.cur_span().start;
                let expr = self.parse_expr(true);
                let has_semi = self.eat(&TokenKind::Semi);
                let is_block_like = expr_is_block_like(&expr.kind);
                if !has_semi && self.at(&TokenKind::RBrace) {
                    tail = Some(Box::new(expr));
                    break;
                }
                if !has_semi && !is_block_like && !self.at(&TokenKind::RBrace) {
                    self.syntax_error(
                        format!(
                            "expected `;` after statement, found `{}`",
                            self.peek().display_text()
                        ),
                        self.cur_span(),
                        "terminate the statement with `;`",
                    );
                }
                let ee = self.prev_end(es);
                if !is_cfg_test_disabled(&pending_attrs) {
                    stmts.push(Stmt {
                        kind: StmtKind::Expr { expr, has_semi },
                        span: self.span_from(es, ee),
                    });
                }
            }
            if self.pos == before && !self.at(&TokenKind::RBrace) {
                self.advance();
            }
        }
        self.expect(&TokenKind::RBrace, "`}`");
        let end = self.prev_end(start);
        Block {
            stmts,
            tail,
            span: self.span_from(start, end),
        }
    }

    fn is_local_item_start(&self) -> bool {
        if self.at(&TokenKind::Pound) && self.peek_n(1).kind == TokenKind::LBracket {
            return true;
        }
        if self.at_kw("use")
            || self.at_kw("struct")
            || self.at_kw("enum")
            || self.at_kw("trait")
            || self.at_kw("impl")
            || self.at_kw("type")
            || self.at_kw("const")
            || self.at_kw("static")
            || self.at_kw("mod")
            || self.at_kw("pub")
            || self.at_fn_start()
        {
            return true;
        }
        false
    }

    fn parse_let_stmt(&mut self) -> Stmt {
        let start = self.cur_span().start;
        self.eat_kw("let");
        let pat = self.parse_pattern();
        let ty = if self.eat(&TokenKind::Colon) {
            Some(self.parse_type_expr())
        } else {
            None
        };
        let init = if self.eat(&TokenKind::Eq) {
            Some(self.parse_expr(true))
        } else {
            None
        };
        let else_block = if self.eat_kw("else") {
            Some(self.parse_block())
        } else {
            None
        };
        self.expect(&TokenKind::Semi, "`;`");
        let end = self.prev_end(start);
        Stmt {
            kind: StmtKind::Let {
                pat,
                ty,
                init,
                else_block,
            },
            span: self.span_from(start, end),
        }
    }

    fn parse_expr(&mut self, allow_struct: bool) -> Expr {
        self.parse_expr_bp(0, allow_struct)
    }
}

#[cfg(test)]
mod fix09_stmt_attr_tests {
    use super::Parser;
    use crate::parser::MAX_PARSE_DEPTH;
    use utiny_frontends_common::DepthGuard;

    /// Parses `src` as a block and returns (statement count, has tail, no syntax errors).
    fn parse_block_from(src: &str) -> (usize, bool, bool) {
        let limits = utiny_base::diagnostic::DiagnosticLimits::default();
        let mut bag = utiny_base::diagnostic_bag::DiagnosticBag::new(limits);
        let toks = crate::lexer::lex_file("probe.rs", src, &mut bag);
        let mut p = Parser {
            file: "probe.rs".to_owned(),
            tokens: toks,
            pos: 0,
            pending_gt: false,
            depth: DepthGuard::new(MAX_PARSE_DEPTH),
            recovery_steps: 0,
            max_recovery_steps: limits.max_recovery_steps,
            bag: &mut bag,
        };
        let block = p.parse_block();
        (block.stmts.len(), block.tail.is_some(), !bag.has_errors())
    }

    #[test]
    fn fix09_cfg_attr_on_expr_statement_is_not_item() {
        let (stmts, tail, clean) = parse_block_from("{ #[cfg(feature = \"std\")] x += 1; }");
        assert!(
            clean,
            "statement-level #[cfg] must not be parsed as an item"
        );
        assert_eq!(stmts, 1);
        assert!(!tail);
    }

    #[test]
    fn fix09_cfg_attr_on_let_statement() {
        let (stmts, _tail, clean) = parse_block_from("{ #[cfg(feature = \"std\")] let y = 2; y; }");
        assert!(clean);
        assert_eq!(stmts, 2);
    }

    #[test]
    fn fix09_cfg_test_expr_statement_dropped() {
        let (stmts, _tail, clean) = parse_block_from("{ #[cfg(test)] x += 1; y; }");
        assert!(clean);
        assert_eq!(stmts, 1, "cfg(test)-disabled statement must be dropped");
    }

    #[test]
    fn fix09_attr_annotated_local_item_still_works() {
        let (stmts, _tail, clean) = parse_block_from("{ #[cfg(test)] fn f() {} x; }");
        assert!(clean);
        assert_eq!(stmts, 1, "local item behind attrs keeps the item path");
    }

    #[test]
    fn fix09_minimal_repro_block() {
        let (stmts, _tail, clean) =
            parse_block_from("{ let mut x = 1; #[cfg(feature = \"std\")] x += 1; let _ = x; }");
        assert!(clean);
        assert_eq!(stmts, 3);
    }

    #[test]
    fn fix09_stacked_attrs_on_statement() {
        let (stmts, _tail, clean) =
            parse_block_from("{ #[cfg(feature = \"std\")] #[allow(dead_code)] z; }");
        assert!(clean);
        assert_eq!(stmts, 1);
    }
}

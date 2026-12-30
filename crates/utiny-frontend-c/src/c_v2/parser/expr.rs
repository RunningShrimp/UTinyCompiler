//! Expression precedence climbing, unary/postfix/primary forms, `_Generic`, and string literals.

use crate::c_v2::span::CSpan;

use crate::c_v2::{
    AssignOp, BinaryOp, CTokenKind, Expr, ExprKind, GenericAssoc, Keyword, OffsetofStep, Punct,
    StringLit, UnaryOp,
};

use super::Parser;

impl<'a> Parser<'a> {
    // ========================================================================
    // Expressions (precedence climbing)
    // ========================================================================

    pub(super) fn parse_expr(&mut self) -> Expr {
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

    pub(super) fn parse_expr_no_comma(&mut self) -> Expr {
        self.parse_assign_expr()
    }

    pub(super) fn parse_assign_expr(&mut self) -> Expr {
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

    pub(super) fn parse_cond_expr(&mut self) -> Expr {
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

    pub(super) fn lookahead_is_type_name(&self) -> bool {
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
            Unary(UnaryOp, CSpan),
            Sizeof(CSpan),
            Alignof(CSpan),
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
                Some(CTokenKind::Ident(s)) if s.as_ref() == "__real__" => Some(UnaryOp::RealPart),
                Some(CTokenKind::Ident(s)) if s.as_ref() == "__imag__" => Some(UnaryOp::ImagPart),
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
            Some(CTokenKind::Ident(name))
                if name.as_ref() == "__builtin_bit_cast" && self.at_punct_n(1, Punct::LParen) =>
            {
                let _ = self.ts.bump();
                let _ = self.expect_punct(Punct::LParen, "(");
                let ty = self.parse_type_name();
                let _ = self.expect_punct(Punct::Comma, ",");
                let val = self.parse_expr_no_comma();
                let _ = self.expect_punct(Punct::RParen, ")");
                let end = self.prev_span();
                self.alloc_expr(
                    ExprKind::BitCast(Box::new(ty), Box::new(val)),
                    self.merge_span(&start, &end),
                )
            }
            Some(CTokenKind::Ident(_)) => {
                let tok = self.ts.bump().unwrap();
                let name = match &tok.kind {
                    CTokenKind::Ident(s) => s.as_ref().to_owned(),
                    _ => String::new(),
                };
                self.alloc_expr(ExprKind::Ident(name), tok.span())
            }
            Some(CTokenKind::Int(_)) => {
                let tok = self.ts.bump().unwrap();
                let lit = match &tok.kind {
                    CTokenKind::Int(l) => l.as_ref().clone(),
                    _ => unreachable!(),
                };
                self.alloc_expr(ExprKind::Int(lit), tok.span())
            }
            Some(CTokenKind::Float(_)) => {
                let tok = self.ts.bump().unwrap();
                let lit = match &tok.kind {
                    CTokenKind::Float(l) => l.as_ref().clone(),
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
                            parts.push(lit.as_ref().clone());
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
                    start,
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

    pub(super) fn parse_concat_string_lit(&mut self) -> Option<StringLit> {
        let mut acc: Option<StringLit> = None;
        while let Some(CTokenKind::Str(_)) = self.peek_kind() {
            if let Some(tok) = self.ts.bump() {
                if let CTokenKind::Str(lit) = &tok.kind {
                    match &mut acc {
                        None => acc = Some(lit.as_ref().clone()),
                        Some(existing) => {
                            existing.bytes.extend_from_slice(&lit.bytes);
                        }
                    }
                }
            }
        }
        acc
    }
}

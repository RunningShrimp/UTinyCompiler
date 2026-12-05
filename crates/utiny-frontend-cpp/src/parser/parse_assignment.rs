use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_assignment(&mut self) -> Result<Expr, ()> {
        if self.consume_kw("throw") {
            let start = self.prev_span().start;
            let expr = if self.peek_sym(";") || self.peek_sym(")") || self.peek_sym(",") {
                None
            } else {
                Some(Box::new(self.parse_assignment()?))
            };
            let end = self.prev_span().end;
            return Ok(Expr {
                kind: ExprKind::ThrowExpr(expr),
                span: start..end,
            });
        }
        let lhs = self.parse_ternary()?;
        let op = if self.consume_sym("=") {
            Some(AssignOp::Assign)
        } else if self.consume_sym("+=") {
            Some(AssignOp::AddAssign)
        } else if self.consume_sym("-=") {
            Some(AssignOp::SubAssign)
        } else if self.consume_sym("*=") {
            Some(AssignOp::MulAssign)
        } else if self.consume_sym("/=") {
            Some(AssignOp::DivAssign)
        } else if self.consume_sym("%=") {
            Some(AssignOp::ModAssign)
        } else if self.consume_sym("&=") {
            Some(AssignOp::BitAndAssign)
        } else if self.consume_sym("|=") {
            Some(AssignOp::BitOrAssign)
        } else if self.consume_sym("^=") {
            Some(AssignOp::BitXorAssign)
        } else if self.consume_sym("<<=") {
            Some(AssignOp::ShlAssign)
        } else if self.consume_sym(">>=") {
            Some(AssignOp::ShrAssign)
        } else {
            None
        };
        if let Some(op) = op {
            let rhs = self.parse_assignment()?;
            let sp = lhs.span.start..rhs.span.end;
            return Ok(Expr {
                kind: ExprKind::Assign {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            });
        }
        Ok(lhs)
    }

    fn parse_ternary(&mut self) -> Result<Expr, ()> {
        let cond = self.parse_log_or()?;
        if self.consume_sym("?") {
            let then_expr = self.parse_expr()?;
            self.expect_sym(":")?;
            let else_expr = self.parse_assignment()?;
            let sp = cond.span.start..else_expr.span.end;
            return Ok(Expr {
                kind: ExprKind::Ternary {
                    cond: Box::new(cond),
                    then_expr: Box::new(then_expr),
                    else_expr: Box::new(else_expr),
                },
                span: sp,
            });
        }
        Ok(cond)
    }

    fn parse_log_or(&mut self) -> Result<Expr, ()> {
        let mut lhs = self.parse_log_and()?;
        while self.consume_sym("||") {
            let rhs = self.parse_log_and()?;
            let sp = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::LogOr,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        Ok(lhs)
    }

    fn parse_log_and(&mut self) -> Result<Expr, ()> {
        let mut lhs = self.parse_bit_or()?;
        while self.consume_sym("&&") {
            let rhs = self.parse_bit_or()?;
            let sp = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::LogAnd,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        Ok(lhs)
    }

    fn parse_bit_or(&mut self) -> Result<Expr, ()> {
        let mut lhs = self.parse_bit_xor()?;
        while self.consume_sym("|") {
            let rhs = self.parse_bit_xor()?;
            let sp = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::BitOr,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        Ok(lhs)
    }

    fn parse_bit_xor(&mut self) -> Result<Expr, ()> {
        let mut lhs = self.parse_bit_and()?;
        while self.consume_sym("^") {
            let rhs = self.parse_bit_and()?;
            let sp = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::BitXor,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        Ok(lhs)
    }

    fn parse_bit_and(&mut self) -> Result<Expr, ()> {
        let mut lhs = self.parse_equality()?;
        while self.consume_sym("&") {
            let rhs = self.parse_equality()?;
            let sp = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::BitAnd,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        Ok(lhs)
    }

    fn parse_equality(&mut self) -> Result<Expr, ()> {
        let mut lhs = self.parse_relational()?;
        loop {
            let op = if self.consume_sym("==") {
                BinOp::Eq
            } else if self.consume_sym("!=") {
                BinOp::Ne
            } else {
                break;
            };
            let rhs = self.parse_relational()?;
            let sp = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        Ok(lhs)
    }

    fn parse_relational(&mut self) -> Result<Expr, ()> {
        let mut lhs = self.parse_shift()?;
        loop {
            let op = if self.consume_sym("<=") {
                BinOp::Le
            } else if self.consume_sym(">=") {
                BinOp::Ge
            } else if self.consume_sym("<") {
                BinOp::Lt
            } else if self.consume_sym(">") {
                BinOp::Gt
            } else {
                break;
            };
            let rhs = self.parse_shift()?;
            let sp = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        Ok(lhs)
    }

    fn parse_shift(&mut self) -> Result<Expr, ()> {
        let mut lhs = self.parse_add()?;
        loop {
            let op = if self.consume_sym("<<") {
                BinOp::Shl
            } else if self.consume_sym(">>") {
                BinOp::Shr
            } else {
                break;
            };
            let rhs = self.parse_add()?;
            let sp = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        Ok(lhs)
    }

    pub(super) fn parse_add(&mut self) -> Result<Expr, ()> {
        let mut lhs = self.parse_mul()?;
        loop {
            let op = if self.consume_sym("+") {
                BinOp::Add
            } else if self.consume_sym("-") {
                BinOp::Sub
            } else {
                break;
            };
            let rhs = self.parse_mul()?;
            let sp = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        Ok(lhs)
    }

    fn parse_mul(&mut self) -> Result<Expr, ()> {
        let mut lhs = self.parse_unary()?;
        loop {
            let op = if self.consume_sym("*") {
                BinOp::Mul
            } else if self.consume_sym("/") {
                BinOp::Div
            } else if self.consume_sym("%") {
                BinOp::Mod
            } else {
                break;
            };
            let rhs = self.parse_unary()?;
            let sp = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        Ok(lhs)
    }
}

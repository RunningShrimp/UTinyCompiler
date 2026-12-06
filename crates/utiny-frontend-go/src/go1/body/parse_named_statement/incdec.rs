use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Handles a postfix `++`/`--` statement.
    pub(super) fn parse_incdec_stmt(
        &mut self,
        first: &Token<'a>,
        lhs: &Expr,
        loc: &Local,
    ) -> Go1Result<Option<()>> {
        let inc_op = match self.cursor.peek().map(|t| t.text) {
            Some("++") => Some(BinOp::Add),
            Some("--") => Some(BinOp::Sub),
            _ => None,
        };
        let Some(inc_op) = inc_op else {
            return Ok(None);
        };
        self.mark_local_read(first.text);
        let op_span = self.cursor.tokens.next().unwrap().span.clone();
        let lty = lhs.concrete_ty();
        if !self.env.underlying(&lty).is_numeric() {
            return Err(go1_error(
                self.cursor.file,
                lhs.span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "inc/dec requires numeric operand",
            ));
        }
        let one = Expr {
            span: op_span.clone(),
            ty: None,
            multi: Vec::new(),
            kind: ExprKind::Const(ConstValue::Int(BigInt::one())),
        };
        let bin = self.check_binary(inc_op, op_span, lhs.clone(), one)?;
        self.store_lvalue(lhs, &bin, loc)?;
        Ok(Some(()))
    }

    /// Handles a compound assignment statement.
    pub(super) fn parse_compound_assign_stmt(
        &mut self,
        first: &Token<'a>,
        lhs: &Expr,
        loc: &Local,
    ) -> Go1Result<Option<()>> {
        let compound = match self.cursor.peek().map(|t| t.text) {
            Some("+=") => Some(BinOp::Add),
            Some("-=") => Some(BinOp::Sub),
            Some("*=") => Some(BinOp::Mul),
            Some("/=") => Some(BinOp::Div),
            Some("%=") => Some(BinOp::Rem),
            Some("&=") => Some(BinOp::BitAnd),
            Some("|=") => Some(BinOp::BitOr),
            Some("^=") => Some(BinOp::BitXor),
            Some("&^=") => Some(BinOp::BitClear),
            Some("<<=") => Some(BinOp::Shl),
            Some(">>=") => Some(BinOp::Shr),
            _ => None,
        };
        let Some(op) = compound else {
            return Ok(None);
        };
        self.mark_local_read(first.text);
        let op_span = self.cursor.tokens.next().unwrap().span.clone();
        let rhs = self.parse_expr(1)?;
        let bin = self.check_binary(op, op_span, lhs.clone(), rhs)?;
        self.store_lvalue(lhs, &bin, loc)?;
        Ok(Some(()))
    }
}

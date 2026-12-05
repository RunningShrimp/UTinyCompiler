use super::*;

impl<'a, 'project, 'facts> Parser<'a, 'project, 'facts> {
    pub(super) fn parse_call(&mut self, name: &Token<'a>) -> DiagnosticResult<Expression> {
        if self.local(name).is_some() {
            let mut error = source_error(
                self.cursor.file,
                name.span.clone(),
                "E-GO0-TYPE",
                "type_check",
                format!("cannot call local {:?}", name.text),
            );
            error.constraint_id = Some("type.call".to_owned());
            return Err(error);
        }
        let callee = self
            .definitions
            .get(name.text)
            .ok_or_else(|| self.binding_error(name, format!("unknown function {:?}", name.text)))?;
        let mut arguments = Vec::new();
        let closing = loop {
            if let Some(token) = self.cursor.peek().filter(|token| token.text == ")") {
                self.cursor.tokens.next();
                break token;
            }
            arguments.push(self.parse_expression(1)?);
            if self.cursor.peek().is_none_or(|token| token.text != ")") {
                self.cursor.expect(",")?;
            }
        };
        let span = name.span.start..closing.span.end;
        if arguments.len() != callee.params.len() {
            let mut error = source_error(
                self.cursor.file,
                span,
                "E-GO0-CALL-ARITY",
                "type_check",
                format!(
                    "function {:?} expects {} arguments, found {}",
                    name.text,
                    callee.params.len(),
                    arguments.len()
                ),
            );
            error.expected = Some(Box::new(callee.params.len().into()));
            error.actual = Some(Box::new(arguments.len().into()));
            error.constraint_id = Some("type.call".to_owned());
            error.related.push(related(
                callee.file,
                &callee.name.span,
                "function declared here",
            ));
            return Err(error);
        }
        for (argument, parameter) in arguments.iter().zip(&callee.params) {
            self.require_type(argument, &parameter.ty, "type.call")
                .map_err(|mut error| {
                    error.related.push(related(
                        callee.file,
                        &parameter.name.span,
                        "parameter declared here",
                    ));
                    error
                })?;
            self.require_i32_range(argument)?;
        }
        if let Some(facts) = self.facts.as_deref_mut() {
            facts.call(self.cursor.file, &name.span, self.function, name.text);
        }
        Ok(Expression {
            span,
            ty: callee.return_type,
            kind: ExpressionKind::Call {
                function: self.indices[name.text],
                arguments,
            },
        })
    }

    pub(super) fn parse_unary(&mut self, token: &Token<'_>) -> Result<Expression, Box<Diagnostic>> {
        let mut value = self.parse_operand()?;
        let span = token.span.start..value.span.end;
        match token.text {
            "+" => {
                self.require_type(&value, &ValueType::I32, "expr.operators")?;
                value.span = span;
                Ok(value)
            }
            "-" => {
                self.require_type(&value, &ValueType::I32, "expr.operators")?;
                if let ExpressionKind::Integer(integer) = value.kind {
                    return Ok(Expression::integer(span, integer.negated()));
                }
                Ok(Expression {
                    span,
                    ty: ValueType::I32,
                    kind: ExpressionKind::Unary(
                        self.wrapping(I32Op::Neg, &token.span),
                        Box::new(value),
                    ),
                })
            }
            _ => {
                self.require_type(&value, &ValueType::Bool, "operator.conditions")?;
                if let ExpressionKind::Boolean(boolean) = value.kind {
                    return Ok(Expression::boolean(span, !boolean));
                }
                Ok(Expression {
                    span,
                    ty: ValueType::Bool,
                    kind: ExpressionKind::Unary(Instruction::Not, Box::new(value)),
                })
            }
        }
    }

    pub(super) fn check_binary(
        &self,
        op: BinaryOp,
        operator_span: Range<usize>,
        left: Expression,
        right: Expression,
    ) -> Result<Expression, Box<Diagnostic>> {
        let span = left.span.start..right.span.end;
        let operand_ty = match op {
            BinaryOp::And | BinaryOp::Or => ValueType::Bool,
            BinaryOp::Compare(CompareOp::Eq | CompareOp::Ne) => left.ty,
            _ => ValueType::I32,
        };
        self.require_type(&left, &operand_ty, "expr.operators")?;
        self.require_type(&right, &operand_ty, "expr.operators")?;

        if matches!(op, BinaryOp::Arithmetic(I32Op::Div | I32Op::Rem))
            && matches!(&right.kind, ExpressionKind::Integer(integer) if integer.is_zero())
        {
            let mut diagnostic = source_error(
                self.cursor.file,
                right.span,
                "E-GO0-DIV-ZERO",
                "type_check",
                "constant zero divisor",
            );
            diagnostic.constraint_id = Some("arith.divide".to_owned());
            return Err(diagnostic);
        }
        if let (ExpressionKind::Integer(lhs), ExpressionKind::Integer(rhs)) =
            (&left.kind, &right.kind)
        {
            return Ok(fold_integer(op, lhs, rhs, span));
        }
        if let (ExpressionKind::Boolean(lhs), ExpressionKind::Boolean(rhs)) =
            (&left.kind, &right.kind)
        {
            let result = match op {
                BinaryOp::And => *lhs && *rhs,
                BinaryOp::Or => *lhs || *rhs,
                BinaryOp::Compare(CompareOp::Eq) => lhs == rhs,
                BinaryOp::Compare(CompareOp::Ne) => lhs != rhs,
                _ => unreachable!("operator types were checked"),
            };
            return Ok(Expression::boolean(span, result));
        }
        self.require_i32_range(&left)?;
        self.require_i32_range(&right)?;
        let ty = if matches!(op, BinaryOp::Arithmetic(_)) {
            ValueType::I32
        } else {
            ValueType::Bool
        };
        Ok(Expression {
            span,
            ty,
            kind: ExpressionKind::Binary {
                operator: op,
                operator_span,
                left: Box::new(left),
                right: Box::new(right),
            },
        })
    }

    pub(super) fn require_type(
        &self,
        value: &Expression,
        expected: &ValueType,
        constraint: &str,
    ) -> Result<(), Box<Diagnostic>> {
        if value.ty == *expected {
            return Ok(());
        }
        Err(self.type_error(value.span.clone(), expected, &value.ty, constraint))
    }

    pub(super) fn type_error(
        &self,
        span: Range<usize>,
        expected: &ValueType,
        actual: &ValueType,
        constraint: &str,
    ) -> Box<Diagnostic> {
        let expected = type_name(expected);
        let actual = type_name(actual);
        let mut error = source_error(
            self.cursor.file,
            span,
            "E-GO0-TYPE",
            "type_check",
            format!("expected {expected} expression, found {actual}"),
        );
        error.expected = Some(Box::new(expected.into()));
        error.actual = Some(Box::new(actual.into()));
        error.constraint_id = Some(constraint.to_owned());
        error
    }

    pub(super) fn require_i32_range(&self, value: &Expression) -> Result<(), Box<Diagnostic>> {
        if matches!(&value.kind, ExpressionKind::Integer(integer) if integer.as_i32().is_none()) {
            return Err(self.constant_range(value.span.clone()));
        }
        Ok(())
    }

    fn constant_range(&self, span: Range<usize>) -> Box<Diagnostic> {
        let mut diagnostic = source_error(
            self.cursor.file,
            span,
            "E-GO0-CONST-RANGE",
            "type_check",
            "integer constant is outside the supported range",
        );
        diagnostic.constraint_id = Some("type.materialize".to_owned());
        diagnostic
    }
}

use super::*;

impl<'a, 'project, 'facts> Parser<'a, 'project, 'facts> {
    pub(super) fn parse_loop_control(&mut self) -> DiagnosticResult<()> {
        let token = self.cursor.tokens.next().expect("loop control token");
        let Some(context) = self.loops.last_mut() else {
            let mut error = source_error(
                self.cursor.file,
                token.span.clone(),
                "E-GO0-LOOP-CONTROL",
                "bind",
                format!("{} requires an enclosing loop", token.text),
            );
            error.constraint_id = Some("stmt.loop_control".to_owned());
            return Err(error);
        };
        if token.text == "break" {
            context.has_break = true;
            context.break_blocks.extend(self.current_block.take());
        } else {
            let target = context.continue_block;
            self.jump_to(target);
        }
        Ok(())
    }

    pub(super) fn parse_condition(&mut self) -> DiagnosticResult<Expression> {
        let condition = self.parse_expression(1)?;
        self.require_type(&condition, &ValueType::Bool, "operator.conditions")?;
        Ok(condition)
    }

    pub(super) fn branch_on(
        &mut self,
        condition: &Expression,
    ) -> DiagnosticResult<(Option<usize>, Option<usize>)> {
        if self.current_block.is_none() {
            return Ok((None, None));
        }
        self.emit_expression(condition)?;
        let if_true = self.new_block();
        let if_false = self.new_block();
        self.end_block(Terminator::Branch { if_true, if_false });
        Ok((Some(if_true), Some(if_false)))
    }

    pub(super) fn jump_to(&mut self, target: Option<usize>) {
        if let Some(target) = target {
            self.end_block(Terminator::Jump { target });
        }
    }

    pub(super) fn parse_var(&mut self) -> Result<(), Box<Diagnostic>> {
        self.cursor.expect("var")?;
        let name = self.cursor.expect_identifier()?;
        let ty = self.cursor.expect_type()?;
        let value = if self.cursor.consume("=") {
            self.parse_expression(1)?
        } else {
            let kind = match ty {
                ValueType::I32 => ExpressionKind::Integer(Integer::default()),
                ValueType::Bool => ExpressionKind::Boolean(false),
                ValueType::Unit => unreachable!("Go0 locals are int or bool"),
            };
            Expression {
                span: name.span.clone(),
                ty,
                kind,
            }
        };
        self.declare(name, ty, &value)
    }

    pub(super) fn parse_named_statement(&mut self) -> DiagnosticResult<()> {
        let name = self.cursor.expect_identifier()?;
        if self.cursor.consume("(") {
            let call = self.parse_call(name)?;
            self.emit_expression(&call)?;
            if call.ty != ValueType::Unit {
                self.emit(Instruction::Drop);
            }
            return Ok(());
        }
        self.parse_assignment(name, true)
    }

    pub(super) fn parse_assignment(
        &mut self,
        name: &'a Token<'a>,
        allow_short_decl: bool,
    ) -> DiagnosticResult<()> {
        if allow_short_decl && self.cursor.consume(":=") {
            let value = self.parse_expression(1)?;
            return self.declare(name, value.ty, &value);
        }
        self.cursor.expect("=")?;
        let local = *self.lookup(name)?;
        if let Some(facts) = self.facts.as_deref_mut() {
            facts.local(self.cursor.file, &name.span, &local.declaration.span);
        }
        let value = self.parse_expression(1)?;
        self.store(&local, &value)
    }

    fn declare(
        &mut self,
        name: &'a Token<'a>,
        ty: ValueType,
        value: &Expression,
    ) -> Result<(), Box<Diagnostic>> {
        if let Some(previous) = self.scopes.last().and_then(|scope| scope.get(name.text)) {
            return Err(self.duplicate_binding_error(
                name,
                previous.declaration,
                format!("duplicate local {:?}", name.text),
                "scope.lexical",
            ));
        }
        let local = Local {
            slot: self.new_local(ty, name.span.clone())?,
            ty,
            declaration: name,
        };
        self.store(&local, value)?;
        if let Some(facts) = self.facts.as_deref_mut() {
            facts.declare(
                name.text,
                self.cursor.file,
                &name.span,
                EntityKind::Local(ty),
            );
        }
        self.scopes
            .last_mut()
            .expect("inside a block")
            .insert(name.text, local);
        Ok(())
    }

    fn store(&mut self, local: &Local<'_>, value: &Expression) -> Result<(), Box<Diagnostic>> {
        self.require_type(value, &local.ty, "type.assignment")?;
        self.require_i32_range(value)?;
        self.emit_expression(value)?;
        self.emit(Instruction::StoreLocal(local.slot));
        Ok(())
    }

    pub(super) fn parse_expression(
        &mut self,
        min_precedence: u8,
    ) -> Result<Expression, Box<Diagnostic>> {
        let mut left = self.parse_operand()?;
        while let Some((op, precedence)) = self
            .cursor
            .peek()
            .and_then(|token| binary_operator(token.text))
        {
            if precedence < min_precedence {
                break;
            }
            let operator = self
                .cursor
                .tokens
                .next()
                .expect("operator was just inspected");
            let right = self.parse_expression(precedence + 1)?;
            left = self.check_binary(op, operator.span.clone(), left, right)?;
        }
        Ok(left)
    }

    pub(super) fn parse_operand(&mut self) -> Result<Expression, Box<Diagnostic>> {
        let token = self
            .cursor
            .tokens
            .next()
            .ok_or_else(|| self.cursor.error("expected expression"))?;
        let span = token.span.clone();
        match token.text {
            "+" | "-" | "!" => self.parse_unary(token),
            "(" => {
                let mut value = self.parse_expression(1)?;
                let end = self
                    .cursor
                    .peek()
                    .map_or(self.cursor.source_len, |closing| closing.span.end);
                self.cursor.expect(")")?;
                value.span = span.start..end;
                Ok(value)
            }
            "true" => Ok(Expression::boolean(span, true)),
            "false" => Ok(Expression::boolean(span, false)),
            number if number.as_bytes()[0].is_ascii_digit() => {
                Ok(Expression::integer(span, Integer::from_decimal(number)))
            }
            name if is_identifier(name) => {
                if self.cursor.consume("(") {
                    let call = self.parse_call(token)?;
                    if call.ty == ValueType::Unit {
                        let mut error = source_error(
                            self.cursor.file,
                            call.span,
                            "E-GO0-TYPE",
                            "type_check",
                            "a call without a result can only be used as a statement",
                        );
                        error.constraint_id = Some("type.call".to_owned());
                        return Err(error);
                    }
                    return Ok(call);
                }
                let local = *self.lookup(token)?;
                if let Some(facts) = self.facts.as_deref_mut() {
                    facts.local(self.cursor.file, &token.span, &local.declaration.span);
                }
                Ok(Expression {
                    span,
                    ty: local.ty,
                    kind: ExpressionKind::Load(local.slot),
                })
            }
            _ => Err(syntax_error(self.cursor.file, span, "expected expression")),
        }
    }
}

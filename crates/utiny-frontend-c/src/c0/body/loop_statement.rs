use super::*;

impl<'a> Lowerer<'a, '_> {
    pub(super) fn loop_statement(
        &mut self,
        init: Option<&'a Statement>,
        condition: Option<&'a Expr>,
        post: Option<&'a Statement>,
        body: &'a Statement,
    ) -> C0Result<bool> {
        self.scopes.push(BTreeMap::new());
        if let Some(init) = init {
            self.statement(init)?;
        }
        let head = self.new_reachable_block();
        self.jump(head);
        self.current = head;
        let (body_block, mut exit) = if let Some(condition) = condition {
            self.condition(condition)?;
            self.branch()
        } else {
            (head, None)
        };
        let next = if let Some(post) = post {
            let post_block = head.map(|_| self.new_block());
            self.current = post_block;
            self.statement(post)?;
            self.jump(head);
            post_block
        } else {
            head
        };
        self.loops.push(Loop {
            next,
            breaks: Vec::new(),
            has_break: false,
        });
        self.current = body_block;
        self.statement(body)?;
        self.jump(next);
        let context = self.loops.pop().expect("inside loop");
        if !context.breaks.is_empty() {
            let target = *exit.get_or_insert_with(|| self.new_block());
            for block in context.breaks {
                self.blocks[block].terminator = Terminator::Jump { target };
            }
        }
        self.current = exit;
        self.scopes.pop();
        Ok(condition.is_none() && !context.has_break)
    }

    pub(super) fn expression(&mut self, expr: &'a Expr) -> C0Result<ValueType> {
        match expr {
            Expr::Number(number, _) => self.emit(Instruction::ConstI32(*number)),
            Expr::Variable(name, span) => {
                let local = self.require_local(name, span)?;
                if !local.initialized {
                    let mut error = self.error(
                        span.clone(),
                        "E-C0-UNINITIALIZED",
                        format!("{name} is read during its initialization"),
                        "decl.local",
                    );
                    error.related.push(related(
                        self.file,
                        local.declaration,
                        "binding being initialized",
                    ));
                    return Err(error);
                }
                if let Some(facts) = self.facts.as_deref_mut() {
                    facts.local(self.file, span, local.declaration);
                }
                self.emit(Instruction::LoadLocal(local.slot));
            }
            Expr::Group(value, _) => return self.expression(value),
            Expr::Positive(value, _) => self.integer(value)?,
            Expr::Unary(op, value, span) => {
                self.integer(value)?;
                self.emit(self.checked(*op, span));
            }
            Expr::Not(value, _) => {
                self.condition(value)?;
                self.boolean_to_integer(0, 1, expr.span())?;
            }
            Expr::Binary(BinaryOp::And, left, right, _) => self.logical(left, right, false)?,
            Expr::Binary(BinaryOp::Or, left, right, _) => self.logical(left, right, true)?,
            Expr::Binary(operator, left, right, span) => {
                self.ordered_integers(&[left, right])?;
                match operator {
                    BinaryOp::Arithmetic(op) => self.emit(self.checked(*op, span)),
                    BinaryOp::Compare(op) => {
                        self.emit(Instruction::Compare(*op));
                        self.boolean_to_integer(1, 0, span.clone())?;
                    }
                    _ => unreachable!("logical expression uses dedicated lowering"),
                }
            }
            Expr::Call(name, args, span, declared) => {
                return self.call(name, args, span, *declared);
            }
        }
        Ok(ValueType::I32)
    }

    fn call(
        &mut self,
        name: &str,
        arguments: &'a [Expr],
        span: &Range<usize>,
        declared: bool,
    ) -> C0Result<ValueType> {
        if self.local(name).is_some() {
            return Err(source_type_error(
                self.file,
                span.clone(),
                "a local int value is not callable",
            ));
        }
        if !declared {
            return Err(self.error(
                span.clone(),
                "E-C0-DECLARATION",
                format!("function {name} is not declared at this point"),
                "decl.function",
            ));
        }
        let signature = &self.symbols.signatures[name];
        if signature.params.len() != arguments.len() {
            let mut error = self.error(
                span.clone(),
                "E-C0-CALL-TYPE",
                "argument count does not match function signature",
                "decl.parameter",
            );
            error.expected = Some(Box::new(signature.params.len().into()));
            error.actual = Some(Box::new(arguments.len().into()));
            self.relate_function(&mut error, name);
            return Err(error);
        }
        let Some(&function) = self.symbols.indices.get(name) else {
            let mut error = self.error(
                span.clone(),
                "E-C0-UNDEFINED-FUNCTION",
                format!("function {name} has no definition"),
                "decl.function",
            );
            self.relate_function(&mut error, name);
            return Err(error);
        };
        let values = arguments.iter().collect::<Vec<_>>();
        self.ordered_integers(&values)?;
        if let Some(facts) = self.facts.as_deref_mut() {
            facts.call(self.file, span, self.function, name);
        }
        self.emit(Instruction::Call { function });
        Ok(signature.return_type)
    }

    fn relate_function(&self, error: &mut super::super::Diagnostic, name: &str) {
        let span = &self.symbols.spans[name];
        error.related.push(related(
            &span.file,
            &(span.start..span.end),
            "function declared here",
        ));
    }

    pub(super) fn integer(&mut self, expr: &'a Expr) -> C0Result<()> {
        if self.expression(expr)? != ValueType::I32 {
            return Err(source_type_error(
                self.file,
                expr.span(),
                "expected an int value",
            ));
        }
        Ok(())
    }

    fn ordered_integers(&mut self, values: &[&'a Expr]) -> C0Result<()> {
        // Branch edges require an empty stack. Preserve already evaluated operands in locals.
        if self.current.is_some() && values.iter().skip(1).any(|value| value.can_branch()) {
            let mut slots = Vec::with_capacity(values.len());
            for value in values {
                self.integer(value)?;
                let slot = self.slot(value.span())?;
                self.emit(Instruction::StoreLocal(slot));
                slots.push(slot);
            }
            for slot in slots {
                self.emit(Instruction::LoadLocal(slot));
            }
        } else {
            for value in values {
                self.integer(value)?;
            }
        }
        Ok(())
    }

    pub(super) fn condition(&mut self, value: &'a Expr) -> C0Result<()> {
        self.integer(value)?;
        self.emit(Instruction::ConstI32(0));
        self.emit(Instruction::Compare(CompareOp::Ne));
        Ok(())
    }

    fn logical(&mut self, left: &'a Expr, right: &'a Expr, short_value: bool) -> C0Result<()> {
        self.condition(left)?;
        if self.current.is_none() {
            return self.integer(right);
        }
        let result = self.slot(left.span())?;
        let (yes, no) = self.branch();
        let (skip, evaluate) = if short_value { (yes, no) } else { (no, yes) };
        let join = self.new_block();
        self.current = skip;
        self.emit(Instruction::ConstI32(i32::from(short_value)));
        self.emit(Instruction::StoreLocal(result));
        self.jump(Some(join));
        self.current = evaluate;
        self.condition(right)?;
        self.boolean_to_integer(1, 0, right.span())?;
        self.emit(Instruction::StoreLocal(result));
        self.jump(Some(join));
        self.current = Some(join);
        self.emit(Instruction::LoadLocal(result));
        Ok(())
    }

    fn boolean_to_integer(
        &mut self,
        yes_value: i32,
        no_value: i32,
        span: Range<usize>,
    ) -> C0Result<()> {
        // Declare the result before branching so both arms initialize the same slot.
        if self.current.is_none() {
            return Ok(());
        }
        let result = self.slot(span)?;
        let (yes, no) = self.branch();
        let join = self.new_block();
        for (block, value) in [(yes, yes_value), (no, no_value)] {
            self.current = block;
            self.emit(Instruction::ConstI32(value));
            self.emit(Instruction::StoreLocal(result));
            self.jump(Some(join));
        }
        self.current = Some(join);
        self.emit(Instruction::LoadLocal(result));
        Ok(())
    }

    pub(super) fn require_local(&self, name: &str, span: &Range<usize>) -> C0Result<Local<'a>> {
        self.local(name).ok_or_else(|| {
            self.error(
                span.clone(),
                "E-C0-DECLARATION",
                format!("unknown local {name}"),
                "scope.lexical",
            )
        })
    }

    fn local(&self, name: &str) -> Option<Local<'a>> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).copied())
    }

    pub(super) fn error(
        &self,
        span: Range<usize>,
        code: &str,
        message: impl Into<String>,
        constraint: &str,
    ) -> Box<super::super::Diagnostic> {
        let mut diagnostic = source_type_error(self.file, span, &message.into());
        diagnostic.code = code.to_owned();
        diagnostic.constraint_id = Some(constraint.to_owned());
        diagnostic
    }
}

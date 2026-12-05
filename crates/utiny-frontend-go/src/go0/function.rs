use super::*;

impl<'a, 'project, 'facts> Parser<'a, 'project, 'facts> {
    pub(super) fn function(
        declaration: &FunctionDecl<'a>,
        definitions: &'project BTreeMap<&'a str, FunctionDecl<'a>>,
        indices: &'project BTreeMap<&'a str, usize>,
        emit_ir: bool,
        facts: Option<&'facts mut AnalysisFacts>,
    ) -> DiagnosticResult<Option<FunctionIr>> {
        let mut parser = Self {
            cursor: Cursor::new(
                declaration.body,
                declaration.file,
                declaration
                    .body
                    .last()
                    .expect("function body contains braces")
                    .span
                    .end,
            ),
            definitions,
            indices,
            return_type: declaration.return_type,
            function: declaration.name.text,
            facts,
            emit_ir,
            scopes: vec![BTreeMap::new()],
            loops: Vec::new(),
            blocks: Vec::new(),
            current_block: None,
            next_slot: declaration.params.len(),
        };
        for (slot, parameter) in declaration.params.iter().enumerate() {
            let local = Local {
                slot,
                ty: parameter.ty,
                declaration: parameter.name,
            };
            if let Some(previous) = parser.scopes[0].insert(parameter.name.text, local) {
                return Err(parser.duplicate_binding_error(
                    parameter.name,
                    previous.declaration,
                    format!("duplicate parameter {:?}", parameter.name.text),
                    "decl.parameter",
                ));
            }
            if let Some(facts) = parser.facts.as_deref_mut() {
                facts.declare(
                    parameter.name.text,
                    declaration.file,
                    &parameter.name.span,
                    EntityKind::Parameter(parameter.ty),
                );
            }
        }
        parser.current_block = Some(parser.new_block());
        let terminates = parser.parse_block_contents()?;
        if !terminates && declaration.return_type != ValueType::Unit {
            let mut error = source_error(
                declaration.file,
                declaration
                    .body
                    .last()
                    .expect("function body contains braces")
                    .span
                    .clone(),
                "E-GO0-RETURN",
                "type_check",
                format!(
                    "function {:?} can end without returning a value",
                    declaration.name.text
                ),
            );
            error.constraint_id = Some("return.paths".to_owned());
            return Err(error);
        }
        Ok(emit_ir.then(|| FunctionIr {
            name: declaration.name.text.to_owned(),
            params: declaration
                .params
                .iter()
                .map(|parameter| parameter.ty)
                .collect(),
            return_type: declaration.return_type,
            entry: 0,
            blocks: parser.blocks,
        }))
    }

    fn parse_block(&mut self) -> DiagnosticResult<bool> {
        self.scopes.push(BTreeMap::new());
        let terminates = self.parse_block_contents()?;
        self.scopes.pop();
        Ok(terminates)
    }

    fn parse_block_contents(&mut self) -> DiagnosticResult<bool> {
        self.cursor.expect("{")?;
        let mut terminates = false;
        while !self.cursor.consume("}") {
            if self.cursor.consume(";") {
                continue;
            }
            terminates = self.parse_statement()?;
            if self.cursor.consume("}") {
                break;
            }
            self.cursor.expect(";")?;
        }
        Ok(terminates)
    }

    fn parse_statement(&mut self) -> DiagnosticResult<bool> {
        match self.cursor.peek().map(|token| token.text) {
            Some("{") => self.parse_block(),
            Some("if") => self.parse_if(),
            Some("for") => self.parse_for(),
            Some("break" | "continue") => self.parse_loop_control().map(|()| false),
            Some("var") => self.parse_var().map(|()| false),
            Some("return") => self.parse_return().map(|()| true),
            Some(name) if is_identifier(name) => self.parse_named_statement().map(|()| false),
            _ => Err(self.cursor.error("expected Go0 statement")),
        }
    }

    fn parse_return(&mut self) -> DiagnosticResult<()> {
        let keyword = self.cursor.peek().expect("return token");
        self.cursor.expect("return")?;
        let empty = self
            .cursor
            .peek()
            .is_none_or(|token| matches!(token.text, "}" | ";"));
        if empty && self.return_type != ValueType::Unit {
            return Err(self.type_error(
                keyword.span.clone(),
                &self.return_type,
                &ValueType::Unit,
                "return.paths",
            ));
        }
        if !empty {
            let value = self.parse_expression(1)?;
            self.require_type(&value, &self.return_type, "return.paths")?;
            self.require_i32_range(&value)?;
            self.emit_expression(&value)?;
        }
        self.end_block(Terminator::Return);
        Ok(())
    }

    fn parse_if(&mut self) -> DiagnosticResult<bool> {
        self.cursor.expect("if")?;
        let condition = self.parse_condition()?;
        let (then_block, else_block) = self.branch_on(&condition)?;
        self.current_block = then_block;
        let then_terminates = self.parse_block()?;
        let then_end = self.current_block;

        self.current_block = else_block;
        let else_terminates = if self.cursor.consume("else") {
            if self.cursor.peek().is_some_and(|token| token.text == "if") {
                self.parse_if()?
            } else {
                self.parse_block()?
            }
        } else {
            false
        };
        if let (Some(then_end), Some(else_end)) = (then_end, self.current_block) {
            let join = self.new_block();
            self.blocks[then_end].terminator = Terminator::Jump { target: join };
            self.blocks[else_end].terminator = Terminator::Jump { target: join };
            self.current_block = Some(join);
        } else {
            self.current_block = self.current_block.or(then_end);
        }
        Ok(then_terminates && else_terminates)
    }

    fn parse_for(&mut self) -> DiagnosticResult<bool> {
        self.cursor.expect("for")?;
        self.reject_range_clause()?;
        self.scopes.push(BTreeMap::new());
        let has_clause = self.parse_for_init()?;
        let head = self.current_block.map(|_| self.new_block());
        self.jump_to(head);
        self.current_block = head;

        let condition = if self
            .cursor
            .peek()
            .is_some_and(|token| token.text == "{" || (has_clause && token.text == ";"))
        {
            None
        } else {
            Some(self.parse_condition()?)
        };
        if has_clause {
            self.cursor.expect(";")?;
        }
        let (body, mut exit) = match &condition {
            Some(condition) => self.branch_on(condition)?,
            None => (head, None),
        };

        let continue_block = if has_clause && self.cursor.peek().is_some_and(|t| t.text != "{") {
            let post = head.map(|_| self.new_block());
            self.current_block = post;
            let name = self.cursor.expect_identifier()?;
            self.parse_assignment(name, false)?;
            self.jump_to(head);
            post
        } else {
            head
        };
        self.loops.push(LoopContext {
            continue_block,
            break_blocks: Vec::new(),
            has_break: false,
        });
        self.current_block = body;
        self.parse_block()?;
        self.jump_to(continue_block);

        let context = self.loops.pop().expect("loop context was pushed");
        if !context.break_blocks.is_empty() {
            let target = *exit.get_or_insert_with(|| self.new_block());
            for block in context.break_blocks {
                self.blocks[block].terminator = Terminator::Jump { target };
            }
        }
        self.current_block = exit;
        self.scopes.pop();
        Ok(condition.is_none() && !context.has_break)
    }

    fn reject_range_clause(&self) -> DiagnosticResult<()> {
        let tokens = self.cursor.tokens.as_slice();
        let (range, operand) = match tokens {
            [range, operand, ..] if range.text == "range" => (range, operand),
            [name, assignment, range, operand, ..]
                if (is_identifier(name.text) || name.text == "_")
                    && matches!(assignment.text, "=" | ":=")
                    && range.text == "range" =>
            {
                (range, operand)
            }
            [first, comma, second, assignment, range, operand, ..]
                if (is_identifier(first.text) || first.text == "_")
                    && comma.text == ","
                    && (is_identifier(second.text) || second.text == "_")
                    && matches!(assignment.text, "=" | ":=")
                    && range.text == "range" =>
            {
                (range, operand)
            }
            _ => return Ok(()),
        };
        if matches!(operand.text, "{" | "}" | ";") {
            return Ok(());
        }
        Err(utiny_frontend_spi::unsupported_feature(
            self.cursor.file,
            range.span.clone(),
            "stmt.range",
            "range clauses are outside the Go0 profile",
            "use a conditional or three-clause for loop",
        ))
    }

    fn parse_for_init(&mut self) -> DiagnosticResult<bool> {
        if self.cursor.consume(";") {
            return Ok(true);
        }
        let tokens = self.cursor.tokens.as_slice();
        if matches!(tokens, [name, operator, ..] if is_identifier(name.text) && matches!(operator.text, "=" | ":="))
        {
            let name = self.cursor.expect_identifier()?;
            self.parse_assignment(name, true)?;
            self.cursor.expect(";")?;
            return Ok(true);
        }
        Ok(false)
    }
}

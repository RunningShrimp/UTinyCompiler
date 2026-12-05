use super::*;

impl<'a, 'project, 'facts> Parser<'a, 'project, 'facts> {
    pub(super) fn emit_expression(&mut self, value: &Expression) -> DiagnosticResult<()> {
        if !self.emit_ir || self.current_block.is_none() {
            return Ok(());
        }
        match &value.kind {
            ExpressionKind::Integer(value) => self.emit(Instruction::ConstI32(
                value.as_i32().expect("checked Go0 integer materialization"),
            )),
            ExpressionKind::Boolean(value) => self.emit(Instruction::ConstBool(*value)),
            ExpressionKind::Load(slot) => self.emit(Instruction::LoadLocal(*slot)),
            ExpressionKind::Call {
                function,
                arguments,
            } => {
                self.emit_call(*function, arguments)?;
            }
            ExpressionKind::Unary(op, operand) => {
                self.emit_expression(operand)?;
                self.emit(op.clone());
            }
            ExpressionKind::Binary {
                operator: BinaryOp::And,
                left,
                right,
                ..
            } => self.emit_logical(left, right, false)?,
            ExpressionKind::Binary {
                operator: BinaryOp::Or,
                left,
                right,
                ..
            } => self.emit_logical(left, right, true)?,
            ExpressionKind::Binary {
                operator,
                operator_span,
                left,
                right,
            } => {
                self.emit_expression(left)?;
                if right.can_branch() {
                    // Branch edges require an empty stack. Spill the already evaluated left operand.
                    let left_slot = self.new_local(left.ty, left.span.clone())?;
                    self.emit(Instruction::StoreLocal(left_slot));
                    self.emit_expression(right)?;
                    let right_slot = self.new_local(right.ty, right.span.clone())?;
                    self.emit(Instruction::StoreLocal(right_slot));
                    self.emit(Instruction::LoadLocal(left_slot));
                    self.emit(Instruction::LoadLocal(right_slot));
                } else {
                    self.emit_expression(right)?;
                }
                let instruction = match operator {
                    BinaryOp::Arithmetic(op) => self.wrapping(*op, operator_span),
                    BinaryOp::Compare(op) => Instruction::Compare(*op),
                    _ => unreachable!("logical operators have dedicated lowering"),
                };
                self.emit(instruction);
            }
        }
        Ok(())
    }

    fn emit_call(&mut self, function: usize, arguments: &[Expression]) -> DiagnosticResult<()> {
        if arguments.iter().skip(1).any(Expression::can_branch) {
            // Branch edges require an empty stack. Keep evaluated arguments in temporaries.
            let mut slots = Vec::with_capacity(arguments.len());
            for argument in arguments {
                self.emit_expression(argument)?;
                let slot = self.new_local(argument.ty, argument.span.clone())?;
                self.emit(Instruction::StoreLocal(slot));
                slots.push(slot);
            }
            for slot in slots {
                self.emit(Instruction::LoadLocal(slot));
            }
        } else {
            for argument in arguments {
                self.emit_expression(argument)?;
            }
        }
        self.emit(Instruction::Call { function });
        Ok(())
    }

    pub(super) fn wrapping(&self, op: I32Op, span: &Range<usize>) -> Instruction {
        Instruction::I32OpAt {
            op,
            overflow: Overflow::Wrapping,
            source: SourceSpan {
                file: self.cursor.file.to_owned(),
                start: span.start,
                end: span.end,
            },
        }
    }

    fn emit_logical(
        &mut self,
        left: &Expression,
        right: &Expression,
        short_value: bool,
    ) -> DiagnosticResult<()> {
        let output = self.new_local(ValueType::Bool, left.span.start..right.span.end)?;
        self.emit_expression(left)?;
        let short = self.new_block();
        let evaluate = self.new_block();
        let join = self.new_block();
        let (if_true, if_false) = if short_value {
            (short, evaluate)
        } else {
            (evaluate, short)
        };
        self.end_block(Terminator::Branch { if_true, if_false });

        self.current_block = Some(short);
        self.emit(Instruction::ConstBool(short_value));
        self.emit(Instruction::StoreLocal(output));
        self.end_block(Terminator::Jump { target: join });

        self.current_block = Some(evaluate);
        self.emit_expression(right)?;
        self.emit(Instruction::StoreLocal(output));
        self.end_block(Terminator::Jump { target: join });

        self.current_block = Some(join);
        self.emit(Instruction::LoadLocal(output));
        Ok(())
    }

    pub(super) fn lookup(&self, name: &Token<'_>) -> Result<&Local<'a>, Box<Diagnostic>> {
        self.local(name)
            .ok_or_else(|| self.binding_error(name, format!("unknown local {:?}", name.text)))
    }

    pub(super) fn local(&self, name: &Token<'_>) -> Option<&Local<'a>> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name.text))
    }

    pub(super) fn binding_error(&self, name: &Token<'_>, message: String) -> Box<Diagnostic> {
        source_error(
            self.cursor.file,
            name.span.clone(),
            "E-GO0-BIND",
            "bind",
            message,
        )
    }

    pub(super) fn duplicate_binding_error(
        &self,
        name: &Token<'_>,
        previous: &Token<'_>,
        message: String,
        constraint: &str,
    ) -> Box<Diagnostic> {
        let mut error = self.binding_error(name, message);
        error.constraint_id = Some(constraint.to_owned());
        error.related.push(related(
            self.cursor.file,
            &previous.span,
            "first declared here",
        ));
        error
    }

    pub(super) fn new_block(&mut self) -> usize {
        let index = self.blocks.len();
        self.blocks.push(BlockIr {
            instructions: Vec::new(),
            terminator: Terminator::Return,
        });
        index
    }

    pub(super) fn end_block(&mut self, terminator: Terminator) {
        if let Some(index) = self.current_block.take() {
            self.blocks[index].terminator = terminator;
        }
    }

    pub(super) fn new_local(
        &mut self,
        ty: ValueType,
        span: Range<usize>,
    ) -> DiagnosticResult<usize> {
        let slot = self.next_slot;
        utiny_frontend_spi::local_slot_limit(self.cursor.file, span, slot)?;
        self.next_slot += 1;
        self.emit(Instruction::Local(slot, ty));
        Ok(slot)
    }

    pub(super) fn emit(&mut self, instruction: Instruction) {
        if self.emit_ir {
            if let Some(index) = self.current_block {
                self.blocks[index].instructions.push(instruction);
            }
        }
    }
}

pub(super) fn fold_integer(
    op: BinaryOp,
    left: &Integer,
    right: &Integer,
    span: Range<usize>,
) -> Expression {
    match op {
        BinaryOp::Arithmetic(op) => {
            let result = match op {
                I32Op::Add => left.add(right),
                I32Op::Sub => left.sub(right),
                I32Op::Mul => left.mul(right),
                I32Op::Div => left.div_rem(right).0,
                I32Op::Rem => left.div_rem(right).1,
                I32Op::Neg => unreachable!("binary operator cannot negate"),
            };
            Expression::integer(span, result)
        }
        BinaryOp::Compare(op) => {
            let result = match op {
                CompareOp::Eq => left == right,
                CompareOp::Ne => left != right,
                CompareOp::Lt => left < right,
                CompareOp::Le => left <= right,
                CompareOp::Gt => left > right,
                CompareOp::Ge => left >= right,
            };
            Expression::boolean(span, result)
        }
        _ => unreachable!("operator types were checked"),
    }
}

pub(super) fn type_name(ty: &ValueType) -> &'static str {
    match ty {
        ValueType::I32 => "int",
        ValueType::Bool => "bool",
        ValueType::Unit => "unit",
    }
}

pub(super) fn syntax_error(
    file: &str,
    span: Range<usize>,
    message: impl Into<String>,
) -> Box<Diagnostic> {
    source_error(file, span, "E-GO0-SYNTAX", "parse", message)
}

pub(super) fn source_error(
    file: &str,
    span: Range<usize>,
    code: &str,
    stage: &str,
    message: impl Into<String>,
) -> Box<Diagnostic> {
    let mut diagnostic = Diagnostic::project_config(
        code,
        message,
        "write a go0/0.1 package main with a func main() entry",
    );
    diagnostic.stage = stage.to_owned();
    diagnostic.category = "user_source".to_owned();
    diagnostic.primary = Some(Box::new(SourceSpan {
        file: file.to_owned(),
        start: span.start,
        end: span.end,
    }));
    diagnostic
}

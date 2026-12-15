use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Parses and lowers a GNU extended inline assembly statement:
    ///
    /// `asm [volatile] [inline] ( template
    ///     [ : output-operands [ : input-operands [ : clobbers ] ] ] ) ;`
    ///
    /// The asm spellings (`asm`, `__asm`, `__asm__`, `asm_inline`) are only
    /// keywords under the `c11-native` profile; other profiles never reach
    /// this arm and keep treating them as plain identifiers. Each output
    /// operand lowers to the address of its lvalue (the C emitter prints the
    /// pointer dereferenced through the operand's pointee type); each input
    /// operand lowers to its value. `asm goto` is rejected: the portable VM
    /// cannot model control transfers out of an opaque asm statement.
    pub(super) fn parse_asm_statement(&mut self) -> C11Result<bool> {
        let start = self.current_span();
        if !(self.consume_kw("asm")
            || self.consume_kw("__asm__")
            || self.consume_kw("__asm")
            || self.consume_kw("asm_inline"))
        {
            return Err(c11_error(
                self.file,
                start,
                "E-C11-SYNTAX",
                "parse",
                "expected inline assembly keyword",
            ));
        }
        let mut volatile = false;
        loop {
            if self.consume_kw("volatile") || self.consume_kw("__volatile__") {
                volatile = true;
            } else if self.consume_kw("inline") {
                // `asm inline` (GCC): marks the block as size-optimizable;
                // there is no distinct lowering for it here.
            } else {
                break;
            }
        }
        if self.consume_kw("goto") {
            return Err(c11_error(
                self.file,
                self.current_span(),
                "E-C11-ASM-GOTO",
                "parse",
                "`asm goto` transfers control out of the asm statement, which the portable VM cannot model",
            ));
        }
        self.expect_sym("(")?;
        let template = self.parse_asm_template()?;
        let mut operands = Vec::new();
        let mut clobbers: Vec<String> = Vec::new();
        let mut section = 0usize;
        while self.consume_sym(":") {
            section += 1;
            match section {
                1 => self.parse_asm_operands(true, &mut operands)?,
                2 => self.parse_asm_operands(false, &mut operands)?,
                _ => self.parse_asm_clobbers(&mut clobbers)?,
            }
        }
        let close = self.expect_sym(")")?;
        self.expect_sym(";")?;
        let source = start.start..close.end;
        self.emit(InstructionV2::AsmAt {
            template,
            volatile,
            operands,
            clobbers,
            source: self.span(&source),
        });
        Ok(false)
    }

    /// One or more adjacent string literals, concatenated (GCC allows the
    /// template to be split across literals).
    fn parse_asm_template(&mut self) -> C11Result<String> {
        let mut template = String::new();
        let mut literals = 0usize;
        while let Some(Token {
            kind: TokenKind::StringLit(bytes),
            ..
        }) = self.peek()
        {
            template.push_str(&String::from_utf8_lossy(bytes));
            self.index += 1;
            literals += 1;
        }
        if literals == 0 {
            return Err(c11_error(
                self.file,
                self.current_span(),
                "E-C11-SYNTAX",
                "parse",
                "expected asm template string literal",
            ));
        }
        Ok(template)
    }

    /// Parses one operand list. Output operands lower to the address of the
    /// parenthesized lvalue; input operands lower to their value. The operand
    /// type follows the emitter contract: outputs carry the pointee type the
    /// asm writes through, inputs carry the value type.
    fn parse_asm_operands(
        &mut self,
        is_output: bool,
        operands: &mut Vec<AsmOperandV2>,
    ) -> C11Result<()> {
        if self.peek_sym(":") || self.peek_sym(")") {
            return Ok(());
        }
        loop {
            let mut name = None;
            if self.consume_sym("[") {
                name = Some(match self.peek() {
                    Some(Token {
                        kind: TokenKind::Ident(text),
                        ..
                    }) => {
                        let taken = text.clone();
                        self.index += 1;
                        taken
                    }
                    _ => {
                        return Err(c11_error(
                            self.file,
                            self.current_span(),
                            "E-C11-SYNTAX",
                            "parse",
                            "expected asm operand name after `[`",
                        ));
                    }
                });
                self.expect_sym("]")?;
            }
            let constraint = match self.peek() {
                Some(Token {
                    kind: TokenKind::StringLit(bytes),
                    ..
                }) => {
                    let taken = String::from_utf8_lossy(bytes).into_owned();
                    self.index += 1;
                    taken
                }
                _ => {
                    return Err(c11_error(
                        self.file,
                        self.current_span(),
                        "E-C11-SYNTAX",
                        "parse",
                        "expected asm operand constraint string",
                    ));
                }
            };
            // `+` marks a read-write output: the emitter prints the same
            // dereferenced pointer form and the downstream compiler reads the
            // initial value through it.
            let head = constraint.trim_start().as_bytes().first().copied();
            let starts_output = head == Some(b'=') || head == Some(b'+');
            if is_output != starts_output {
                return Err(c11_error(
                    self.file,
                    self.current_span(),
                    "E-C11-SYNTAX",
                    "parse",
                    if is_output {
                        "asm output operand constraint must start with `=`"
                    } else {
                        "asm input operand constraint must not start with `=`"
                    },
                ));
            }
            self.expect_sym("(")?;
            let expr = self.parse_expr()?;
            let ty = if is_output {
                let ptr_ty = self.lower_addr_of(&expr, &expr.span())?;
                let C11Type::Pointer { ref target, .. } = ptr_ty else {
                    return Err(c11_error(
                        self.file,
                        expr.span(),
                        "E-C11-LVALUE",
                        "type_check",
                        "asm output operand must be a modifiable lvalue",
                    ));
                };
                self.env.intern_ir(target)
            } else {
                let val_ty = self.lower_expr_decayed(&expr)?;
                self.env.intern_ir(&val_ty)
            };
            self.expect_sym(")")?;
            operands.push(AsmOperandV2 {
                name,
                constraint,
                ty,
                is_output,
            });
            if !self.consume_sym(",") {
                break;
            }
        }
        Ok(())
    }

    /// A comma-separated clobber list of string literals.
    fn parse_asm_clobbers(&mut self, clobbers: &mut Vec<String>) -> C11Result<()> {
        if self.peek_sym(":") || self.peek_sym(")") {
            return Ok(());
        }
        loop {
            match self.peek() {
                Some(Token {
                    kind: TokenKind::StringLit(bytes),
                    ..
                }) => {
                    clobbers.push(String::from_utf8_lossy(bytes).into_owned());
                    self.index += 1;
                }
                _ => {
                    return Err(c11_error(
                        self.file,
                        self.current_span(),
                        "E-C11-SYNTAX",
                        "parse",
                        "expected asm clobber string",
                    ));
                }
            }
            if !self.consume_sym(",") {
                break;
            }
        }
        Ok(())
    }
}

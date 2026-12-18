use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Parses one operand list. Output operands lower to the address of the
    /// parenthesized lvalue; input operands lower to their value. The operand
    /// type follows the emitter contract: outputs carry the pointee type the
    /// asm writes through, inputs carry the value type.
    ///
    /// (AG-2: moved verbatim out of `parse_asm_statement.rs` for the 300-line
    /// source ratchet; no behavior change.)
    pub(super) fn parse_asm_operands(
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
            let constraint = match self.parse_asm_string_const() {
                Ok(constraint) => constraint,
                Err(_) => {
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

    /// A comma-separated clobber list; each clobber may be a run of adjacent
    /// string literals, merged into one constant.
    pub(super) fn parse_asm_clobbers(&mut self, clobbers: &mut Vec<String>) -> C11Result<()> {
        if self.peek_sym(":") || self.peek_sym(")") {
            return Ok(());
        }
        loop {
            let clobber = match self.parse_asm_string_const() {
                Ok(clobber) => clobber,
                Err(_) => {
                    return Err(c11_error(
                        self.file,
                        self.current_span(),
                        "E-C11-SYNTAX",
                        "parse",
                        "expected asm clobber string",
                    ));
                }
            };
            clobbers.push(clobber);
            if !self.consume_sym(",") {
                break;
            }
        }
        Ok(())
    }
}

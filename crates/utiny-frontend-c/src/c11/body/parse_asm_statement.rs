use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Parses and lowers a GNU extended inline assembly statement:
    ///
    /// `asm [volatile] [inline|__inline] ( template
    ///     [ : output-operands [ : input-operands [ : clobbers ] ] ] ) ;`
    ///
    /// The asm spellings (`asm`, `__asm`, `__asm__`, `asm_inline`) are only
    /// keywords under the `c11-native` profile; other profiles never reach
    /// this arm and keep treating them as plain identifiers. The template, the
    /// operand constraints and the clobbers may each be a run of adjacent
    /// string literals (C merges them into one constant; kernel macros such as
    /// `ALTERNATIVE` / `REG_OUT` expand to exactly that shape), and GCC also
    /// accepts the template wrapped in redundant parentheses. Each output
    /// operand lowers to the address of its lvalue (the C emitter prints the
    /// pointer dereferenced through the operand's pointee type); each input
    /// operand lowers to its value. PROBE ONLY (throwaway branch): `asm goto`
    /// is accepted leniently — `goto` may appear in any qualifier position,
    /// the parenthesized body is consumed wholesale by bracket matching
    /// (string literal contents are single tokens and never count), nothing
    /// is emitted, and the statement returns like an empty statement.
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
        let mut goto_seen = false;
        loop {
            if self.consume_kw("volatile") || self.consume_kw("__volatile__") {
                volatile = true;
            } else if self.consume_kw("inline") {
                // `asm inline` (GCC): marks the block as size-optimizable;
                // there is no distinct lowering for it here.
            } else if self.consume_gnu_inline_spelling() {
                // `asm __inline` — the kernel's `asm_inline` compatibility
                // macro expands to this single-underscore spelling, which
                // stays an identifier token (only `__inline__` canonicalizes).
            } else if self.consume_kw("goto") {
                // PROBE ONLY (throwaway branch): `goto` is accepted in any
                // qualifier position (GCC's asm qualifiers are unordered);
                // the whole statement is skipped below, never lowered.
                goto_seen = true;
            } else {
                break;
            }
        }
        if goto_seen {
            // PROBE ONLY (throwaway branch): lenient `asm goto` skip. The
            // statement is not modeled (no IR instruction is emitted); its
            // parenthesized body is consumed wholesale by bracket matching on
            // the token stream, so parens inside string literals do not
            // count, and the trailing `;` is optional. Returns like an empty
            // statement.
            self.expect_sym("(")?;
            let mut depth = 1usize;
            while depth > 0 {
                if self.peek().is_none() {
                    return Err(c11_error(
                        self.file,
                        self.current_span(),
                        "E-C11-SYNTAX",
                        "parse",
                        "unterminated `asm goto` parenthesized body",
                    ));
                }
                if self.peek_sym("(") {
                    depth += 1;
                } else if self.peek_sym(")") {
                    depth -= 1;
                }
                self.index += 1;
            }
            let _ = self.consume_sym(";");
            return Ok(false);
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

    /// Consumes the GNU `__inline` / `__inline__` qualifier spelling when the
    /// token is an identifier (only `__inline__` canonicalizes to the keyword;
    /// the single-underscore `__inline` of kernel `asm_inline` does not).
    fn consume_gnu_inline_spelling(&mut self) -> bool {
        let is_spelling = matches!(
            self.peek(),
            Some(Token {
                kind: TokenKind::Ident(text),
                ..
            }) if text == "__inline" || text == "__inline__"
        );
        if is_spelling {
            self.index += 1;
        }
        is_spelling
    }

    /// One or more adjacent string literals, merged into one constant (C
    /// adjacent string literal concatenation; GCC lets a macro split a
    /// template, constraint or clobber across literals).
    fn parse_asm_string_const(&mut self) -> C11Result<String> {
        let mut merged = String::new();
        let mut literals = 0usize;
        while let Some(Token {
            kind: TokenKind::StringLit(bytes),
            ..
        }) = self.peek()
        {
            merged.push_str(&String::from_utf8_lossy(bytes));
            self.index += 1;
            literals += 1;
        }
        if literals == 0 {
            return Err(c11_error(
                self.file,
                self.current_span(),
                "E-C11-SYNTAX",
                "parse",
                "expected string literal",
            ));
        }
        Ok(merged)
    }

    /// The asm template: one or more adjacent string literals merged into one
    /// constant, optionally wrapped in redundant parentheses (`asm(("t1"
    /// "t2"))`, which GCC accepts and macro expansions produce).
    fn parse_asm_template(&mut self) -> C11Result<String> {
        let mut depth = 0usize;
        while self.peek_sym("(") {
            self.index += 1;
            depth += 1;
        }
        let template = match self.parse_asm_string_const() {
            Ok(template) => template,
            Err(_) => {
                return Err(c11_error(
                    self.file,
                    self.current_span(),
                    "E-C11-SYNTAX",
                    "parse",
                    "expected asm template string literal",
                ));
            }
        };
        for _ in 0..depth {
            self.expect_sym(")")?;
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
    fn parse_asm_clobbers(&mut self, clobbers: &mut Vec<String>) -> C11Result<()> {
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

use super::asm_operand_spill_fn::AsmOperandSpill;
use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Parses and lowers a GNU extended inline assembly statement:
    ///
    /// `asm [volatile] [inline|__inline] [goto] ( template
    ///     [ : output-operands [ : input-operands [ : clobbers
    ///         [ : goto-labels ] ] ] ] ) ;`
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
    /// operand lowers to its value.
    ///
    /// AG-2: `asm goto` is accepted. Qualifiers and `goto` may appear in any
    /// order (clang 21 accepts `asm goto volatile` and friends). The fourth
    /// colon section is the comma-separated label table; the statement's
    /// control flow is built by `asm_goto_flow::asm_goto_terminate`, whose
    /// `AsmGoto` terminator carries the verbatim label names next to their
    /// bound target blocks (may jump to any label or fall through). Label
    /// names are never interpreted.
    pub(super) fn parse_asm_statement(&mut self) -> C11Result<bool> {
        let start = self.current_span();
        self.clear_all_origins();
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
        let mut is_goto = false;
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
                // `asm goto` (GNU): the statement may transfer control to any
                // of its labels; the qualifier order is free.
                is_goto = true;
            } else {
                break;
            }
        }
        self.expect_sym("(")?;
        let template = self.parse_asm_template()?;
        let mut operands = Vec::new();
        let mut clobbers: Vec<String> = Vec::new();
        let mut labels: Vec<(String, Range<usize>)> = Vec::new();
        let mut spill = AsmOperandSpill::new();
        let mut section = 0usize;
        while self.consume_sym(":") {
            section += 1;
            match section {
                1 => self.parse_asm_operands(true, &mut operands, &mut spill)?,
                2 => self.parse_asm_operands(false, &mut operands, &mut spill)?,
                3 => self.parse_asm_clobbers(&mut clobbers)?,
                _ => self.parse_asm_goto_labels(&mut labels)?,
            }
        }
        if !is_goto && !labels.is_empty() {
            let span = labels[0].1.clone();
            return Err(c11_error(
                self.file,
                span,
                "E-C11-SYNTAX",
                "parse",
                "the fourth asm section (goto labels) requires `asm goto`",
            ));
        }
        if is_goto && labels.is_empty() {
            return Err(c11_error(
                self.file,
                start,
                "E-C11-ASM-GOTO-LABEL",
                "parse",
                "asm goto requires at least one label",
            ));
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
        if is_goto {
            self.asm_goto_terminate(&labels);
        }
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
    pub(super) fn parse_asm_string_const(&mut self) -> C11Result<String> {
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

    /// The `asm goto` label table: a comma-separated identifier list after the
    /// fourth colon section (adjacent empty sections such as `::` yield no
    /// labels). The identifiers are carried verbatim; only the labeled
    /// statement binds them to blocks.
    fn parse_asm_goto_labels(&mut self, labels: &mut Vec<(String, Range<usize>)>) -> C11Result<()> {
        if self.peek_sym(":") || self.peek_sym(")") {
            return Ok(());
        }
        loop {
            let (name, span) = self.expect_ident()?;
            labels.push((name, span));
            if !self.consume_sym(",") {
                break;
            }
        }
        Ok(())
    }
}

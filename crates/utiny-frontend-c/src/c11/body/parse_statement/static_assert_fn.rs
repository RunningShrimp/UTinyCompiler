//! Block-scope `_Static_assert` (W9L-E2): the declaration channel's constant
//! parser folds `sizeof` of a type, of a bare identifier and of `*E`; a
//! `sizeof` of any other expression is folded here by the body's static typer
//! (which sees the locals and the member types) and handed over as a
//! `size_t` literal, so the constant parser keeps the evaluation.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(in crate::c11::body) fn parse_body_static_assert(&mut self) -> C11Result<()> {
        let Some((tokens, end)) = self.static_assert_tokens() else {
            return parse_static_assert_decl(
                self.tokens,
                &mut self.index,
                self.file,
                self.source_len,
                self.env,
            );
        };
        let mut index = 0usize;
        parse_static_assert_decl(&tokens, &mut index, self.file, self.source_len, self.env)?;
        self.index = end;
        Ok(())
    }

    /// The statement's tokens with each `sizeof(<expression>)` the body could
    /// size replaced by its `size_t` literal, and the index just past the
    /// statement. `None` when there is no such `sizeof` or the statement is
    /// malformed: it then takes the unchanged declaration-channel path and
    /// that path's diagnostics.
    fn static_assert_tokens(&mut self) -> Option<(Vec<Token>, usize)> {
        let open = self.index + 1;
        let close = self.matching_paren(open)?;
        let semi = close + 1;
        if self.sym_at(open) != Some("(") || self.sym_at(semi) != Some(";") {
            return None;
        }
        let mut out = Vec::with_capacity(semi + 1 - self.index);
        let mut folded = false;
        let mut i = self.index;
        while i <= semi {
            let Some(operand) = self.sizeof_expr_open(i, close) else {
                out.push(self.tokens[i].clone());
                i += 1;
                continue;
            };
            let operand_close = self.matching_paren(operand - 1)?;
            if let Some(size) = self.sizeof_expr_const(operand, operand_close) {
                out.push(Token {
                    kind: TokenKind::IntLit(format!("{size}ul")),
                    span: self.tokens[i].span.clone(),
                });
                folded = true;
            } else {
                // Left to the constant parser: its own `sizeof(IDENT)` and
                // `sizeof(*E)` forms, or its own diagnostic.
                out.extend_from_slice(&self.tokens[i..=operand_close]);
            }
            i = operand_close + 1;
        }
        folded.then_some((out, semi + 1))
    }

    /// The index of the operand's first token when `tokens[i]` is a `sizeof`
    /// of a parenthesized expression — not of a type name, which the
    /// constant parser sizes itself — inside the condition ending at `close`.
    fn sizeof_expr_open(&self, i: usize, close: usize) -> Option<usize> {
        let operand = i + 2;
        (self.kw_at(i) == Some("sizeof") && self.sym_at(i + 1) == Some("(") && operand < close)
            .then_some(operand)
            .filter(|&operand| {
                !is_type_specifier_start(self.tokens.get(operand), self.env)
                    && !is_declaration_attribute_start(self.tokens, operand)
            })
    }

    /// `sizeof` of the expression spanning `[operand, close)`: its static
    /// size, `None` when the text is not one whole expression or its type
    /// has no known size.
    fn sizeof_expr_const(&mut self, operand: usize, close: usize) -> Option<u64> {
        let (saved_index, saved_depth) = (self.index, self.expr_depth);
        self.index = operand;
        let parsed = self.parse_expr();
        let is_whole = self.index == close;
        self.index = saved_index;
        self.expr_depth = saved_depth;
        let expr = parsed.ok()?;
        if !is_whole {
            return None;
        }
        let span = self.tokens[operand - 2].span.clone();
        self.eval_sizeof_expr(&expr, &span).ok()
    }

    /// Index of the `)` closing the `(` at `open`.
    fn matching_paren(&self, open: usize) -> Option<usize> {
        let mut depth = 0usize;
        for i in open..self.tokens.len() {
            match self.sym_at(i) {
                Some("(") => depth += 1,
                Some(")") => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
        }
        None
    }
}

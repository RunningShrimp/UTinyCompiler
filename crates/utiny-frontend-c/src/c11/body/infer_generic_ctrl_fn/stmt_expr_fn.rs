//! Static type of a GNU statement expression — the one expression shape the
//! shared typer cannot read from the AST: its body is a token range (the
//! statements lower in place), so the object declarations before its last
//! statement are mirrored into a scratch scope and the last statement is
//! parsed again.

use super::*;

mod auto_decl_fn;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// `body` is the `{ ... }` token range, braces included. The value of a
    /// statement expression is that of its last expression statement (GCC:
    /// "The last thing in the compound statement should be an expression
    /// followed by a semicolon; the value of this subexpression serves as
    /// the value of the compound statement"); any other last statement (a
    /// declaration, a block, a control statement, none) leaves none, i.e.
    /// `void`. `None` when that expression has no static type.
    pub(in crate::c11::body) fn stmt_expr_static_ty(
        &mut self,
        body: &Range<usize>,
    ) -> Option<C11Type> {
        let (start, end) = self.last_stmt_expr_expr(body);
        if start >= end || self.leads_non_expression_statement(start) {
            return Some(C11Type::Void);
        }
        let declared = self.stmt_expr_declared_types(body, start)?;
        // The block's own declarations are in scope for its last statement:
        // a scratch scope over the enclosing ones, removed again below.
        self.scopes.push(BTreeMap::new());
        self.shadow_saves.push(BTreeMap::new());
        self.env.local_type_scopes.push(BTreeMap::new());
        self.env.push_local_enum_scope();
        self.env.push_local_tag_scope();
        for (name, ty) in declared {
            if let Some(types) = self.env.local_type_scopes.last_mut() {
                types.insert(name.clone(), ty.clone());
            }
            let loc = Local::new(
                usize::MAX,
                ty,
                Qualifiers::default(),
                false,
                false,
                false,
                0..0,
                InitState::Initialized,
            );
            self.note_shadow_declaration(&name);
            self.scopes.last_mut().expect("scope").insert(name, loc);
        }
        let (saved_index, saved_depth) = (self.index, self.expr_depth);
        self.index = start;
        let parsed = self.parse_expr();
        let is_whole = self.index == end;
        self.index = saved_index;
        self.expr_depth = saved_depth;
        let ty = match parsed {
            Ok(Expr::StatementExpression { body: inner, .. }) if is_whole => {
                self.stmt_expr_static_ty(&inner)
            }
            Ok(expr) if is_whole => self.expr_static_ty(&expr),
            // A keyword-led statement that is no expression (`return`, `if`,
            // `_Static_assert`, ...): the lowering reports a malformed
            // keyword expression of its own.
            _ if matches!(self.tokens[start].kind, TokenKind::Keyword(_)) => Some(C11Type::Void),
            _ => None,
        };
        let popped = self.scopes.pop();
        self.env.pop_local_tag_scope();
        self.env.local_type_scopes.pop();
        self.env.pop_local_enum_scope();
        self.pop_shadow_scope_state(popped);
        ty
    }

    /// The expression of the last statement at the block's own nesting
    /// level: `[start, end)` holds its tokens, without a terminating `;`.
    /// A leading label belongs to the statement, not to the expression.
    fn last_stmt_expr_expr(&self, body: &Range<usize>) -> (usize, usize) {
        let (mut depth, mut start) = (0usize, body.start + 1);
        let close = body.end - 1;
        for i in body.start + 1..close {
            match self.sym_at(i) {
                Some("{") => depth += 1,
                Some("(" | "[") => depth += 1,
                // A nested block ends with its `}`; the next token starts
                // the next statement.
                Some("}") if depth == 1 => {
                    depth = 0;
                    start = i + 1;
                }
                Some("}" | ")" | "]") => depth = depth.saturating_sub(1),
                // The `;` right before the closing brace terminates the last
                // statement; it does not start another one.
                Some(";") if depth == 0 && i + 1 < close => start = i + 1,
                _ => {}
            }
        }
        let end = if self.sym_at(close - 1) == Some(";") {
            close - 1
        } else {
            close
        };
        while end.saturating_sub(start) >= 2 && self.sym_at(start + 1) == Some(":") {
            start += 2;
        }
        (start, end)
    }

    /// Whether the statement starting at `idx` is no expression statement:
    /// `parse_block` recognizes a declaration by a leading type specifier or
    /// attribute; `[[...]];` and a nested block are statements of their own.
    fn leads_non_expression_statement(&self, idx: usize) -> bool {
        is_type_specifier_start(self.tokens.get(idx), self.env)
            || is_declaration_attribute_start(self.tokens, idx)
            || matches!(self.sym_at(idx), Some("{" | "["))
    }

    /// The objects declared by the statements of the block before its last
    /// statement (a statement ends at a `;` of the block's own nesting level,
    /// or at the `}` of a nested block). `None` for a declaration the mirror
    /// does not model — a `typedef`, an `extern`, an inferred `auto` type, a
    /// record or enum definition — or one it cannot read: such a block has
    /// no static type rather than a guessed one.
    fn stmt_expr_declared_types(
        &mut self,
        body: &Range<usize>,
        last: usize,
    ) -> Option<Vec<(String, C11Type)>> {
        let (mut depth, mut start, mut declared) = (0usize, body.start + 1, Vec::new());
        let mut i = body.start + 1;
        while i < last {
            let sym = self.sym_at(i);
            let block_end = matches!(sym, Some("}")) && depth == 1;
            let stmt_end = block_end || (matches!(sym, Some(";")) && depth == 0);
            match sym {
                Some("{") => depth += 1,
                Some("(" | "[") => depth += 1,
                Some("}") => depth = depth.saturating_sub(1),
                Some(")" | "]") => depth = depth.saturating_sub(1),
                _ => {}
            }
            i += 1;
            if stmt_end {
                let chunk = if block_end { start..i } else { start..i - 1 };
                let is_decl = is_type_specifier_start(self.tokens.get(chunk.start), self.env)
                    || is_declaration_attribute_start(self.tokens, chunk.start);
                if !chunk.is_empty() && is_decl && !matches!(self.sym_at(chunk.start), Some("[")) {
                    self.mirror_stmt_expr_decl(chunk.start, chunk.end, &mut declared)?;
                }
                start = i;
            }
        }
        Some(declared)
    }

    /// Mirrors one object declaration `[start, stop)`: the type of every
    /// declarator, initializer included in the scan but never evaluated.
    fn mirror_stmt_expr_decl(
        &mut self,
        start: usize,
        stop: usize,
        declared: &mut Vec<(String, C11Type)>,
    ) -> Option<()> {
        if let Some(auto_at) = self.stmt_expr_auto_type_at(start) {
            return self.mirror_stmt_expr_auto_decls(auto_at, stop, declared);
        }
        let mut i = start;
        loop {
            match self.kw_at(i) {
                Some("extern" | "typedef" | "auto" | "auto_type") => return None,
                Some("static" | "register" | "constexpr") => i += 1,
                _ if is_declaration_attribute_start(self.tokens, i) => {
                    consume_declaration_attribute(self.tokens, &mut i, self.file, self.source_len)
                        .ok()?;
                }
                _ => break,
            }
        }
        if matches!(self.kw_at(i), Some("struct" | "union" | "enum")) {
            return None;
        }
        let (base_ty, quals) = parse_type_specifier_with_quals(
            self.tokens,
            &mut i,
            self.file,
            self.source_len,
            self.env,
        )
        .ok()?;
        // W9M-4b: restored before each declarator that reuses this base.
        let base_fn_type = self.env.specifier_is_fn_type;
        loop {
            self.env.specifier_is_fn_type = base_fn_type;
            let (elem, elem_quals) = parse_pointer_stars(
                base_ty.clone(),
                quals,
                self.tokens,
                &mut i,
                self.file,
                self.env,
            )
            .ok()?;
            // `T name[] = { ... }` takes its length from the initializer.
            let open_array = matches!(
                self.tokens.get(i).map(|t| &t.kind),
                Some(TokenKind::Ident(_))
            ) && self.sym_at(i + 1) == Some("[")
                && self.sym_at(i + 2) == Some("]")
                && self.sym_at(i + 3) == Some("=");
            let (name, ty) = if open_array {
                let TokenKind::Ident(name) = &self.tokens[i].kind else {
                    unreachable!("checked above")
                };
                (name.clone(), C11Type::IncompleteArray(Box::new(elem)))
            } else {
                let (name, ty, _, _) = parse_declarator(
                    elem,
                    elem_quals,
                    self.tokens,
                    &mut i,
                    self.file,
                    self.source_len,
                    self.env,
                )
                .ok()?;
                (name, ty)
            };
            declared.push((name, ty));
            while is_declaration_attribute_start(self.tokens, i) {
                consume_declaration_attribute(self.tokens, &mut i, self.file, self.source_len)
                    .ok()?;
            }
            if self.sym_at(i) == Some("=") {
                i = self.skip_stmt_expr_initializer(i + 1, stop)?;
            }
            if self.sym_at(i) == Some(",") {
                i += 1;
                continue;
            }
            return (i == stop).then_some(());
        }
    }

    /// Index of the `,` or statement end that closes the initializer which
    /// starts at `from`, never beyond `stop`.
    fn skip_stmt_expr_initializer(&self, from: usize, stop: usize) -> Option<usize> {
        let mut depth = 0usize;
        for i in from..stop {
            match self.sym_at(i) {
                Some("{") => depth += 1,
                Some("(" | "[") => depth += 1,
                Some("}" | ")" | "]") => depth = depth.saturating_sub(1),
                Some(",") if depth == 0 => return Some(i),
                _ => {}
            }
        }
        Some(stop)
    }

    /// The spelling of the symbol / keyword token at `at`.
    pub(in crate::c11::body) fn sym_at(&self, at: usize) -> Option<&str> {
        match self.tokens.get(at).map(|t| &t.kind) {
            Some(TokenKind::Symbol(s)) => Some(s.as_str()),
            _ => None,
        }
    }

    pub(in crate::c11::body) fn kw_at(&self, at: usize) -> Option<&str> {
        match self.tokens.get(at).map(|t| &t.kind) {
            Some(TokenKind::Keyword(k)) => Some(k.as_str()),
            _ => None,
        }
    }
}

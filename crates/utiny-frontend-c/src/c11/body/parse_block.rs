use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn parse_block(&mut self, push_scope: bool) -> C11Result<bool> {
        if self.block_depth >= MAX_PARSE_DEPTH {
            return Err(c11_error(
                self.file,
                self.current_span(),
                "E-C11-SYNTAX",
                "parse",
                "block nesting exceeds maximum depth",
            ));
        }
        self.expect_sym("{")?;
        self.block_depth += 1;
        self.label_scopes.push(BTreeMap::new());
        if self.stmt_expr_depth != usize::MAX {
            self.stmt_expr_depth += 1;
        }
        if push_scope {
            self.scopes.push(BTreeMap::new());
            self.block_fn_scopes.push(BTreeMap::new());
            self.env.local_type_scopes.push(BTreeMap::new());
            self.env.local_typedef_scopes.push(BTreeMap::new());
            self.emit(InstructionV2::ScopeEnter);
        }
        let mut terminates = false;
        let mut terminated_at: Option<Range<usize>> = None;
        let mut warned_unreachable = false;
        while !self.consume_sym("}") {
            if self.peek().is_none() {
                if self.in_recovery_mode() {
                    let err = c11_error(
                        self.file,
                        self.current_span(),
                        "E-C11-SYNTAX",
                        "parse",
                        "expected symbol }",
                    );
                    self.push_diag(err);
                    break;
                }
                self.block_depth -= 1;
                self.label_scopes.pop();
                if push_scope {
                    self.scopes.pop();
                    self.block_fn_scopes.pop();
                    self.env.local_type_scopes.pop();
                    self.env.local_typedef_scopes.pop();
                }
                return Err(c11_error(
                    self.file,
                    self.current_span(),
                    "E-C11-SYNTAX",
                    "parse",
                    "expected symbol }",
                ));
            }
            if self.consume_sym(";") {
                continue;
            }
            // A `label:` resets reachability inside this block when normal
            // flow reaches it or a reachable `goto` targets it.
            let is_label = matches!(
                (self.tokens.get(self.index), self.tokens.get(self.index + 1)),
                (
                    Some(Token { kind: TokenKind::Ident(_), .. }),
                    Some(Token { kind: TokenKind::Symbol(s), .. })
                ) if s == ":"
            );
            let label_reachable = is_label
                && (terminated_at.is_none()
                    || matches!(
                        self.tokens.get(self.index).map(|t| &t.kind),
                        Some(TokenKind::Ident(name)) if self.reachable_labels.contains(name)
                    ));
            if label_reachable {
                terminated_at = None;
                warned_unreachable = false;
            } else if let Some(ref tspan) = terminated_at {
                if !warned_unreachable && self.in_recovery_mode() {
                    warned_unreachable = true;
                    let stmt_span = self.current_span();
                    let mut w = Diagnostic::warning_with_span(
                        "W-UNREACHABLE-CODE",
                        "type_check",
                        "unreachable statement after terminating control flow",
                        self.span(&stmt_span),
                        "remove the dead statement or adjust control flow",
                    );
                    w.anchor = Some(format!(
                        "fn:{}/unreachable:{}",
                        self.function, stmt_span.start
                    ));
                    w.related.push(
                        RelatedSpan::new(
                            self.file,
                            tspan.start,
                            tspan.end,
                            "control flow terminates here",
                        )
                        .with_kind("terminator"),
                    );
                    self.push_warning(w);
                }
            }
            // Statements after a terminating statement (including a
            // constant-true `if` arm that returns/gotos) are provably never
            // evaluated: type-check them, but suppress run-time-only checks
            // such as `E-CHECK-UNINIT-READ`. A reachable label resets it.
            let unreachable = terminated_at.is_some();
            if unreachable {
                self.const_dead += 1;
            }
            self.last_poison_root = None;
            self.cascade_recorded_in_expr = false;
            self.last_terminator_span = None;
            let prev_idx = self.index;
            let stmt_is_loop_jump = self.peek_kw("break") || self.peek_kw("continue");
            let res = if self.peek_kw("_Static_assert") || self.peek_kw("static_assert") {
                self.parse_body_static_assert().map(|()| false)
            } else if matches!(
                (self.tokens.get(self.index), self.tokens.get(self.index + 1)),
                (
                    Some(Token { kind: TokenKind::Symbol(a), .. }),
                    Some(Token { kind: TokenKind::Symbol(b), .. })
                ) if a == "[" && b == "["
            ) {
                match parse_c23_attributes(self.tokens, &mut self.index, self.file, self.source_len)
                {
                    Ok(attrs) => {
                        if self.consume_sym(";") {
                            self.last_stmt_had_fallthrough_attr = attrs.fallthrough;
                            Ok(false)
                        } else if self.is_type_start_at(self.peek()) {
                            self.parse_local_decl_with_attrs(attrs)
                                .and_then(|()| self.expect_sym(";").map(|_| false))
                        } else {
                            self.parse_statement()
                        }
                    }
                    Err(e) => Err(e),
                }
            } else if self.is_type_start_at(self.peek())
                || is_declaration_attribute_start(self.tokens, self.index)
            {
                // A GNU `__attribute__((...))` may lead the declaration
                // specifiers (kernel `BUILD_BUG_ON`: `__noreturn extern void
                // f(void) __attribute__((__error__(...)));`). Attributes
                // cannot start an expression statement, so this is always a
                // declaration; `parse_local_decl_with_attrs` consumes the
                // leading attributes interleaved with `extern`/`typedef`,
                // exactly like the file-scope loop.
                self.parse_local_decl()
                    .and_then(|()| self.expect_sym(";").map(|_| false))
            } else {
                self.parse_statement()
            };
            if unreachable {
                self.const_dead -= 1;
            }
            match res {
                Ok(t) => {
                    if t {
                        terminates = true;
                    }
                    let direct_term = self.last_terminator_span.take();
                    if terminated_at.is_none() && (t || stmt_is_loop_jump) {
                        terminated_at = direct_term
                            .or_else(|| self.tokens.get(prev_idx).map(|tok| tok.span.clone()));
                    }
                }
                Err(err) if self.in_recovery_mode() => {
                    self.push_diag(err);
                    if !self.recover_to_stmt_boundary(prev_idx) {
                        break;
                    }
                }
                Err(err) => {
                    self.block_depth -= 1;
                    self.label_scopes.pop();
                    if self.stmt_expr_depth != usize::MAX {
                        self.stmt_expr_depth -= 1;
                    }
                    if push_scope {
                        self.scopes.pop();
                        self.block_fn_scopes.pop();
                        self.env.local_type_scopes.pop();
                        self.env.local_typedef_scopes.pop();
                    }
                    return Err(err);
                }
            }
        }
        if push_scope {
            self.emit(InstructionV2::ScopeExit);
            self.block_fn_scopes.pop();
            self.env.local_typedef_scopes.pop();
            if let Some(popped) = self.scopes.pop() {
                self.env.local_type_scopes.pop();
                self.check_unused_scope(&popped);
            }
        }
        // AG-2: the function-body block (`block_depth == 1`; labels are
        // function-scoped in C) finalizes the `asm goto` label table. The
        // body is lowered with `push_scope == false` (the parameter scope is
        // pre-pushed by the caller), so this sits outside the scope cleanup.
        if self.block_depth == 1 {
            self.finish_asm_goto_labels()?;
        }
        self.label_scopes.pop();
        self.block_depth -= 1;
        if self.stmt_expr_depth != usize::MAX {
            self.stmt_expr_depth -= 1;
        }
        Ok(terminates)
    }

    pub(super) fn parse_local_decl(&mut self) -> C11Result<()> {
        self.parse_local_decl_with_attrs(super::super::C23Attrs::default())
    }

    /// Declaration-vs-expression decision at a block statement: a live local
    /// variable shadows a same-named typedef in the ordinary-identifier
    /// namespace, so it starts an expression statement (C11 6.2.1).
    pub(super) fn is_type_start_at(&self, tok: Option<&Token>) -> bool {
        if let Some(Token {
            kind: TokenKind::Ident(name),
            ..
        }) = tok
            && self.find_local(name).is_some()
        {
            return false;
        }
        is_type_specifier_start(tok, self.env)
    }
}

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
        let pre_flow = self.flow_truthy.clone();
        // r18-c42: remember the enclosing dead-suppression baseline so every
        // exit restores the parent's accounting, and track this block's live
        // sequential flow separately from the inherited `const_dead` count.
        let entry_const_dead = self.const_dead;
        let mut active_dead = entry_const_dead;
        let mut live_flow = entry_const_dead == 0;
        let mut restored_flow = false;
        self.flow_restored_fallthrough = false;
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
            self.env.push_local_tag_scope();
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
                    if let Some(popped) = self.scopes.pop() {
                        self.clear_popped_scope_facts(&popped);
                    }
                    self.block_fn_scopes.pop();
                    self.env.local_type_scopes.pop();
                    self.env.local_typedef_scopes.pop();
                    self.env.pop_local_tag_scope();
                }
                self.const_dead = entry_const_dead;
                self.flow_truthy.retain(|f| pre_flow.contains(f));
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
            // A `label:` resets reachability inside this block when live
            // sequential flow reaches it or a reachable `goto` targets it.
            let is_label = matches!(
                (self.tokens.get(self.index), self.tokens.get(self.index + 1)),
                (
                    Some(Token { kind: TokenKind::Ident(_), .. }),
                    Some(Token { kind: TokenKind::Symbol(s), .. })
                ) if s == ":"
            );
            let targeted = is_label
                && matches!(
                    self.tokens.get(self.index).map(|t| &t.kind),
                    Some(TokenKind::Ident(name)) if self.reachable_labels.contains(name)
                );
            let label_reachable = is_label && (live_flow || targeted);
            if label_reachable {
                terminated_at = None;
                warned_unreachable = false;
                if !live_flow || active_dead > 0 {
                    restored_flow = true;
                }
                live_flow = true;
                active_dead = 0;
                self.const_dead = 0;
                terminates = false;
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
            self.flow_restored_fallthrough = false;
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
                    // A nested block that fell through from a reachable label
                    // restores live flow after the statement. Its own
                    // `terminates` is false in that case.
                    if self.flow_restored_fallthrough && !t {
                        terminated_at = None;
                        warned_unreachable = false;
                        live_flow = true;
                        active_dead = 0;
                        self.const_dead = 0;
                        restored_flow = true;
                        terminates = false;
                    }
                    self.flow_restored_fallthrough = false;
                    if t {
                        terminates = true;
                    }
                    let direct_term = self.last_terminator_span.take();
                    if terminated_at.is_none() && (t || stmt_is_loop_jump) {
                        terminated_at = direct_term
                            .or_else(|| self.tokens.get(prev_idx).map(|tok| tok.span.clone()));
                    }
                    if t || stmt_is_loop_jump {
                        live_flow = false;
                    }
                }
                Err(err) if self.in_recovery_mode() => {
                    self.flow_restored_fallthrough = false;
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
                        if let Some(popped) = self.scopes.pop() {
                            self.clear_popped_scope_facts(&popped);
                        }
                        self.block_fn_scopes.pop();
                        self.env.local_type_scopes.pop();
                        self.env.local_typedef_scopes.pop();
                        self.env.pop_local_tag_scope();
                    }
                    self.const_dead = entry_const_dead;
                    self.flow_truthy.retain(|f| pre_flow.contains(f));
                    self.flow_restored_fallthrough = false;
                    return Err(err);
                }
            }
        }
        if push_scope {
            self.emit(InstructionV2::ScopeExit);
            self.block_fn_scopes.pop();
            self.env.local_typedef_scopes.pop();
            self.env.pop_local_tag_scope();
            if let Some(popped) = self.scopes.pop() {
                self.clear_popped_scope_facts(&popped);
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
        self.flow_restored_fallthrough = restored_flow && live_flow && terminated_at.is_none();
        self.const_dead = entry_const_dead;
        self.flow_truthy.retain(|f| pre_flow.contains(f));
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

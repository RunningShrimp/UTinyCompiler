use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn check_null_pointer_deref(
        &mut self,
        ptr_expr: &Expr,
        deref_span: &Range<usize>,
    ) -> C11Result<()> {
        if self.in_dead_state() {
            return Ok(());
        }
        let mut null_decl: Option<Range<usize>> = None;
        let is_obvious_null = match ptr_expr {
            Expr::Null(_) => true,
            Expr::Cast(_, inner, _) if inner.const_int_value(self.env) == Some(0) => true,
            Expr::Var(name, _) => {
                if let Some(loc) = self.find_local(name) {
                    if loc.definitely_null
                        && loc.null_assign_span.is_some()
                        && !loc.ty.is_poisoned()
                        && !self.truthy_locals.iter().any(|g| g == name)
                        && !self.flow_plain_truthy(name)
                    {
                        null_decl = loc
                            .null_assign_span
                            .clone()
                            .or(Some(loc.declaration.clone()));
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            }
            other => other.const_int_value(self.env) == Some(0),
        };
        if is_obvious_null {
            let mut err = c11_error(
                self.file,
                deref_span.clone(),
                "E-CHECK-NULL-DEREF",
                "type_check",
                "dereference of null pointer",
            );
            err.anchor = Some(format!(
                "fn:{}/null_deref:{}",
                self.function, deref_span.start
            ));
            if let Some(sp) = null_decl {
                err.related.push(
                    RelatedSpan::new(
                        self.file,
                        sp.start,
                        sp.end,
                        "pointer initialized to null here",
                    )
                    .with_kind("declaration"),
                );
            }
            if self.in_recovery_mode() {
                self.push_diag(err);
                return Ok(());
            }
            return Err(err);
        }
        Ok(())
    }

    pub(super) fn check_escaping_local_return(&mut self, expr: &Expr) -> C11Result<()> {
        if !matches!(self.return_type, C11Type::Pointer { .. }) {
            return Ok(());
        }
        let escaped_var: Option<(&str, Range<usize>)> = match expr {
            Expr::AddrOf(inner, _) => match inner.as_ref() {
                Expr::Var(name, _) => self
                    .find_local(name)
                    .filter(|l| !l.is_static_or_global && !l.is_param && !l.ty.is_poisoned())
                    .map(|l| (name.as_str(), l.declaration)),
                Expr::Field(base, _, _) | Expr::Index(base, _, _) => {
                    if let Expr::Var(name, _) = base.as_ref() {
                        self.find_local(name)
                            .filter(|l| {
                                !l.is_static_or_global && !l.is_param && !l.ty.is_poisoned()
                            })
                            .map(|l| (name.as_str(), l.declaration))
                    } else {
                        None
                    }
                }
                _ => None,
            },
            Expr::Var(name, _) => self
                .find_local(name)
                .filter(|l| {
                    !l.is_static_or_global
                        && !l.is_param
                        && matches!(l.ty, C11Type::Array(..) | C11Type::Vla(_))
                })
                .map(|l| (name.as_str(), l.declaration)),
            _ => None,
        };
        if let Some((name, decl_span)) = escaped_var {
            let mut err = c11_error(
                self.file,
                expr.span(),
                "E-CHECK-ESCAPING-LOCAL",
                "type_check",
                format!("returning address of local variable `{name}`"),
            );
            err.anchor = Some(format!("fn:{}/escape:{name}", self.function));
            err.related.push(
                RelatedSpan::new(
                    self.file,
                    decl_span.start,
                    decl_span.end,
                    format!("local variable `{name}` declared here"),
                )
                .with_kind("declaration"),
            );
            *err.help = vec![
                "return by value, allocate on the heap, or declare the variable `static`"
                    .to_owned(),
            ];
            if self.in_recovery_mode() {
                self.push_diag(err);
                return Ok(());
            }
            return Err(err);
        }
        Ok(())
    }

    pub(super) fn record_suppressed_once(&mut self) {
        if !self.cascade_recorded_in_expr {
            self.cascade_recorded_in_expr = true;
            let root = self.last_poison_root.clone();
            if let Some(bag) = self.bag.as_deref_mut() {
                bag.record_suppressed_cascade(root.as_deref());
            }
        }
    }

    pub(super) fn poison_local_symbol(&mut self, name: &str, fp: &str) {
        if let Some(bag) = self.bag.as_deref_mut() {
            bag.poison_symbol(format!("local:{name}"), fp.to_owned());
        }
    }

    pub(super) fn bind_poisoned_local(
        &mut self,
        name: String,
        span: Range<usize>,
        root_fp: Option<String>,
    ) {
        let slot = self.next_slot;
        self.next_slot += 1;
        self.note_shadow_declaration(&name);
        self.clear_shadowed_name_facts(&name);
        let mut loc = Local::new(
            slot,
            C11Type::Error,
            Qualifiers::default(),
            false,
            false,
            false,
            span,
            InitState::Initialized,
        );
        loc.poison_root = root_fp;
        self.scopes.last_mut().expect("scope").insert(name, loc);
    }

    pub(super) fn recover_to_stmt_boundary(&mut self, prev_idx: usize) -> bool {
        if self.recovery_steps == 0 {
            return false;
        }
        self.recovery_steps -= 1;
        let mut brace_depth = 0usize;
        while let Some(tok) = self.tokens.get(self.index) {
            match &tok.kind {
                TokenKind::Symbol(s) if s == "{" => {
                    brace_depth += 1;
                    self.index += 1;
                }
                TokenKind::Symbol(s) if s == "}" => {
                    if brace_depth == 0 {
                        break;
                    }
                    brace_depth -= 1;
                    self.index += 1;
                }
                TokenKind::Symbol(s) if s == ";" && brace_depth == 0 => {
                    self.index += 1;
                    break;
                }
                _ => {
                    self.index += 1;
                }
            }
        }
        // STRICT MONOTONIC PROGRESS REDLINE
        if self.index <= prev_idx {
            self.index = (prev_idx + 1).min(self.tokens.len());
        }
        self.index < self.tokens.len()
    }

    pub(super) fn peek(&self) -> Option<&'a Token> {
        self.tokens.get(self.index)
    }

    pub(super) fn current_span(&self) -> Range<usize> {
        self.peek()
            .map(|t| t.span.clone())
            .unwrap_or(self.source_len..self.source_len)
    }

    pub(super) fn peek_sym(&self, sym: &str) -> bool {
        matches!(self.peek(), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == sym)
    }

    pub(super) fn consume_sym(&mut self, sym: &str) -> bool {
        if self.peek_sym(sym) {
            self.index += 1;
            true
        } else {
            false
        }
    }

    pub(super) fn expect_sym(&mut self, sym: &str) -> C11Result<Range<usize>> {
        if let Some(Token {
            kind: TokenKind::Symbol(s),
            span,
        }) = self.peek()
        {
            if s == sym {
                self.index += 1;
                return Ok(span.clone());
            }
        }
        Err(c11_error(
            self.file,
            self.current_span(),
            "E-C11-SYNTAX",
            "parse",
            format!("expected symbol {sym}"),
        ))
    }

    pub(super) fn peek_kw(&self, kw: &str) -> bool {
        matches!(self.peek(), Some(Token { kind: TokenKind::Keyword(k), .. }) if k == kw)
    }

    pub(super) fn consume_kw(&mut self, kw: &str) -> bool {
        if self.peek_kw(kw) {
            self.index += 1;
            true
        } else {
            false
        }
    }

    pub(super) fn expect_kw(&mut self, kw: &str) -> C11Result<()> {
        if self.consume_kw(kw) {
            Ok(())
        } else {
            Err(c11_error(
                self.file,
                self.current_span(),
                "E-C11-SYNTAX",
                "parse",
                format!("expected keyword {kw}"),
            ))
        }
    }

    pub(super) fn expect_ident(&mut self) -> C11Result<(String, Range<usize>)> {
        if let Some(Token {
            kind: TokenKind::Ident(name),
            span,
        }) = self.peek()
        {
            self.index += 1;
            return Ok((name.clone(), span.clone()));
        }
        Err(c11_error(
            self.file,
            self.current_span(),
            "E-C11-SYNTAX",
            "parse",
            "expected identifier",
        ))
    }
}

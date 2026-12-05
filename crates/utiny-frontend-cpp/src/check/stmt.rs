use super::*;

// ============================================================================
// Statements
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn stmt(&mut self, s: &Stmt) -> CheckedStmt {
        if self.terminated && !self.unreachable_warned && !matches!(s, Stmt::Empty(_)) {
            {
                self.unreachable_warned = true;
                self.warn(
                    "W-CPP-UNREACHABLE",
                    s.span(),
                    "unreachable statement after unconditional control transfer",
                    "remove code after `return`/`throw`/`break`/`continue`",
                );
            }
        }
        match s {
            Stmt::Block(stmts, span) => self.stmts_scoped(stmts, span),
            Stmt::VarDecl(decls, span) => {
                let mut out = Vec::new();
                for vd in decls {
                    out.push(self.var_decl(vd, span));
                }
                if out.len() == 1 {
                    out.remove(0)
                } else {
                    CheckedStmt::Block(out, span.clone())
                }
            }
            Stmt::StructuredBinding {
                is_const: _,
                is_ref: _,
                is_rval_ref: _,
                names,
                init,
                span,
            } => self.structured_binding(names, init, span),
            Stmt::Expr(e, span) => {
                let ce = self.expr(e);
                CheckedStmt::Expr(ce, span.clone())
            }
            Stmt::Return(e, span) => self.return_stmt(e.as_ref(), span),
            Stmt::If {
                is_constexpr,
                init,
                cond,
                then_branch,
                else_branch,
                span,
            } => self.if_stmt(
                *is_constexpr,
                init.as_deref(),
                cond,
                then_branch,
                else_branch.as_deref(),
                span,
            ),
            Stmt::While { cond, body, span } => {
                let c = self.expr(cond);
                let c = self.to_bool(c, &cond.span);
                let saved = self.terminated;
                self.terminated = false;
                self.loop_depth += 1;
                let b = self.stmt(body);
                self.loop_depth -= 1;
                self.terminated = saved;
                CheckedStmt::While {
                    cond: c,
                    body: Box::new(b),
                    span: span.clone(),
                }
            }
            Stmt::DoWhile { body, cond, span } => {
                let saved = self.terminated;
                self.terminated = false;
                self.loop_depth += 1;
                let b = self.stmt(body);
                self.loop_depth -= 1;
                self.terminated = saved;
                let c = self.expr(cond);
                let c = self.to_bool(c, &cond.span);
                CheckedStmt::DoWhile {
                    body: Box::new(b),
                    cond: c,
                    span: span.clone(),
                }
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
                span,
            } => self.for_stmt(init.as_deref(), cond.as_ref(), step.as_ref(), body, span),
            Stmt::RangeFor {
                decl,
                range,
                body,
                span,
            } => self.range_for(decl, range, body, span),
            Stmt::Switch { cond, cases, span } => self.switch_stmt(cond, cases, span),
            Stmt::Break(span) => {
                if self.loop_depth == 0 && self.switch_stack.is_empty() {
                    self.err(
                        "E-CPP-SYNTAX",
                        span,
                        "`break` outside of a loop or switch",
                        "use `break` only inside loops or switch statements",
                    );
                }
                self.terminated = true;
                CheckedStmt::Break(span.clone())
            }
            Stmt::Continue(span) => {
                if self.loop_depth == 0 {
                    self.err(
                        "E-CPP-SYNTAX",
                        span,
                        "`continue` outside of a loop",
                        "use `continue` only inside loops",
                    );
                }
                self.terminated = true;
                CheckedStmt::Continue(span.clone())
            }
            Stmt::Try {
                try_body,
                catches,
                span,
            } => self.try_stmt(try_body, catches, span),
            Stmt::Throw(e, span) => {
                let ce = e.as_ref().map(|x| self.expr(x));
                self.terminated = true;
                CheckedStmt::Throw {
                    expr: ce,
                    span: span.clone(),
                }
            }
            Stmt::StaticAssert { cond, msg, span } => {
                let v = self.s.eval_const_expr(cond);
                match v {
                    Some(cv) if cv.as_bool() => CheckedStmt::Empty,
                    Some(_) => {
                        self.err(
                            "E-CPP-CONSTEXPR",
                            span,
                            format!(
                                "static_assert failed: {}",
                                msg.clone()
                                    .unwrap_or_else(|| "assertion is false".to_owned())
                            ),
                            "ensure the constant expression evaluates to true",
                        );
                        CheckedStmt::Empty
                    }
                    None => {
                        self.err(
                            "E-CPP-CONSTEXPR",
                            span,
                            "static_assert condition is not a constant expression",
                            "use only compile-time evaluable expressions in static_assert",
                        );
                        CheckedStmt::Empty
                    }
                }
            }
            Stmt::LocalItem(item) => {
                // Local class/enum definitions: collect but do not codegen methods here.
                self.s.collect_item(item);
                CheckedStmt::Empty
            }
            Stmt::Fallthrough(_) => CheckedStmt::Empty,
            Stmt::Unsupported { feature, msg, span } => {
                let f = feature.clone();
                self.s.emit_unsupported(span.clone(), &f, msg.clone());
                CheckedStmt::Empty
            }
            Stmt::Empty(_) => CheckedStmt::Empty,
        }
    }
}

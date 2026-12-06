use super::*;

mod containers;
mod control_flow;
// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    pub(super) fn check_expr_inner(&mut self, expr: &Expr, expected: Option<&Ty>) -> Ty {
        match &expr.kind {
            ExprKind::Lit(lit) => lit_type(lit),
            ExprKind::Path { segments } => self.check_path_expr(segments, &expr.span, expected),
            ExprKind::Tuple(elems) => self.check_tuple(elems, expected),
            ExprKind::Array(elems) => self.check_array(elems, expected),
            ExprKind::ArrayRepeat { elem, len } => self.check_array_repeat(elem, len, expected),
            ExprKind::StructLit { path, fields, base } => {
                self.check_struct_lit(path, fields, base.as_deref(), &expr.span, expected)
            }
            ExprKind::Block { block, .. } => {
                self.push_scope();
                let t = self.check_block(block, expected);
                self.pop_scope();
                t.unwrap_or(Ty::Unit)
            }
            ExprKind::UnsafeBlock(block) => {
                self.error(unsupported_diag(
                    &block.span,
                    "unsafe",
                    "`unsafe` blocks permit raw-memory operations outside the Safe Rust 2024 boundary",
                ));
                Ty::Error
            }
            ExprKind::AsyncBlock(block) => {
                self.error(unsupported_diag(
                    &block.span,
                    "async",
                    "`async` blocks require a scheduler outside the deterministic VM boundary",
                ));
                Ty::Error
            }
            ExprKind::Binary { op, lhs, rhs } => self.check_binary(*op, lhs, rhs, expr),
            ExprKind::Unary { op, expr: inner } => self.check_unary(*op, inner, expr),
            ExprKind::Ref {
                mutable,
                expr: inner,
            } => {
                if *mutable {
                    self.mark_place_mutated(inner);
                }
                // `&s[a..b]` / `&v[a..b]`: slicing already produces a reference type.
                if let ExprKind::Index { index, .. } = &inner.kind {
                    if matches!(index.kind, ExprKind::Range { .. }) {
                        return self.check_expr(inner, None);
                    }
                }
                let it = self.check_expr(inner, None);
                if matches!(it, Ty::Str) {
                    // `&str literal` style: &"abc" stays &str.
                    return Ty::Ref {
                        mutable: false,
                        lifetime: Some("static".to_owned()),
                        inner: Box::new(Ty::Str),
                    };
                }
                Ty::Ref {
                    mutable: *mutable,
                    lifetime: None,
                    inner: Box::new(it),
                }
            }
            ExprKind::Assign { op, lhs, rhs } => {
                self.check_assign(*op, lhs, rhs);
                Ty::Unit
            }
            ExprKind::Cast { expr: inner, ty } => {
                let from = self.check_expr(inner, None);
                let target = resolve_type_pub_of(self, ty);
                if !cast_allowed(&from, &target) {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!(
                            "invalid cast from `{}` to `{}`",
                            from.display_in(self.prog),
                            target.display_in(self.prog)
                        ),
                        &expr.span,
                        "only numeric, char, and bool casts are supported",
                    ));
                }
                target
            }
            ExprKind::Call { callee, args } => self.check_call(callee, args, &expr.span, expected),
            ExprKind::MethodCall {
                receiver,
                method,
                turbofish,
                args,
                method_span,
            } => {
                let t = self.check_method_call(
                    receiver,
                    method,
                    turbofish,
                    args,
                    method_span,
                    &expr.span,
                    expected,
                );
                // Track potential mutation for unused-mut analysis.
                if let Some(Callee::Fn { id, .. }) =
                    self.out.calls.get(&span_key(&expr.span)).cloned()
                {
                    let fdef = &self.prog.fns[id];
                    let mutates = fdef.self_mut
                        || matches!(fdef.param_tys.first(), Some(Ty::Ref { mutable: true, .. }));
                    if mutates {
                        self.mark_place_mutated(receiver);
                    }
                } else if let Some(Callee::Builtin(b)) =
                    self.out.calls.get(&span_key(&expr.span)).cloned()
                {
                    use BuiltinMethod::*;
                    if matches!(
                        b,
                        VecPush
                            | VecPop
                            | MapInsert
                            | MapRemove
                            | EntryOrInsert
                            | StrPush
                            | StrPushStr
                            | SliceSwap
                            | RefCellBorrowMut
                            | VecExtend
                    ) {
                        self.mark_place_mutated(receiver);
                    }
                }
                t
            }
            ExprKind::Field { receiver, field } => {
                let (t, _) = self.check_field_access(receiver, field, &expr.span);
                t
            }
            ExprKind::TupleIndex { receiver, index } => {
                let rt = self.check_expr(receiver, None);
                let peeled = peel_refs_ty(&rt);
                match peeled {
                    Ty::Tuple(ts) => ts.get(*index).cloned().unwrap_or_else(|| {
                        self.error(err_span(
                            "E-RUST-TYPE",
                            "type_check",
                            format!("tuple index {index} out of range"),
                            &expr.span,
                            "index within the tuple arity",
                        ));
                        Ty::Error
                    }),
                    _ => {
                        self.error(err_span(
                            "E-RUST-TYPE",
                            "type_check",
                            format!(
                                "cannot index into `{}` by tuple index",
                                rt.display_in(self.prog)
                            ),
                            &expr.span,
                            "tuple indexing requires a tuple value",
                        ));
                        Ty::Error
                    }
                }
            }
            ExprKind::Index { receiver, index } => self.check_index(receiver, index, &expr.span),
            ExprKind::Range {
                start,
                end,
                inclusive,
            } => {
                let st = start.as_deref().map(|e| self.check_expr(e, None));
                let et = end.as_deref().map(|e| self.check_expr(e, st.as_ref()));
                let elem = match (&st, &et) {
                    (Some(a), Some(b)) => self.unify(a, b).unwrap_or_else(|| a.clone()),
                    (Some(a), None) => a.clone(),
                    (None, Some(b)) => b.clone(),
                    (None, None) => Ty::IntVar,
                };
                Ty::Range {
                    elem: Box::new(elem.resolve_defaults()),
                    inclusive: *inclusive,
                }
            }
            ExprKind::Try(inner) => self.check_try(inner, &expr.span),
            ExprKind::Await(inner) => {
                self.error(unsupported_diag(
                    &inner.span,
                    "async",
                    "`await` requires an async runtime outside the deterministic VM boundary",
                ));
                Ty::Error
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => self.check_if(expr, cond, then_block, else_branch, expected),
            ExprKind::IfLet {
                pat,
                scrutinee,
                then_block,
                else_branch,
            } => self.check_if_let(expr, pat, scrutinee, then_block, else_branch, expected),
            ExprKind::Match { scrutinee, arms } => {
                self.check_match(scrutinee, arms, &expr.span, expected)
            }
            ExprKind::Loop { body, .. } => self.check_loop(body),
            ExprKind::While { cond, body, .. } => self.check_while(cond, body),
            ExprKind::WhileLet {
                pat,
                scrutinee,
                body,
                ..
            } => self.check_while_let(pat, scrutinee, body),
            ExprKind::For {
                pat, iter, body, ..
            } => self.check_for(pat, iter, body),
            ExprKind::Break { value, .. } => self.check_break(expr, value),
            ExprKind::Continue { .. } => self.check_continue(expr),
            ExprKind::Return(value) => {
                let ret = self.ret_ty.clone();
                match value {
                    Some(v) => {
                        self.check_expr(v, Some(&ret));
                    }
                    None => {
                        if ret != Ty::Unit {
                            self.error(err_span(
                                "E-RUST-TYPE",
                                "type_check",
                                format!(
                                    "mismatched types: expected `{}` because of return type",
                                    ret.display_in(self.prog)
                                ),
                                &expr.span,
                                "return a value of the declared type",
                            ));
                        }
                    }
                }
                self.diverges = true;
                Ty::Never
            }
            ExprKind::Closure {
                is_move,
                params,
                ret_ty,
                body,
            } => self.check_closure(
                *is_move,
                params,
                ret_ty.as_ref(),
                body,
                &expr.span,
                expected,
            ),
            ExprKind::MacroCall { name, args } => self.check_macro_call(name, args, expr, expected),
            ExprKind::Error => Ty::Error,
        }
    }
}

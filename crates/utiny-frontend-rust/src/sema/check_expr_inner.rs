use super::*;

// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    pub(super) fn check_expr_inner(&mut self, expr: &Expr, expected: Option<&Ty>) -> Ty {
        match &expr.kind {
            ExprKind::Lit(lit) => lit_type(lit),
            ExprKind::Path { segments } => self.check_path_expr(segments, &expr.span, expected),
            ExprKind::Tuple(elems) => {
                let elem_expected: Vec<Option<Ty>> = match expected {
                    Some(Ty::Tuple(ts)) if ts.len() == elems.len() => {
                        ts.iter().cloned().map(Some).collect()
                    }
                    _ => vec![None; elems.len()],
                };
                let tys: Vec<Ty> = elems
                    .iter()
                    .enumerate()
                    .map(|(i, e)| self.check_expr(e, elem_expected.get(i).and_then(|x| x.as_ref())))
                    .collect();
                if tys.is_empty() {
                    // Canonicalize the unit expression `()` to `Ty::Unit`.
                    Ty::Unit
                } else {
                    Ty::Tuple(tys)
                }
            }
            ExprKind::Array(elems) => {
                let elem_expected = match expected {
                    Some(Ty::Array { elem, .. }) => Some((**elem).clone()),
                    _ => None,
                };
                let mut elem_ty = elem_expected.clone().unwrap_or(Ty::Infer);
                for e in elems {
                    let t = self.check_expr(e, elem_expected.as_ref());
                    elem_ty = self
                        .unify(&t, &elem_ty)
                        .unwrap_or_else(|| self.unify_or_report(&elem_ty, &t, &e.span));
                }
                Ty::Array {
                    elem: Box::new(elem_ty.resolve_defaults()),
                    len: elems.len(),
                }
            }
            ExprKind::ArrayRepeat { elem, len } => {
                let elem_expected = match expected {
                    Some(Ty::Array { elem, .. }) => Some((**elem).clone()),
                    _ => None,
                };
                let t = self.check_expr(elem, elem_expected.as_ref());
                let n = const_eval_int_prog(self.prog, len, &self.module).unwrap_or(0);
                Ty::Array {
                    elem: Box::new(t.resolve_defaults()),
                    len: usize::try_from(n).unwrap_or(0),
                }
            }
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
            } => {
                let ct = self.check_expr(cond, None);
                self.unify_or_report(&Ty::Bool, &ct, &cond.span);
                let saved = self.diverges;
                self.diverges = false;
                let tt = self.check_block(then_block, expected);
                let then_div = self.diverges;
                self.diverges = false;
                let et = match else_branch {
                    Some(e) => {
                        let t = self.check_expr(e, expected);
                        Some((t, self.diverges))
                    }
                    None => None,
                };
                let else_div = et.as_ref().map(|(_, d)| *d).unwrap_or(false);
                self.diverges = saved || (then_div && else_branch.is_some() && else_div);
                match (tt, et) {
                    (Some(a), Some((b, _))) => {
                        if b == Ty::Never {
                            a
                        } else if a == Ty::Never {
                            b
                        } else {
                            self.unify_or_report(&a, &b, &expr.span)
                        }
                    }
                    (Some(a), None) => {
                        if a != Ty::Unit && a != Ty::Never {
                            self.error(err_span(
                                "E-RUST-TYPE",
                                "type_check",
                                format!(
                                    "`if` without `else` must have unit type, found `{}`",
                                    a.display_in(self.prog)
                                ),
                                &expr.span,
                                "add an `else` branch or make the `if` body return unit",
                            ));
                        }
                        Ty::Unit
                    }
                    _ => Ty::Unit,
                }
            }
            ExprKind::IfLet {
                pat,
                scrutinee,
                then_block,
                else_branch,
            } => {
                let st = self.check_expr(scrutinee, None);
                self.check_pattern_with_scrut_mode(pat, &st);
                let saved = self.diverges;
                self.diverges = false;
                let tt = self.check_block(then_block, expected);
                let then_div = self.diverges;
                self.diverges = false;
                let et = else_branch.as_ref().map(|e| {
                    let t = self.check_expr(e, expected);
                    (t, self.diverges)
                });
                let else_div = et.as_ref().map(|(_, d)| *d).unwrap_or(false);
                self.diverges = saved || (then_div && else_branch.is_some() && else_div);
                match (tt, et) {
                    (Some(a), Some((b, _))) => self.unify_or_report(&a, &b, &expr.span),
                    _ => Ty::Unit,
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.check_match(scrutinee, arms, &expr.span, expected)
            }
            ExprKind::Loop { body, .. } => {
                self.loop_depth += 1;
                self.check_block(body, None);
                self.loop_depth -= 1;
                Ty::Never
            }
            ExprKind::While { cond, body, .. } => {
                let ct = self.check_expr(cond, None);
                self.unify_or_report(&Ty::Bool, &ct, &cond.span);
                self.loop_depth += 1;
                self.check_block(body, None);
                self.loop_depth -= 1;
                Ty::Unit
            }
            ExprKind::WhileLet {
                pat,
                scrutinee,
                body,
                ..
            } => {
                let st = self.check_expr(scrutinee, None);
                self.check_pattern_with_scrut_mode(pat, &st);
                self.loop_depth += 1;
                self.check_block(body, None);
                self.loop_depth -= 1;
                Ty::Unit
            }
            ExprKind::For {
                pat, iter, body, ..
            } => {
                let it = self.check_expr(iter, None);
                let item_ty = self.iterator_item_ty(&it, &iter.span);
                self.check_pattern_mode(pat, &item_ty, BindMode::Value);
                self.loop_depth += 1;
                self.check_block(body, None);
                self.loop_depth -= 1;
                Ty::Unit
            }
            ExprKind::Break { value, .. } => {
                if self.loop_depth == 0 {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        "`break` outside of a loop",
                        &expr.span,
                        "use `break` only inside loops",
                    ));
                }
                if let Some(v) = value {
                    self.check_expr(v, None);
                }
                self.diverges = true;
                Ty::Never
            }
            ExprKind::Continue { .. } => {
                if self.loop_depth == 0 {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        "`continue` outside of a loop",
                        &expr.span,
                        "use `continue` only inside loops",
                    ));
                }
                self.diverges = true;
                Ty::Never
            }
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

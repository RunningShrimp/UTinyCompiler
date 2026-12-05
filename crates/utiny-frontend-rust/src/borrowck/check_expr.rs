use super::*;

impl<'a> BorrowCk<'a> {
    // ------------------------------------------------------------------
    // Expression walk
    // ------------------------------------------------------------------

    pub(super) fn check_expr(&mut self, expr: &Expr, usage: Usage) {
        self.tick();
        match &expr.kind {
            ExprKind::Path { segments } if segments.len() == 1 => {
                if let Some(id) = self.lookup(&segments[0].name) {
                    self.use_local(id, expr, usage);
                }
            }
            ExprKind::Field { .. } | ExprKind::TupleIndex { .. } => {
                if let Some(place) = self.place_of(expr) {
                    match usage {
                        Usage::Value => {
                            let ty = self.ty_of(expr);
                            if !self.prog.is_copy(&ty.resolve_defaults().strip_lifetimes()) {
                                self.perform_move(&place, &ty, &expr.span);
                            } else {
                                self.check_not_moved(&place, &expr.span);
                            }
                        }
                        Usage::Ref | Usage::AssignWrite => {}
                    }
                }
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                self.check_expr(lhs, Usage::Value);
                self.check_expr(rhs, Usage::Value);
            }
            ExprKind::Unary { op, expr: inner } => {
                match op {
                    UnaryOp::Deref => {
                        // Reading/writing through a reference uses the reference.
                        if let ExprKind::Path { segments } = &inner.kind {
                            if segments.len() == 1 {
                                if let Some(id) = self.lookup(&segments[0].name) {
                                    self.touch_loans(id, &expr.span);
                                }
                            }
                        }
                        self.check_expr(inner, Usage::Ref);
                    }
                    _ => self.check_expr(inner, Usage::Value),
                }
            }
            ExprKind::Ref {
                mutable,
                expr: inner,
            } => {
                if let Some(place) = self.place_of(inner) {
                    self.conflict_check_new_loan(&place, *mutable, &expr.span);
                    if *mutable {
                        self.require_mut_place(&place, &expr.span);
                    }
                    self.check_not_moved(&place, &expr.span);
                } else {
                    self.check_expr(inner, Usage::Value);
                }
            }
            ExprKind::Assign { op, lhs, rhs } => {
                // RHS first (evaluation order), then the mutation.
                self.check_expr(rhs, Usage::Value);
                if op.is_none() {
                    // Simple assignment re-initializes: do not check the old moved state.
                    self.check_expr(lhs, Usage::AssignWrite);
                } else {
                    self.check_expr(lhs, Usage::Ref);
                }
                if let Some(place) = self.place_of(lhs) {
                    // `*a = v` through a mutable reference uses the reference, not a conflict.
                    let through_ref = matches!(
                        lhs.kind,
                        ExprKind::Unary {
                            op: UnaryOp::Deref,
                            ..
                        }
                    );
                    if !through_ref {
                        // Re-initialization clears moved state (if fully assigned).
                        if op.is_none() {
                            self.state.moved.remove(&place.root);
                        }
                        self.require_mut_place(&place, &lhs.span);
                        if let Some((loan, holder)) =
                            self.find_conflicting_loan_at(&place, false, lhs.span.start)
                        {
                            let _ = holder;
                            self.error_borrow_conflict(&place, &loan, true, &lhs.span);
                        }
                        self.check_not_moved_partial(&place, &lhs.span);
                    }
                }
            }
            ExprKind::Cast { expr: inner, .. } => self.check_expr(inner, Usage::Value),
            ExprKind::Call { callee, args } => {
                self.check_expr(callee, Usage::Ref);
                let by_value = self.call_by_value_args(callee, &expr.span, args.len());
                for (i, a) in args.iter().enumerate() {
                    let usage = if by_value.get(i).copied().unwrap_or(true) {
                        Usage::Value
                    } else {
                        Usage::Ref
                    };
                    self.check_expr(a, usage);
                }
            }
            ExprKind::MethodCall { receiver, args, .. } => {
                // Using the receiver path counts as a use of its loans (NLL last-use).
                if let ExprKind::Path { segments } = &receiver.kind {
                    if segments.len() == 1 {
                        if let Some(id) = self.lookup(&segments[0].name) {
                            self.touch_loans(id, &receiver.span);
                        }
                    }
                }
                // Receiver autoref: &self/&mut self borrow the receiver place.
                let (self_mut, self_value) = self.method_self_kind(&expr.span);
                if self_value {
                    self.check_expr(receiver, Usage::Value);
                } else if let Some(place) = self.place_of(receiver) {
                    self.conflict_check_new_loan(&place, self_mut, &expr.span);
                    if self_mut {
                        self.require_mut_place_impl(&place, &expr.span, true);
                        self.state.moved.remove(&place.root);
                    }
                    self.check_not_moved(&place, &expr.span);
                } else {
                    self.check_expr(receiver, Usage::Value);
                }
                for a in args {
                    self.check_expr(a, Usage::Value);
                }
            }
            ExprKind::Index { receiver, index } => {
                self.check_expr(receiver, Usage::Ref);
                self.check_expr(index, Usage::Value);
            }
            ExprKind::Tuple(es) | ExprKind::Array(es) => {
                for e in es {
                    self.check_expr(e, Usage::Value);
                }
            }
            ExprKind::ArrayRepeat { elem, len } => {
                self.check_expr(elem, Usage::Value);
                self.check_expr(len, Usage::Value);
            }
            ExprKind::StructLit { fields, base, .. } => {
                for (_, e, _) in fields {
                    self.check_expr(e, Usage::Value);
                }
                if let Some(b) = base {
                    self.check_expr(b, Usage::Value);
                }
            }
            ExprKind::Block { block, .. } => self.check_block(block),
            ExprKind::UnsafeBlock(_) | ExprKind::AsyncBlock(_) | ExprKind::Await(_) => {}
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.check_expr(cond, Usage::Value);
                let entry = self.state.clone();
                self.check_block(then_block);
                let then_state = std::mem::take(&mut self.state);
                self.state = entry.clone();
                if let Some(e) = else_branch {
                    self.check_expr(e, Usage::Value);
                }
                let else_state = std::mem::take(&mut self.state);
                self.state = FlowState::merge_branches(&then_state, &else_state);
            }
            ExprKind::IfLet {
                scrutinee,
                then_block,
                else_branch,
                ..
            } => {
                self.check_expr(scrutinee, Usage::Ref);
                let entry = self.state.clone();
                self.check_block(then_block);
                let then_state = std::mem::take(&mut self.state);
                self.state = entry.clone();
                if let Some(e) = else_branch {
                    self.check_expr(e, Usage::Value);
                }
                let else_state = std::mem::take(&mut self.state);
                self.state = FlowState::merge_branches(&then_state, &else_state);
            }
            ExprKind::Match { scrutinee, arms } => {
                self.check_expr(scrutinee, Usage::Ref);
                let entry = self.state.clone();
                let mut merged: Option<FlowState> = None;
                for arm in arms {
                    self.state = entry.clone();
                    self.push_scope();
                    self.declare_pattern(&arm.pat);
                    if let Some(g) = &arm.guard {
                        self.check_expr(g, Usage::Value);
                    }
                    self.check_expr(&arm.body, Usage::Value);
                    self.pop_scope();
                    let arm_state = std::mem::take(&mut self.state);
                    merged = Some(match merged {
                        None => arm_state,
                        Some(m) => FlowState::merge_branches(&m, &arm_state),
                    });
                }
                self.state = merged.unwrap_or(entry);
            }
            ExprKind::Loop { body, .. } => self.check_loop(body, None),
            ExprKind::While { cond, body, .. } => self.check_loop(body, Some(cond)),
            ExprKind::WhileLet {
                scrutinee, body, ..
            } => {
                self.check_expr(scrutinee, Usage::Ref);
                self.check_loop(body, None);
            }
            ExprKind::For {
                pat, iter, body, ..
            } => {
                self.check_expr(iter, Usage::Ref);
                self.push_scope();
                self.declare_pattern(pat);
                self.check_loop(body, None);
                self.pop_scope();
            }
            ExprKind::Break { value: Some(v), .. } => {
                self.check_expr(v, Usage::Value);
            }
            ExprKind::Break { .. } => {}
            ExprKind::Continue { .. } => {}
            ExprKind::Return(Some(v)) => {
                self.check_expr(v, Usage::Value);
                self.check_returned_ref(v, &expr.span);
            }
            ExprKind::Return(_) => {}
            ExprKind::Try(inner) => {
                self.check_expr(inner, Usage::Value);
            }
            ExprKind::Closure { body, is_move, .. } => {
                if *is_move {
                    // Move closures move captured non-Copy variables.
                    let mut captured = BTreeSet::new();
                    collect_free_paths(body, &self.scopes_snapshot(), &mut captured);
                    for name in captured {
                        if let Some(id) = self.lookup(&name) {
                            let ty = self.locals[id].ty.clone();
                            if !self.prog.is_copy(&ty.resolve_defaults().strip_lifetimes()) {
                                let place = Place::root_only(id);
                                self.perform_move(&place, &ty, &expr.span);
                            }
                        }
                    }
                }
                self.check_expr(body, Usage::Value);
            }
            ExprKind::Range { start, end, .. } => {
                if let Some(s) = start {
                    self.check_expr(s, Usage::Value);
                }
                if let Some(e) = end {
                    self.check_expr(e, Usage::Value);
                }
            }
            ExprKind::MacroCall { args, .. } => {
                // Built-in macro args are ordinary expressions for ownership purposes.
                let mut bag =
                    DiagnosticBag::new(utiny_core::diagnostic::DiagnosticLimits::default());
                let parsed = super::super::parser::parse_macro_arg_exprs(
                    &expr.span.file,
                    args,
                    utiny_core::diagnostic::DiagnosticLimits::default(),
                    &mut bag,
                );
                for a in &parsed {
                    self.check_expr(a, Usage::Value);
                }
            }
            _ => {}
        }
    }
}

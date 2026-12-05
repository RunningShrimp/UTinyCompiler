use super::*;

impl<'a> BorrowCk<'a> {
    pub(super) fn declare_pattern_locals(&mut self, pat: &Pattern) {
        match &pat.kind {
            PatternKind::Binding { name, subpat, .. } => {
                if name != "_" {
                    self.declare(name, Ty::Infer, false, pat.span.clone());
                }
                if let Some(s) = subpat {
                    self.declare_pattern_locals(s);
                }
            }
            PatternKind::Tuple(ps) | PatternKind::Slice(ps) | PatternKind::Or(ps) => {
                for p in ps {
                    self.declare_pattern_locals(p);
                }
            }
            PatternKind::Ref { inner, .. } => self.declare_pattern_locals(inner),
            PatternKind::TupleStruct { fields, .. } => {
                for f in fields {
                    self.declare_pattern_locals(f);
                }
            }
            PatternKind::Struct { fields, .. } => {
                for f in fields {
                    self.declare_pattern_locals(&f.pat);
                }
            }
            _ => {}
        }
    }

    pub(super) fn scan_reads_expr(&mut self, expr: &Expr, loop_floor: usize) {
        match &expr.kind {
            ExprKind::Path { segments } if segments.len() == 1 => {
                if let Some(id) = self.lookup(&segments[0].name) {
                    let end = expr.span.end.max(loop_floor);
                    let prev = self.last_read.get(&id).copied().unwrap_or(0);
                    self.last_read.insert(id, prev.max(end));
                }
            }
            ExprKind::Binary { lhs, rhs, .. } | ExprKind::Assign { lhs, rhs, .. } => {
                self.scan_reads_expr(lhs, loop_floor);
                self.scan_reads_expr(rhs, loop_floor);
            }
            ExprKind::Unary { expr, .. }
            | ExprKind::Ref { expr, .. }
            | ExprKind::Cast { expr, .. }
            | ExprKind::Try(expr)
            | ExprKind::Await(expr) => self.scan_reads_expr(expr, loop_floor),
            ExprKind::Call { callee, args } => {
                self.scan_reads_expr(callee, loop_floor);
                for a in args {
                    self.scan_reads_expr(a, loop_floor);
                }
            }
            ExprKind::MethodCall { receiver, args, .. } => {
                self.scan_reads_expr(receiver, loop_floor);
                for a in args {
                    self.scan_reads_expr(a, loop_floor);
                }
            }
            ExprKind::Field { receiver, .. } | ExprKind::TupleIndex { receiver, .. } => {
                self.scan_reads_expr(receiver, loop_floor)
            }
            ExprKind::Index { receiver, index } => {
                self.scan_reads_expr(receiver, loop_floor);
                self.scan_reads_expr(index, loop_floor);
            }
            ExprKind::Tuple(es) | ExprKind::Array(es) => {
                for e in es {
                    self.scan_reads_expr(e, loop_floor);
                }
            }
            ExprKind::ArrayRepeat { elem, len } => {
                self.scan_reads_expr(elem, loop_floor);
                self.scan_reads_expr(len, loop_floor);
            }
            ExprKind::StructLit { fields, base, .. } => {
                for (_, e, _) in fields {
                    self.scan_reads_expr(e, loop_floor);
                }
                if let Some(b) = base {
                    self.scan_reads_expr(b, loop_floor);
                }
            }
            ExprKind::Block { block, .. }
            | ExprKind::UnsafeBlock(block)
            | ExprKind::AsyncBlock(block) => {
                self.scan_reads_block(block, loop_floor);
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.scan_reads_expr(cond, loop_floor);
                self.scan_reads_block(then_block, loop_floor);
                if let Some(e) = else_branch {
                    self.scan_reads_expr(e, loop_floor);
                }
            }
            ExprKind::IfLet {
                scrutinee,
                then_block,
                else_branch,
                ..
            } => {
                self.scan_reads_expr(scrutinee, loop_floor);
                self.scan_reads_block(then_block, loop_floor);
                if let Some(e) = else_branch {
                    self.scan_reads_expr(e, loop_floor);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.scan_reads_expr(scrutinee, loop_floor);
                for arm in arms {
                    if let Some(g) = &arm.guard {
                        self.scan_reads_expr(g, loop_floor);
                    }
                    self.scan_reads_expr(&arm.body, loop_floor);
                }
            }
            ExprKind::Loop { body, .. } => {
                self.scan_reads_block(body, body.span.end);
            }
            ExprKind::While { cond, body, .. } => {
                self.scan_reads_expr(cond, loop_floor);
                self.scan_reads_block(body, body.span.end);
            }
            ExprKind::WhileLet {
                scrutinee, body, ..
            } => {
                self.scan_reads_expr(scrutinee, loop_floor);
                self.scan_reads_block(body, body.span.end);
            }
            ExprKind::For { iter, body, .. } => {
                self.scan_reads_expr(iter, loop_floor);
                self.scan_reads_block(body, body.span.end);
            }
            ExprKind::Break { value: Some(v), .. } => {
                self.scan_reads_expr(v, loop_floor);
            }
            ExprKind::Break { .. } => {}
            ExprKind::Return(Some(v)) => {
                self.scan_reads_expr(v, loop_floor);
            }
            ExprKind::Return(_) => {}
            ExprKind::Closure { body, .. } => self.scan_reads_expr(body, loop_floor),
            ExprKind::Range { start, end, .. } => {
                if let Some(s) = start {
                    self.scan_reads_expr(s, loop_floor);
                }
                if let Some(e) = end {
                    self.scan_reads_expr(e, loop_floor);
                }
            }
            ExprKind::MacroCall { args, .. } => {
                let mut bag =
                    DiagnosticBag::new(utiny_core::diagnostic::DiagnosticLimits::default());
                let parsed = super::super::parser::parse_macro_arg_exprs(
                    &expr.span.file,
                    args,
                    utiny_core::diagnostic::DiagnosticLimits::default(),
                    &mut bag,
                );
                for a in &parsed {
                    self.scan_reads_expr(a, loop_floor);
                }
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------------
    // Pass 2: move / borrow / mutability analysis
    // ------------------------------------------------------------------

    pub(super) fn check_block(&mut self, block: &Block) {
        self.push_scope();
        for stmt in &block.stmts {
            self.check_stmt(stmt);
        }
        if let Some(t) = &block.tail {
            self.check_expr(t, Usage::Value);
        }
        self.pop_scope();
    }

    pub(super) fn check_stmt(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::Let {
                pat,
                init,
                else_block,
                ..
            } => {
                // Declare first so loan/origin attachment finds the bindings.
                let declare_now =
                    matches!(init.as_ref().map(|e| &e.kind), Some(ExprKind::Ref { .. }));
                if declare_now {
                    self.declare_pattern(pat);
                }
                if let Some(e) = init {
                    self.check_expr(e, Usage::Value);
                    // `let r = &v;` binds loans to the pattern bindings.
                    if let ExprKind::Ref {
                        mutable,
                        expr: inner,
                    } = &e.kind
                    {
                        if let Some(place) = self.place_of(inner) {
                            let loan = Loan {
                                place: place.clone(),
                                mutable: *mutable,
                                borrow_span: e.span.clone(),
                                last_use: e.span.end,
                                last_use_span: e.span.clone(),
                            };
                            // Conflict check for the new borrow.
                            self.conflict_check_new_loan(&place, *mutable, &e.span);
                            // Mutability requirement.
                            if *mutable {
                                self.require_mut_place(&place, &e.span);
                            }
                            // Moved-place check.
                            self.check_not_moved(&place, &e.span);
                            // Attach loan + origin to pattern bindings.
                            let ids = self.pattern_binding_ids(pat);
                            for id in &ids {
                                self.state.loans.entry(*id).or_default().push(loan.clone());
                                let origin = match self.origin_of_place(&place) {
                                    RefOrigin::Param(i) => RefOrigin::Param(i),
                                    RefOrigin::Static => RefOrigin::Static,
                                    _ => RefOrigin::Local(place.root),
                                };
                                self.state.origins.insert(*id, origin);
                            }
                        }
                    } else {
                        // By-value init (the move itself is tracked by `check_expr` above).
                        let ids = self.pattern_binding_ids(pat);
                        // Propagate origins through simple path init.
                        if let ExprKind::Path { segments } = &e.kind {
                            if segments.len() == 1 {
                                if let Some(src) = self.lookup(&segments[0].name) {
                                    if let Some(o) = self.state.origins.get(&src).cloned() {
                                        for id in &ids {
                                            self.state.origins.insert(*id, o.clone());
                                        }
                                    }
                                    // Move loans? References are Copy; loans stay with source.
                                }
                            }
                        }
                    }
                }
                if let Some(b) = else_block {
                    self.check_block(b);
                }
                if !declare_now {
                    self.declare_pattern(pat);
                }
            }
            StmtKind::Item(_) => {}
            StmtKind::Expr { expr, .. } => {
                self.check_expr(expr, Usage::Value);
            }
        }
    }
}

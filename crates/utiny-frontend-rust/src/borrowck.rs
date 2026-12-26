//! `rustc`-grade ownership / move / borrow / lifetime checker for `rust2024/0.1`
//! (NLL approximation via CFG liveness with bounded two-pass loop handling).

use utiny_frontends_common::ScopeStack;

use super::ast::{Block, Expr, ExprKind, Pattern, PatternKind, Stmt, StmtKind, UnaryOp};
use super::sema::{err_span, span_key_pub};
use super::types::{Callee, CheckedCrate, FnDef, Ty};
use std::collections::{BTreeMap, BTreeSet};
use utiny_base::diagnostic::{Diagnostic, RelatedSpan, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;

// --- check_expr ---
impl<'a> BorrowCk<'a> {
    // ------------------------------------------------------------------
    // Expression walk
    // ------------------------------------------------------------------

    fn check_expr(&mut self, expr: &Expr, usage: Usage) {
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
                    DiagnosticBag::new(utiny_base::diagnostic::DiagnosticLimits::default());
                let parsed = super::parser::parse_macro_arg_exprs(
                    &expr.span.file,
                    args,
                    utiny_base::diagnostic::DiagnosticLimits::default(),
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

// --- collect_free_paths_pub_fn ---
/// Public capture analysis for lowering (closure env construction).
pub fn collect_free_paths_pub(expr: &Expr, bound: &BTreeSet<String>, out: &mut BTreeSet<String>) {
    collect_free_paths(expr, bound, out);
}

/// Collects free variable names referenced inside a closure body (approximate capture set).
fn collect_free_paths(expr: &Expr, bound: &BTreeSet<String>, out: &mut BTreeSet<String>) {
    match &expr.kind {
        ExprKind::Path { segments } if segments.len() == 1 => {
            let name = &segments[0].name;
            if bound.contains(name) {
                out.insert(name.clone());
            }
        }
        ExprKind::Binary { lhs, rhs, .. } | ExprKind::Assign { lhs, rhs, .. } => {
            collect_free_paths(lhs, bound, out);
            collect_free_paths(rhs, bound, out);
        }
        ExprKind::Unary { expr, .. }
        | ExprKind::Ref { expr, .. }
        | ExprKind::Cast { expr, .. }
        | ExprKind::Try(expr)
        | ExprKind::Field { receiver: expr, .. }
        | ExprKind::TupleIndex { receiver: expr, .. } => collect_free_paths(expr, bound, out),
        ExprKind::Call { callee, args } => {
            collect_free_paths(callee, bound, out);
            for a in args {
                collect_free_paths(a, bound, out);
            }
        }
        ExprKind::MethodCall { receiver, args, .. } => {
            collect_free_paths(receiver, bound, out);
            for a in args {
                collect_free_paths(a, bound, out);
            }
        }
        ExprKind::Index { receiver, index } => {
            collect_free_paths(receiver, bound, out);
            collect_free_paths(index, bound, out);
        }
        ExprKind::Tuple(es) | ExprKind::Array(es) => {
            for e in es {
                collect_free_paths(e, bound, out);
            }
        }
        ExprKind::If {
            cond,
            then_block,
            else_branch,
        } => {
            collect_free_paths(cond, bound, out);
            collect_free_paths_block(then_block, bound, out);
            if let Some(e) = else_branch {
                collect_free_paths(e, bound, out);
            }
        }
        ExprKind::Match { scrutinee, arms } => {
            collect_free_paths(scrutinee, bound, out);
            for a in arms {
                if let Some(g) = &a.guard {
                    collect_free_paths(g, bound, out);
                }
                collect_free_paths(&a.body, bound, out);
            }
        }
        ExprKind::Block { block, .. } => collect_free_paths_block(block, bound, out),
        _ => {}
    }
}

fn collect_free_paths_block(block: &Block, bound: &BTreeSet<String>, out: &mut BTreeSet<String>) {
    for stmt in &block.stmts {
        if let StmtKind::Expr { expr, .. } = &stmt.kind {
            collect_free_paths(expr, bound, out);
        }
        if let StmtKind::Let { init: Some(e), .. } = &stmt.kind {
            collect_free_paths(e, bound, out);
        }
    }
    if let Some(t) = &block.tail {
        collect_free_paths(t, bound, out);
    }
}

// --- declare_pattern ---
impl<'a> BorrowCk<'a> {
    fn declare_pattern(&mut self, pat: &Pattern) {
        match &pat.kind {
            PatternKind::Binding {
                name,
                mutable,
                subpat,
                ..
            } => {
                if name != "_" {
                    let ty = self
                        .prog
                        .bind_types
                        .get(&span_key_pub(&pat.span))
                        .cloned()
                        .unwrap_or(Ty::Infer);
                    self.declare(name, ty, *mutable, pat.span.clone());
                }
                if let Some(s) = subpat {
                    self.declare_pattern(s);
                }
            }
            PatternKind::Tuple(ps) | PatternKind::Slice(ps) | PatternKind::Or(ps) => {
                for p in ps {
                    self.declare_pattern(p);
                }
            }
            PatternKind::Ref { inner, .. } => self.declare_pattern(inner),
            PatternKind::TupleStruct { fields, .. } => {
                for f in fields {
                    self.declare_pattern(f);
                }
            }
            PatternKind::Struct { fields, .. } => {
                for f in fields {
                    self.declare_pattern(&f.pat);
                }
            }
            _ => {}
        }
    }

    fn pattern_binding_ids(&self, pat: &Pattern) -> Vec<usize> {
        let mut out = Vec::new();
        self.collect_binding_ids(pat, &mut out);
        out
    }

    fn collect_binding_ids(&self, pat: &Pattern, out: &mut Vec<usize>) {
        match &pat.kind {
            PatternKind::Binding { name, subpat, .. } => {
                if name != "_" {
                    if let Some(id) = self.lookup(name) {
                        out.push(id);
                    }
                }
                if let Some(s) = subpat {
                    self.collect_binding_ids(s, out);
                }
            }
            PatternKind::Tuple(ps) | PatternKind::Slice(ps) | PatternKind::Or(ps) => {
                for p in ps {
                    self.collect_binding_ids(p, out);
                }
            }
            PatternKind::Ref { inner, .. } => self.collect_binding_ids(inner, out),
            PatternKind::TupleStruct { fields, .. } => {
                for f in fields {
                    self.collect_binding_ids(f, out);
                }
            }
            PatternKind::Struct { fields, .. } => {
                for f in fields {
                    self.collect_binding_ids(&f.pat, out);
                }
            }
            _ => {}
        }
    }

    /// Resolves a place expression to its root local + field path.
    fn place_of(&self, expr: &Expr) -> Option<Place> {
        match &expr.kind {
            ExprKind::Path { segments } if segments.len() == 1 => {
                self.lookup(&segments[0].name).map(Place::root_only)
            }
            ExprKind::Field { receiver, field } => {
                let mut p = self.place_of(receiver)?;
                p.path.push(field.clone());
                Some(p)
            }
            ExprKind::TupleIndex { receiver, index } => {
                let mut p = self.place_of(receiver)?;
                p.path.push(index.to_string());
                Some(p)
            }
            ExprKind::Unary {
                op: UnaryOp::Deref,
                expr,
            } => {
                // Deref of a reference: the place is the *target*; conservatively use the
                // reference's loan place.
                if let ExprKind::Path { segments } = &expr.kind {
                    if segments.len() == 1 {
                        if let Some(id) = self.lookup(&segments[0].name) {
                            if let Some(loans) = self.state.loans.get(&id) {
                                if let Some(l) = loans.first() {
                                    return Some(l.place.clone());
                                }
                            }
                        }
                    }
                }
                self.place_of(expr)
            }
            _ => None,
        }
    }

    fn origin_of_place(&self, place: &Place) -> RefOrigin {
        if place.root < self.fdef.param_tys.len() {
            RefOrigin::Param(place.root)
        } else {
            RefOrigin::Local(place.root)
        }
    }

    // ------------------------------------------------------------------
    // Move analysis
    // ------------------------------------------------------------------

    fn perform_move(&mut self, place: &Place, ty: &Ty, use_span: &SourceSpan) {
        // Using an already-moved place as a move source is itself a use-after-move.
        if self.is_moved(place) {
            self.error_use_after_move(place, ty, use_span);
            return;
        }
        // Borrow check: cannot move while borrowed (live loans overlapping).
        if let Some((loan, holder)) = self.find_conflicting_loan_at(place, false, use_span.start) {
            self.error_borrow_conflict_move(place, &loan, holder, use_span);
            // Move anyway to avoid cascades.
        }
        self.state
            .moved
            .entry(place.root)
            .or_default()
            .push(MovedPart {
                path: place.path.clone(),
                move_span: use_span.clone(),
            });
    }

    fn is_moved(&self, place: &Place) -> bool {
        let Some(parts) = self.state.moved.get(&place.root) else {
            return false;
        };
        // Whole variable moved?
        if parts.iter().any(|p| p.path.is_empty()) {
            return true;
        }
        // The exact path or one of its ancestors moved?
        parts.iter().any(|p| {
            !p.path.is_empty()
                && place.path.len() >= p.path.len()
                && place.path[..p.path.len()] == p.path[..]
        })
    }

    fn check_not_moved(&mut self, place: &Place, span: &SourceSpan) {
        if self.is_moved(place) {
            let ty = self
                .locals
                .get(place.root)
                .map(|l| l.ty.clone())
                .unwrap_or(Ty::Infer);
            self.error_use_after_move(place, &ty, span);
        }
    }

    fn error_use_after_move(&mut self, place: &Place, ty: &Ty, use_span: &SourceSpan) {
        let local = &self.locals[place.root];
        let name = place.display(&self.locals);
        let move_span = self
            .state
            .moved
            .get(&place.root)
            .and_then(|parts| {
                parts
                    .iter()
                    .find(|p| {
                        p.path.is_empty()
                            || place.path.starts_with(&p.path)
                            || p.path.starts_with(&place.path)
                    })
                    .or_else(|| parts.first())
            })
            .map(|p| p.move_span.clone())
            .unwrap_or_else(|| local.decl_span.clone());
        let mut d = err_span(
            "E-RUST-USE-AFTER-MOVE",
            "borrow_check",
            format!("borrow of moved value: `{name}`"),
            use_span,
            "borrow the value instead of moving it, or explicitly `.clone()` when an independent copy is needed",
        );
        d.message = format!("value used here after move: `{name}`");
        d.related.push(RelatedSpan::new(
            local.decl_span.file.clone(),
            local.decl_span.start,
            local.decl_span.end,
            format!(
                "move occurs because `{name}` has type `{}`, which does not implement `Copy`",
                ty.resolve_defaults()
                    .strip_lifetimes()
                    .display_in(self.prog)
            ),
        ));
        d.related.push(RelatedSpan::new(
            move_span.file,
            move_span.start,
            move_span.end,
            "value moved here".to_owned(),
        ));
        self.emit(d);
    }

    // ------------------------------------------------------------------
    // Borrow conflict analysis
    // ------------------------------------------------------------------

    /// Finds a live loan overlapping `place`. `shared_ok` = looking for mut-only conflicts.
    /// NLL liveness: a loan is live at byte position `pos` when its holder reference is
    /// read at or after `pos`.
    fn find_conflicting_loan_at(
        &self,
        place: &Place,
        shared_ok: bool,
        pos: usize,
    ) -> Option<(Loan, usize)> {
        for (holder, loans) in &self.state.loans {
            for loan in loans {
                if !loan.place.overlaps(place) {
                    continue;
                }
                if shared_ok && !loan.mutable {
                    continue;
                }
                let holder_last_read = self.last_read.get(holder).copied().unwrap_or(0);
                let live_until = loan.last_use.max(holder_last_read);
                if live_until >= pos {
                    return Some((loan.clone(), *holder));
                }
            }
        }
        None
    }

    fn conflict_check_new_loan(&mut self, place: &Place, mutable: bool, span: &SourceSpan) {
        if let Some((loan, holder)) = self.find_conflicting_loan_at(place, !mutable, span.start) {
            let _ = holder;
            self.error_borrow_conflict(place, &loan, mutable, span);
        }
    }
}

// --- declare_pattern_locals ---
impl<'a> BorrowCk<'a> {
    fn declare_pattern_locals(&mut self, pat: &Pattern) {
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

    fn scan_reads_expr(&mut self, expr: &Expr, loop_floor: usize) {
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
                    DiagnosticBag::new(utiny_base::diagnostic::DiagnosticLimits::default());
                let parsed = super::parser::parse_macro_arg_exprs(
                    &expr.span.file,
                    args,
                    utiny_base::diagnostic::DiagnosticLimits::default(),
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

    fn check_block(&mut self, block: &Block) {
        self.push_scope();
        for stmt in &block.stmts {
            self.check_stmt(stmt);
        }
        if let Some(t) = &block.tail {
            self.check_expr(t, Usage::Value);
        }
        self.pop_scope();
    }

    fn check_stmt(&mut self, stmt: &Stmt) {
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

// --- error_borrow_conflict ---
impl<'a> BorrowCk<'a> {
    fn error_borrow_conflict(
        &mut self,
        place: &Place,
        first: &Loan,
        new_mutable: bool,
        span: &SourceSpan,
    ) {
        let name = place.display(&self.locals);
        let (first_kind, new_kind) = if first.mutable {
            ("mutable", if new_mutable { "mutable" } else { "shared" })
        } else {
            ("shared", "mutable")
        };
        let mut d = err_span(
            "E-RUST-BORROW-CONFLICT",
            "borrow_check",
            format!(
                "cannot borrow `{name}` as {new_kind} because it is also borrowed as {first_kind}"
            ),
            span,
            "finish using the existing borrow before creating a conflicting borrow",
        );
        d.related.push(RelatedSpan::new(
            first.borrow_span.file.clone(),
            first.borrow_span.start,
            first.borrow_span.end,
            format!("first borrow occurs here ({first_kind})"),
        ));
        d.related.push(RelatedSpan::new(
            first.last_use_span.file.clone(),
            first.last_use_span.start,
            first.last_use_span.end,
            "first borrow is later used here".to_owned(),
        ));
        self.emit(d);
    }

    fn error_borrow_conflict_move(
        &mut self,
        place: &Place,
        first: &Loan,
        _holder: usize,
        span: &SourceSpan,
    ) {
        let name = place.display(&self.locals);
        let mut d = err_span(
            "E-RUST-BORROW-CONFLICT",
            "borrow_check",
            format!("cannot move out of `{name}` because it is borrowed"),
            span,
            "finish using the borrow before moving the value",
        );
        d.related.push(RelatedSpan::new(
            first.borrow_span.file.clone(),
            first.borrow_span.start,
            first.borrow_span.end,
            "borrow occurs here".to_owned(),
        ));
        d.related.push(RelatedSpan::new(
            first.last_use_span.file.clone(),
            first.last_use_span.start,
            first.last_use_span.end,
            "borrow is later used here".to_owned(),
        ));
        self.emit(d);
    }

    fn require_mut_place(&mut self, place: &Place, span: &SourceSpan) {
        self.require_mut_place_impl(place, span, false);
    }

    fn require_mut_place_impl(&mut self, place: &Place, span: &SourceSpan, through_ref_ok: bool) {
        let local = &self.locals[place.root];
        // Mutating *through* a `&mut` reference is legal regardless of binding mutability.
        if through_ref_ok && matches!(local.ty, Ty::Ref { mutable: true, .. }) {
            return;
        }
        if !local.mutable && place.path.is_empty() {
            let mut d = err_span(
                "E-RUST-BORROW-MUT-REQUIRED",
                "borrow_check",
                format!(
                    "cannot borrow `{}` as mutable, as it is not declared as mutable",
                    place.display(&self.locals)
                ),
                span,
                format!("declare the binding with `let mut {}`", local.name),
            );
            d.related.push(RelatedSpan::new(
                local.decl_span.file.clone(),
                local.decl_span.start,
                local.decl_span.end,
                format!(
                    "immutable binding `{0}` declared here; consider `let mut {0}`",
                    local.name
                ),
            ));
            self.emit(d);
        }
    }
}

// --- place ---
/// A place identifies a local variable plus an optional field projection path.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub root: usize,
    pub path: Vec<String>,
}

impl Place {
    fn root_only(root: usize) -> Self {
        Self {
            root,
            path: Vec::new(),
        }
    }

    fn overlaps(&self, other: &Place) -> bool {
        if self.root != other.root {
            return false;
        }
        let min = self.path.len().min(other.path.len());
        self.path[..min] == other.path[..min]
    }

    fn display(&self, locals: &[LocalDecl]) -> String {
        let mut s = locals
            .get(self.root)
            .map(|l| l.name.clone())
            .unwrap_or_else(|| format!("_{}", self.root));
        for p in &self.path {
            s.push('.');
            s.push_str(p);
        }
        s
    }
}

#[derive(Debug, Clone)]
struct LocalDecl {
    name: String,
    ty: Ty,
    mutable: bool,
    decl_span: SourceSpan,
}

#[derive(Debug, Clone)]
struct Loan {
    place: Place,
    mutable: bool,
    borrow_span: SourceSpan,
    /// Last use position (traversal index) of the reference holding this loan.
    last_use: usize,
    last_use_span: SourceSpan,
}

#[derive(Debug, Clone)]
struct MovedPart {
    path: Vec<String>,
    move_span: SourceSpan,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RefOrigin {
    Local(usize),
    Param(usize),
    Static,
    Unknown,
}

#[derive(Debug, Clone, Default)]
struct FlowState {
    /// Moved-out places per local (empty path = whole variable).
    moved: BTreeMap<usize, Vec<MovedPart>>,
    /// Active loans per holder local (the reference variable).
    loans: BTreeMap<usize, Vec<Loan>>,
    /// Reference origin per local.
    origins: BTreeMap<usize, RefOrigin>,
}

impl FlowState {
    fn merge_branches(a: &FlowState, b: &FlowState) -> FlowState {
        // Union of moves (a value is moved if moved on any reaching path).
        let mut out = a.clone();
        for (k, v) in &b.moved {
            let entry = out.moved.entry(*k).or_default();
            for m in v {
                if !entry.iter().any(|x| x.path == m.path) {
                    entry.push(m.clone());
                }
            }
        }
        out
    }
}

/// Per-function borrow checker.
pub struct BorrowCk<'a> {
    prog: &'a CheckedCrate,
    bag: &'a mut DiagnosticBag,
    fdef: &'a FnDef,
    locals: Vec<LocalDecl>,
    scopes: ScopeStack<usize>,
    state: FlowState,
    /// Precomputed last read position per local.
    last_read: BTreeMap<usize, usize>,
    pos: usize,
    emitted: BTreeSet<(String, String, usize, usize)>,
    ret_ty: Ty,
    loop_reenter: bool,
}

impl<'a> BorrowCk<'a> {
    pub fn new(prog: &'a CheckedCrate, bag: &'a mut DiagnosticBag, fn_id: usize) -> Self {
        let fdef = &prog.fns[fn_id];
        Self {
            prog,
            bag,
            fdef,
            locals: Vec::new(),
            scopes: ScopeStack::from_scope(BTreeMap::new()),
            state: FlowState::default(),
            last_read: BTreeMap::new(),
            pos: 0,
            emitted: BTreeSet::new(),
            ret_ty: fdef.ret_ty.clone(),
            loop_reenter: false,
        }
    }

    pub fn analyze(&mut self) {
        let Some(body) = self.fdef.body.clone() else {
            return;
        };
        // Declare params.
        for (i, name) in self.fdef.param_names.iter().enumerate() {
            let ty = self.fdef.param_tys[i].clone();
            self.declare(
                name,
                ty,
                self.fdef.param_muts[i],
                self.fdef.param_spans[i].clone(),
            );
        }
        // Pass 1: compute last reads.
        self.pos = 0;
        self.scan_reads_block(&body, 2);
        // Pass 2: the real analysis.
        self.pos = 0;
        self.scopes = ScopeStack::from_scope(BTreeMap::new());
        self.locals.clear();
        for (i, name) in self.fdef.param_names.iter().enumerate() {
            let ty = self.fdef.param_tys[i].clone();
            self.declare(
                name,
                ty,
                self.fdef.param_muts[i],
                self.fdef.param_spans[i].clone(),
            );
        }
        self.state = FlowState::default();
        // Top-level body walk with the return-reference check INSIDE the live scope.
        self.push_scope();
        for stmt in &body.stmts {
            self.check_stmt(stmt);
        }
        if let Some(tail) = &body.tail {
            self.check_expr(tail, Usage::Value);
            // Tail expression return-value lifetime check.
            self.check_returned_ref(tail, &tail.span);
        }
        self.pop_scope();
    }

    // ------------------------------------------------------------------
    // Scopes & locals
    // ------------------------------------------------------------------

    fn declare(&mut self, name: &str, ty: Ty, mutable: bool, span: SourceSpan) -> usize {
        let id = self.locals.len();
        self.locals.push(LocalDecl {
            name: name.to_owned(),
            ty,
            mutable,
            decl_span: span,
        });
        self.scopes.define(name, id);
        id
    }

    fn lookup(&self, name: &str) -> Option<usize> {
        self.scopes.lookup(name).copied()
    }

    fn push_scope(&mut self) {
        self.scopes.push();
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn ty_of(&self, expr: &Expr) -> Ty {
        self.prog
            .expr_types
            .get(&span_key_pub(&expr.span))
            .cloned()
            .unwrap_or(Ty::Infer)
    }

    fn emit(&mut self, d: Box<Diagnostic>) {
        let key = match &d.primary {
            Some(p) => (d.code.clone(), p.file.clone(), p.start, p.end),
            None => (d.code.clone(), String::new(), 0, 0),
        };
        if self.emitted.insert(key) {
            self.bag.push_boxed(d);
        }
    }

    // ------------------------------------------------------------------
    // Pass 1: last-read computation (loop bodies scanned twice)
    // ------------------------------------------------------------------

    fn tick(&mut self) -> usize {
        self.pos += 1;
        self.pos
    }

    fn scan_reads_block(&mut self, block: &Block, loop_floor: usize) {
        for stmt in &block.stmts {
            self.scan_reads_stmt(stmt, loop_floor);
        }
        if let Some(t) = &block.tail {
            self.scan_reads_expr(t, loop_floor);
        }
    }

    fn scan_reads_stmt(&mut self, stmt: &Stmt, loop_floor: usize) {
        match &stmt.kind {
            StmtKind::Let {
                pat,
                init,
                else_block,
                ..
            } => {
                if let Some(e) = init {
                    self.scan_reads_expr(e, loop_floor);
                }
                if let Some(b) = else_block {
                    self.scan_reads_block(b, loop_floor);
                }
                self.declare_pattern_locals(pat);
            }
            StmtKind::Item(_) => {}
            StmtKind::Expr { expr, .. } => self.scan_reads_expr(expr, loop_floor),
        }
    }
}

// --- scopes_snapshot ---
impl<'a> BorrowCk<'a> {
    fn scopes_snapshot(&self) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for s in self.scopes.iter_scopes_rev().rev() {
            out.extend(s.keys().cloned());
        }
        out
    }

    fn check_loop(&mut self, body: &Block, cond: Option<&Expr>) {
        let entry = self.state.clone();
        if let Some(c) = cond {
            self.check_expr(c, Usage::Value);
        }
        self.check_block(body);
        let after_first = std::mem::take(&mut self.state);
        // Second iteration to catch cross-iteration moves/borrows.
        self.state = FlowState::merge_branches(&entry, &after_first);
        self.loop_reenter = true;
        if let Some(c) = cond {
            self.check_expr(c, Usage::Value);
        }
        self.check_block(body);
        self.loop_reenter = false;
        let after_second = std::mem::take(&mut self.state);
        self.state = FlowState::merge_branches(&after_first, &after_second);
    }

    fn use_local(&mut self, id: usize, expr: &Expr, usage: Usage) {
        // Update loan last-use positions.
        self.touch_loans(id, &expr.span);
        let ty = self.locals[id].ty.clone();
        match usage {
            Usage::Value => {
                if self.prog.is_copy(&ty.resolve_defaults().strip_lifetimes()) {
                    self.check_not_moved(&Place::root_only(id), &expr.span);
                } else {
                    self.perform_move(&Place::root_only(id), &ty, &expr.span);
                }
            }
            Usage::Ref => {
                self.check_not_moved(&Place::root_only(id), &expr.span);
            }
            Usage::AssignWrite => {
                // Re-initialization after a move is legal; mutability is checked elsewhere.
            }
        }
    }

    fn touch_loans(&mut self, id: usize, span: &SourceSpan) {
        if let Some(loans) = self.state.loans.get_mut(&id) {
            for l in loans.iter_mut() {
                if span.end >= l.last_use {
                    l.last_use = span.end;
                    l.last_use_span = span.clone();
                }
            }
        }
    }

    fn check_not_moved_partial(&mut self, place: &Place, span: &SourceSpan) {
        // Assignment to a partially moved non-Copy place is allowed (re-init of that path is
        // handled by `moved.remove` for whole places); only flag reads, handled elsewhere.
        let _ = (place, span);
    }

    /// Determines by-value parameter positions for a call.
    fn call_by_value_args(&self, callee: &Expr, call_span: &SourceSpan, argc: usize) -> Vec<bool> {
        // Sema records callees under the CALL span; older paths used the callee span.
        let key = span_key_pub(call_span);
        let alt_key = span_key_pub(&callee.span);
        let record = self
            .prog
            .calls
            .get(&key)
            .or_else(|| self.prog.calls.get(&alt_key));
        if let Some(Callee::Fn { id, .. }) = record {
            let fdef = &self.prog.fns[*id];
            let offset = usize::from(fdef.has_self);
            return (0..argc)
                .map(|i| {
                    fdef.param_tys
                        .get(i + offset)
                        .map(|t| !matches!(t, Ty::Ref { .. }))
                        .unwrap_or(true)
                })
                .collect();
        }
        if let Some(Callee::Builtin(b)) = record {
            use super::types::BuiltinMethod as B;
            let by_ref: bool = matches!(b, B::MapGet | B::MapContainsKey | B::MapRemove);
            return (0..argc).map(|i| !(by_ref && i == 0)).collect();
        }
        vec![true; argc]
    }

    fn method_self_kind(&self, span: &SourceSpan) -> (bool, bool) {
        let key = span_key_pub(span);
        if let Some(Callee::Fn { id, .. }) = self.prog.calls.get(&key) {
            let fdef = &self.prog.fns[*id];
            (fdef.self_mut, fdef.self_by_value)
        } else if let Some(Callee::Builtin(b)) = self.prog.calls.get(&key) {
            use super::types::BuiltinMethod as B;
            let mutable = matches!(
                b,
                B::VecPush
                    | B::VecPop
                    | B::MapInsert
                    | B::MapRemove
                    | B::EntryOrInsert
                    | B::StrPush
                    | B::StrPushStr
                    | B::SliceSwap
                    | B::VecExtend
            );
            (mutable, false)
        } else {
            (false, false)
        }
    }

    // ------------------------------------------------------------------
    // Return-reference lifetime checks
    // ------------------------------------------------------------------

    fn check_returned_ref(&mut self, expr: &Expr, span: &SourceSpan) {
        let ret = &self.ret_ty;
        let Ty::Ref {
            lifetime: ret_lt, ..
        } = ret
        else {
            return;
        };
        let Some(origin) = self.ref_origin_of(expr) else {
            return;
        };
        match origin {
            RefOrigin::Local(id) => {
                let local = &self.locals[id];
                let mut d = err_span(
                    "E-RUST-DANGLING-BORROW",
                    "borrow_check",
                    format!("cannot return reference to local variable `{}`", local.name),
                    span,
                    "return an owned value, or borrow from a caller-provided reference",
                );
                d.related.push(RelatedSpan::new(
                    local.decl_span.file.clone(),
                    local.decl_span.start,
                    local.decl_span.end,
                    format!("local variable `{}` declared here", local.name),
                ));
                self.emit(d);
            }
            RefOrigin::Param(idx) => {
                let param_ty = &self.fdef.param_tys[idx];
                let param_lt = match param_ty {
                    Ty::Ref { lifetime, .. } => lifetime.clone(),
                    _ => None,
                };
                match (ret_lt, &param_lt) {
                    (Some(r), Some(p)) => {
                        if *r != *p {
                            // Check outlives bounds `'p: 'r` declared on generics.
                            if !self
                                .fdef
                                .lifetime_params
                                .iter()
                                .any(|(n, bounds, _)| n == p && bounds.iter().any(|b| b == r))
                            {
                                let mut d = err_span(
                                    "E-RUST-LIFETIME",
                                    "borrow_check",
                                    format!(
                                        "lifetime mismatch: expected reference valid for `'{r}`, found reference with lifetime `'{p}`"
                                    ),
                                    span,
                                    format!(
                                        "the returned reference must be valid for `'{r}`; consider unifying the lifetimes or adding `'{p}: '{r}`"
                                    ),
                                );
                                for (n, _, lspan) in &self.fdef.lifetime_params {
                                    d.related.push(RelatedSpan::new(
                                        lspan.file.clone(),
                                        lspan.start,
                                        lspan.end,
                                        format!("lifetime parameter `'{n}` declared here"),
                                    ));
                                }
                                self.emit(d);
                            }
                        }
                    }
                    (None, _) | (_, None) => {
                        // Elision: single reference parameter is the only allowed source.
                        let ref_params: Vec<usize> = self
                            .fdef
                            .param_tys
                            .iter()
                            .enumerate()
                            .filter(|(_, t)| matches!(t, Ty::Ref { .. }))
                            .map(|(i, _)| i)
                            .collect();
                        let elision_ok = ref_params.len() == 1 && ref_params[0] == idx;
                        if !elision_ok && !self.fdef.has_self {
                            let mut d = err_span(
                                "E-RUST-LIFETIME",
                                "borrow_check",
                                "cannot infer an appropriate lifetime for the returned reference",
                                span,
                                "add explicit lifetime parameters to disambiguate the output lifetime",
                            );
                            if let Some(rs) = &self.fdef.ret_span {
                                d.related.push(RelatedSpan::new(
                                    rs.file.clone(),
                                    rs.start,
                                    rs.end,
                                    "return type lifetime declared here".to_owned(),
                                ));
                            }
                            self.emit(d);
                        }
                    }
                }
            }
            RefOrigin::Static | RefOrigin::Unknown => {}
        }
    }

    /// Computes the reference origin of an expression returning a reference.
    fn ref_origin_of(&self, expr: &Expr) -> Option<RefOrigin> {
        match &expr.kind {
            ExprKind::Ref { expr: inner, .. } => {
                let place = self.place_of(inner)?;
                Some(self.origin_of_place(&place))
            }
            ExprKind::Path { segments } if segments.len() == 1 => {
                let id = self.lookup(&segments[0].name)?;
                self.state
                    .origins
                    .get(&id)
                    .cloned()
                    .or(if id < self.fdef.param_tys.len() {
                        Some(RefOrigin::Param(id))
                    } else {
                        None
                    })
            }
            ExprKind::Lit(_) => Some(RefOrigin::Static),
            ExprKind::Unary {
                op: UnaryOp::Deref,
                expr,
            } => self.ref_origin_of(expr),
            ExprKind::Index { receiver, .. } | ExprKind::Field { receiver, .. } => {
                self.ref_origin_of(receiver)
            }
            ExprKind::Block { block, .. } => {
                block.tail.as_ref().and_then(|t| self.ref_origin_of(t))
            }
            ExprKind::If {
                then_block,
                else_branch,
                ..
            } => {
                if let Some(t) = &then_block.tail {
                    if let Some(o) = self.ref_origin_of(t) {
                        return Some(o);
                    }
                }
                else_branch.as_ref().and_then(|e| self.ref_origin_of(e))
            }
            _ => Some(RefOrigin::Unknown),
        }
    }
}

/// Usage mode for expression walks (by-value read vs. place reference).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Usage {
    Value,
    Ref,
    AssignWrite,
}

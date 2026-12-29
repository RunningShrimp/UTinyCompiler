//! Statement checking, control flow, inline asm, `_Static_assert`, reachability, and uninitialized-variable prescan.

use std::collections::{BTreeMap, BTreeSet};

use utiny_base::diagnostic::SourceSpan;
use utiny_frontend_kit::ScopeStack;
use utiny_frontend_kit::diag::{bind_error, type_error};

use crate::c_v2::types::{CTypeArena, CTypeKind};
use crate::c_v2::{
    AsmStmt, AssignOp, BlockItem, Declaration, Expr, ExprKind, ForInit, Initializer, OffsetofStep,
    StaticAssert, Stmt, StorageClass, UnaryOp,
};

use super::{BreakTarget, MAX_SEMA_DEPTH, Sema, SymbolId, SymbolKind, SymbolStorage};

impl<'a> Sema<'a> {
    fn stmt_span(stmt: &Stmt) -> &SourceSpan {
        match stmt {
            Stmt::Compound(_, s)
            | Stmt::Expr(_, s)
            | Stmt::If { span: s, .. }
            | Stmt::Switch { span: s, .. }
            | Stmt::While { span: s, .. }
            | Stmt::DoWhile { span: s, .. }
            | Stmt::For { span: s, .. }
            | Stmt::Goto(_, s)
            | Stmt::GotoExpr(_, s)
            | Stmt::Continue(s)
            | Stmt::Break(s)
            | Stmt::Return(_, s)
            | Stmt::Label(_, _, _, s)
            | Stmt::Case { span: s, .. }
            | Stmt::Default(_, s)
            | Stmt::Error(s) => s,
            Stmt::Decl(d) => &d.span,
            Stmt::Asm(a) => &a.span,
        }
    }

    pub(super) fn check_stmt(&mut self, stmt: &Stmt, open_scope: bool) {
        if !self.enter_depth(Self::stmt_span(stmt)) {
            return;
        }
        self.check_stmt_inner(stmt, open_scope);
        self.leave_depth();
    }

    fn check_if_stmt(&mut self, cond: &Expr, then_branch: &Stmt, else_branch: Option<&Stmt>) {
        let _ = self.check_expr_decayed(cond);
        let const_cond = self.eval_const_bool(cond);
        if self.eval_const_expr_quiet(cond).is_some() {
            self.emit_warning(
                "W-CONST-CONDITION",
                "condition is always constant",
                cond.span.clone(),
                "remove the redundant branch or use a runtime condition",
            );
        }
        let mut then_non_null = BTreeSet::new();
        let mut else_non_null = BTreeSet::new();
        self.non_null_syms_for_branch(cond, true, &mut then_non_null);
        self.non_null_syms_for_branch(cond, false, &mut else_non_null);
        let before = self.initialized_locals.clone();
        let before_const = self.const_locals.clone();
        let before_edges = self.active_label_edges.clone();
        let before_null = self.null_ptr_locals.clone();
        let mut mutated_in_if = BTreeSet::new();
        self.collect_assigned_syms_in_stmt(then_branch, &mut mutated_in_if);
        if let Some(el) = else_branch {
            self.collect_assigned_syms_in_stmt(el, &mut mutated_in_if);
        }

        let apply_branch_filter =
            |sema: &mut Self, on_true: bool, non_null: &BTreeSet<SymbolId>| {
                for s in non_null {
                    sema.null_ptr_locals.remove(s);
                }
                if let (Some((sym, bits, must_eq)), Some(edges)) =
                    (sema.branch_edge_filter(cond, on_true), &before_edges)
                {
                    let feasible = Self::filter_feasible_edges(edges, sym, bits, must_eq);
                    if !feasible.is_empty() {
                        sema.initialized_locals = Self::intersect_edge_inits(&feasible)
                            .union(&before)
                            .copied()
                            .collect();
                        sema.active_label_edges = Some(feasible);
                    }
                }
            };

        let check_dead = |sema: &mut Self, dead: &Stmt| {
            if stmt_has_label(dead) {
                sema.initialized_locals = before.clone();
                sema.const_locals = before_const.clone();
                sema.active_label_edges = before_edges.clone();
                sema.null_ptr_locals = before_null.clone();
                sema.entering_after_terminated = true;
                sema.check_stmt(dead, true);
                sema.entering_after_terminated = false;
            } else {
                sema.with_unevaluated(|s| s.check_stmt(dead, true));
            }
        };

        match const_cond {
            Some(true) => {
                apply_branch_filter(self, true, &then_non_null);
                self.check_stmt(then_branch, true);
                let after_then = self.initialized_locals.clone();
                let after_then_const = self.const_locals.clone();
                let after_then_null = self.null_ptr_locals.clone();
                if let Some(el) = else_branch {
                    check_dead(self, el);
                }
                self.initialized_locals = after_then;
                self.const_locals = after_then_const;
                self.null_ptr_locals = after_then_null;
            }
            Some(false) => {
                check_dead(self, then_branch);
                self.initialized_locals = before.clone();
                self.const_locals = before_const.clone();
                self.active_label_edges = before_edges.clone();
                self.null_ptr_locals = before_null.clone();
                if let Some(el) = else_branch {
                    apply_branch_filter(self, false, &else_non_null);
                    self.check_stmt(el, true);
                }
            }
            None => {
                apply_branch_filter(self, true, &then_non_null);
                self.check_stmt(then_branch, true);
                let after_then = self.initialized_locals.clone();
                let after_then_const = self.const_locals.clone();
                let after_then_null = self.null_ptr_locals.clone();
                let then_exits = self.stmt_definitely_exits(then_branch);
                let then_jumps = self.stmt_exits_or_jumps(then_branch);
                if let Some(el) = else_branch {
                    self.initialized_locals = before.clone();
                    self.const_locals = before_const;
                    self.active_label_edges = before_edges.clone();
                    self.null_ptr_locals = before_null;
                    apply_branch_filter(self, false, &else_non_null);
                    self.check_stmt(el, true);
                    let after_else = self.initialized_locals.clone();
                    let after_else_const = self.const_locals.clone();
                    let after_else_null = self.null_ptr_locals.clone();
                    let else_jumps = self.stmt_exits_or_jumps(el);
                    self.initialized_locals = match (then_jumps, else_jumps) {
                        (true, false) => after_else,
                        (false, true) | (true, true) => after_then,
                        (false, false) => after_then.intersection(&after_else).copied().collect(),
                    };
                    self.const_locals = match (then_jumps, else_jumps) {
                        (true, false) => after_else_const,
                        (false, true) | (true, true) => after_then_const,
                        (false, false) => {
                            let mut merged = after_then_const;
                            merged.retain(|k, v| after_else_const.get(k) == Some(v));
                            merged
                        }
                    };
                    self.null_ptr_locals = match (then_jumps, else_jumps) {
                        (true, false) => after_else_null,
                        (false, true) | (true, true) => after_then_null,
                        (false, false) => after_then_null
                            .intersection(&after_else_null)
                            .copied()
                            .collect(),
                    };
                } else {
                    self.initialized_locals = before;
                    self.const_locals = before_const;
                    if !then_exits {
                        for s in &mutated_in_if {
                            self.const_locals.remove(s);
                        }
                        self.const_locals
                            .retain(|k, v| after_then_const.get(k) == Some(v));
                    }
                    let mut fallthrough_null = before_null;
                    for s in &else_non_null {
                        fallthrough_null.remove(s);
                    }
                    self.null_ptr_locals = if then_jumps {
                        fallthrough_null
                    } else {
                        after_then_null
                            .intersection(&fallthrough_null)
                            .copied()
                            .collect()
                    };
                }
            }
        }
        self.active_label_edges = before_edges.map(|mut edges| {
            for (_, consts) in &mut edges {
                for s in &mutated_in_if {
                    consts.remove(s);
                }
            }
            edges
        });
    }

    fn check_stmt_inner(&mut self, stmt: &Stmt, open_scope: bool) {
        match stmt {
            Stmt::Compound(items, _) => {
                let mut terminated = self.entering_after_terminated;
                self.entering_after_terminated = false;
                if open_scope {
                    self.sym_scopes.push();
                    self.tag_scopes.push();
                }
                let mut local_lbls = BTreeMap::new();
                for item in items {
                    if let BlockItem::LocalLabels(names, _) = item {
                        for n in names {
                            let id = self.next_local_label_id;
                            self.next_local_label_id += 1;
                            local_lbls.insert(n.clone(), format!("__local#{id}#{n}"));
                        }
                    }
                }
                let pushed_lbls = !local_lbls.is_empty();
                if pushed_lbls {
                    self.local_label_scopes.push(local_lbls);
                }
                let mut warned_unreachable = false;
                for item in items {
                    let was_terminated = terminated;
                    if matches!(item, BlockItem::LocalLabels(..)) {
                        continue;
                    }
                    let wakes_from_terminated = match item {
                        BlockItem::Stmt(Stmt::Case { .. } | Stmt::Default(..)) => true,
                        BlockItem::Stmt(Stmt::Label(name, ..)) => {
                            self.fn_has_addr_label || self.reachable_labels.contains(name)
                        }
                        _ => false,
                    };
                    if wakes_from_terminated {
                        terminated = false;
                        warned_unreachable = false;
                    } else if terminated && !warned_unreachable {
                        let span = match item {
                            BlockItem::Decl(d) => d.span.clone(),
                            BlockItem::StaticAssert(sa) => sa.span.clone(),
                            BlockItem::LocalLabels(_, sp) => sp.clone(),
                            BlockItem::Stmt(s) => Self::stmt_span(s).clone(),
                        };
                        self.emit_warning(
                            "W-UNREACHABLE-CODE",
                            "unreachable statement or declaration",
                            span,
                            "remove the dead code or fix the preceding control flow",
                        );
                        warned_unreachable = true;
                    }
                    match item {
                        BlockItem::Decl(d) => {
                            if terminated {
                                self.with_unevaluated(|sema| sema.check_declaration(d, false));
                            } else {
                                self.check_declaration(d, false);
                            }
                        }
                        BlockItem::StaticAssert(sa) => self.check_static_assert(sa),
                        BlockItem::LocalLabels(..) => {}
                        BlockItem::Stmt(s) => {
                            self.entering_after_terminated =
                                wakes_from_terminated && was_terminated;
                            if terminated
                                && !stmt_has_case_or_reachable_label(
                                    s,
                                    &self.reachable_labels,
                                    self.fn_has_addr_label,
                                )
                            {
                                self.with_unevaluated(|sema| sema.check_stmt(s, true));
                            } else {
                                self.check_stmt(s, true);
                            }
                            self.entering_after_terminated = false;
                            if self.stmt_definitely_exits(s)
                                || matches!(s, Stmt::Break(_) | Stmt::Continue(_) | Stmt::Goto(..))
                            {
                                terminated = true;
                            }
                        }
                    }
                }
                if pushed_lbls {
                    self.local_label_scopes.pop();
                }
                if open_scope {
                    self.tag_scopes.pop();
                    self.sym_scopes.pop();
                }
            }
            Stmt::Decl(d) => self.check_declaration(d, false),
            Stmt::Expr(opt, _) => {
                if let Some(e) = opt {
                    let _ = self.check_expr_raw(e);
                    if let ExprKind::Call(callee, _) = &e.kind {
                        if let ExprKind::Ident(name) = &callee.kind {
                            if let Some(&sym_id) = self.sym_scopes.lookup(name) {
                                if self.nodiscard_syms.contains(&sym_id) {
                                    self.emit_warning(
                                        "W-C23-NODISCARD",
                                        format!(
                                            "ignoring return value of `[[nodiscard]]` function `{name}`"
                                        ),
                                        e.span.clone(),
                                        "use the return value or explicitly cast `(void)`",
                                    );
                                }
                            }
                        }
                    }
                }
            }
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => self.check_if_stmt(cond, then_branch, else_branch.as_deref()),
            Stmt::Switch { cond, body, span } => {
                let _ = self.check_expr_decayed(cond);
                let mut has_default = false;
                if let Stmt::Compound(items, _) = body.as_ref() {
                    for (idx, item) in items.iter().enumerate() {
                        if matches!(item, BlockItem::Stmt(Stmt::Default(..))) {
                            has_default = true;
                        }
                        // Check fallthrough between non-empty case arms.
                        if let BlockItem::Stmt(Stmt::Case { stmt: inner, .. }) = item {
                            // Unwrap nested Case labels (stacked `case 0: case 1:`)
                            let mut cur = inner.as_ref();
                            while let Stmt::Case { stmt: next, .. } = cur {
                                cur = next.as_ref();
                            }
                            if matches!(cur, Stmt::Default(..)) {
                                has_default = true;
                                continue;
                            }
                            let mut arm_stmts: Vec<&Stmt> = vec![cur];
                            let mut next_is_case = false;
                            let mut has_fallthrough_attr = false;
                            let mut next_case_start = None;
                            for next in items.iter().skip(idx + 1) {
                                match next {
                                    BlockItem::Stmt(
                                        Stmt::Case { span: cs, .. } | Stmt::Default(_, cs),
                                    ) => {
                                        next_is_case = true;
                                        next_case_start = Some(cs.start);
                                        break;
                                    }
                                    BlockItem::Stmt(s) => {
                                        arm_stmts.push(s);
                                    }
                                    _ => {}
                                }
                            }
                            if let Some(last) = arm_stmts.last() {
                                if let Stmt::Expr(None, _) = last {
                                    // Empty statement (e.g. `[[fallthrough]];`)
                                    has_fallthrough_attr = true;
                                } else if let (Some(src), Some(next_start)) =
                                    (&self.config.source_text, next_case_start)
                                {
                                    let last_end = Self::stmt_span(last).end;
                                    if last_end <= next_start && next_start <= src.len() {
                                        let gap = &src[last_end..next_start];
                                        if gap.to_ascii_lowercase().contains("fallthrough")
                                            || gap.to_ascii_lowercase().contains("fall through")
                                        {
                                            has_fallthrough_attr = true;
                                        }
                                    }
                                }
                            }
                            let ends_transfer = arm_stmts.iter().any(|s| {
                                self.stmt_definitely_exits(s)
                                    || matches!(
                                        s,
                                        Stmt::Break(_) | Stmt::Continue(_) | Stmt::Goto(..)
                                    )
                            });
                            if next_is_case && !ends_transfer && !has_fallthrough_attr {
                                if let Some(last) = arm_stmts.last() {
                                    self.emit_warning(
                                        "W-C11-SWITCH-FALLTHROUGH",
                                        "implicit fallthrough between switch cases",
                                        Self::stmt_span(last).clone(),
                                        "add `break;`, `return;`, or `[[fallthrough]];`",
                                    );
                                }
                            }
                        }
                    }
                    if !has_default {
                        self.emit_warning(
                            "W-C11-SWITCH-DEFAULT",
                            "switch statement has no `default:` label",
                            span.clone(),
                            "add a `default:` branch to handle unexpected values",
                        );
                    }
                }
                let has_default_any = has_default || switch_has_default(body);
                let before_switch = self.initialized_locals.clone();
                let before_null = self.null_ptr_locals.clone();
                let mut assigned = BTreeSet::new();
                self.collect_assigned_syms_in_stmt(body, &mut assigned);
                for s in &assigned {
                    self.const_locals.remove(s);
                }
                self.active_label_edges = None;
                self.switch_depth += 1;
                self.break_stack.push(BreakTarget::Switch {
                    entry: before_switch.clone(),
                    breaks: None,
                });
                self.check_stmt(body, true);
                let break_inits = match self.break_stack.pop() {
                    Some(BreakTarget::Switch { breaks, .. }) => breaks,
                    _ => None,
                };
                self.switch_depth -= 1;
                let body_ended_terminated = self.stmt_ends_terminated(body);
                if !has_default_any {
                    self.initialized_locals = before_switch;
                } else if body_ended_terminated {
                    self.initialized_locals = break_inits.unwrap_or(before_switch);
                } else if let Some(bi) = break_inits {
                    self.initialized_locals =
                        self.initialized_locals.intersection(&bi).copied().collect();
                }
                for s in &assigned {
                    self.const_locals.remove(s);
                }
                self.active_label_edges = None;
                self.null_ptr_locals = before_null;
                for s in &assigned {
                    self.null_ptr_locals.remove(s);
                }
            }
            Stmt::While { cond, body, .. } => {
                let mut loop_assigned = BTreeSet::new();
                self.collect_assigned_syms_in_stmt(body, &mut loop_assigned);
                self.collect_assigned_syms_in_expr(cond, &mut loop_assigned);
                for s in &loop_assigned {
                    self.null_ptr_locals.remove(s);
                    self.const_locals.remove(s);
                }
                self.active_label_edges = None;
                let mut pure_writes = BTreeSet::new();
                let mut shadowed = Vec::new();
                self.collect_pure_written_syms_in_expr(cond, &mut shadowed, &mut pure_writes, 0);
                if self.eval_const_bool(cond) != Some(false) || stmt_has_label(body) {
                    self.collect_pure_written_syms_in_stmt(
                        body,
                        &mut shadowed,
                        &mut pure_writes,
                        0,
                    );
                }
                let cond_via_goto = self.fn_has_goto && stmt_has_label(body);
                if cond_via_goto {
                    self.break_stack.push(BreakTarget::Loop {
                        breaks: None,
                        continues: None,
                        pure_writes: std::mem::take(&mut pure_writes),
                    });
                }
                let _ = self.check_expr_decayed(cond);
                let before_init = self.initialized_locals.clone();
                let before_null = self.null_ptr_locals.clone();
                let mut body_non_null = BTreeSet::new();
                self.non_null_syms_for_branch(cond, true, &mut body_non_null);
                for s in &body_non_null {
                    self.null_ptr_locals.remove(s);
                }
                // `while (1)` / `while (true)` is intentionally exempt from W-CONST-CONDITION.
                self.loop_depth += 1;
                if !cond_via_goto {
                    self.break_stack.push(BreakTarget::Loop {
                        breaks: None,
                        continues: None,
                        pure_writes,
                    });
                }
                self.check_stmt(body, true);
                let break_inits = match self.break_stack.pop() {
                    Some(BreakTarget::Loop { breaks, .. }) => breaks,
                    _ => None,
                };
                self.loop_depth -= 1;
                if self.eval_const_bool(cond) == Some(true) {
                    self.initialized_locals = break_inits.unwrap_or(before_init);
                }
                for s in &loop_assigned {
                    self.const_locals.remove(s);
                }
                self.active_label_edges = None;
                self.null_ptr_locals = before_null;
            }
            Stmt::DoWhile { body, cond, .. } => {
                let mut loop_assigned = BTreeSet::new();
                self.collect_assigned_syms_in_stmt(body, &mut loop_assigned);
                self.collect_assigned_syms_in_expr(cond, &mut loop_assigned);
                for s in &loop_assigned {
                    self.null_ptr_locals.remove(s);
                    self.const_locals.remove(s);
                }
                self.active_label_edges = None;
                let before_null = self.null_ptr_locals.clone();
                let mut pure_writes = BTreeSet::new();
                let mut shadowed = Vec::new();
                self.collect_pure_written_syms_in_stmt(body, &mut shadowed, &mut pure_writes, 0);
                self.collect_pure_written_syms_in_expr(cond, &mut shadowed, &mut pure_writes, 0);
                self.loop_depth += 1;
                self.break_stack.push(BreakTarget::Loop {
                    breaks: None,
                    continues: None,
                    pure_writes,
                });
                self.check_stmt(body, true);
                let _ = self.break_stack.pop();
                self.loop_depth -= 1;
                let _ = self.check_expr_decayed(cond);
                for s in &loop_assigned {
                    self.const_locals.remove(s);
                }
                self.active_label_edges = None;
                self.null_ptr_locals = before_null;
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
                ..
            } => {
                self.sym_scopes.push();
                self.tag_scopes.push();
                if let Some(init_node) = init {
                    match init_node.as_ref() {
                        ForInit::Decl(d) => self.check_declaration(d, false),
                        ForInit::Expr(e) => {
                            let _ = self.check_expr_raw(e);
                        }
                    }
                }
                let mut loop_assigned = BTreeSet::new();
                if let Some(c) = cond {
                    self.collect_assigned_syms_in_expr(c, &mut loop_assigned);
                }
                if let Some(s) = step {
                    self.collect_assigned_syms_in_expr(s, &mut loop_assigned);
                }
                self.collect_assigned_syms_in_stmt(body, &mut loop_assigned);
                for s in &loop_assigned {
                    self.null_ptr_locals.remove(s);
                    self.const_locals.remove(s);
                }
                self.active_label_edges = None;
                let before_null = self.null_ptr_locals.clone();
                let mut pure_writes = BTreeSet::new();
                let mut shadowed = Vec::new();
                if let Some(c) = cond {
                    self.collect_pure_written_syms_in_expr(c, &mut shadowed, &mut pure_writes, 0);
                }
                let cond_false = cond
                    .as_ref()
                    .is_some_and(|c| self.eval_const_bool(c) == Some(false));
                if !cond_false || stmt_has_label(body) {
                    self.collect_pure_written_syms_in_stmt(
                        body,
                        &mut shadowed,
                        &mut pure_writes,
                        0,
                    );
                    if let Some(s) = step {
                        self.collect_pure_written_syms_in_expr(
                            s,
                            &mut shadowed,
                            &mut pure_writes,
                            0,
                        );
                    }
                }
                let cond_via_goto = self.fn_has_goto && stmt_has_label(body);
                if cond_via_goto {
                    self.break_stack.push(BreakTarget::Loop {
                        breaks: None,
                        continues: None,
                        pure_writes: std::mem::take(&mut pure_writes),
                    });
                }
                if let Some(c) = cond {
                    let _ = self.check_expr_decayed(c);
                    let mut body_non_null = BTreeSet::new();
                    self.non_null_syms_for_branch(c, true, &mut body_non_null);
                    for s in &body_non_null {
                        self.null_ptr_locals.remove(s);
                    }
                }
                let after_cond_init = self.initialized_locals.clone();
                self.loop_depth += 1;
                if !cond_via_goto {
                    self.break_stack.push(BreakTarget::Loop {
                        breaks: None,
                        continues: None,
                        pure_writes,
                    });
                }
                self.check_stmt(body, true);
                let (break_inits, continue_inits) = match self.break_stack.pop() {
                    Some(BreakTarget::Loop {
                        breaks, continues, ..
                    }) => (breaks, continues),
                    _ => (None, None),
                };
                self.loop_depth -= 1;
                let body_ended_terminated = self.stmt_ends_terminated(body);
                if body_ended_terminated {
                    self.initialized_locals =
                        continue_inits.unwrap_or_else(|| after_cond_init.clone());
                } else if let Some(ci) = continue_inits {
                    self.initialized_locals =
                        self.initialized_locals.intersection(&ci).copied().collect();
                }
                if let Some(s) = step {
                    let _ = self.check_expr_raw(s);
                }
                if cond.is_none()
                    || cond
                        .as_ref()
                        .is_some_and(|c| self.eval_const_bool(c) == Some(true))
                {
                    self.initialized_locals = break_inits.unwrap_or(after_cond_init);
                } else {
                    self.initialized_locals = after_cond_init;
                }
                for s in &loop_assigned {
                    self.const_locals.remove(s);
                }
                self.active_label_edges = None;
                self.null_ptr_locals = before_null;
                self.tag_scopes.pop();
                self.sym_scopes.pop();
            }
            Stmt::Return(opt, span) => {
                let ret_ty = self.current_ret_type.unwrap_or(CTypeArena::VOID);
                let ret_is_void = matches!(self.types.get(ret_ty).kind, CTypeKind::Void);
                match opt {
                    None => {
                        if !ret_is_void && !matches!(self.types.get(ret_ty).kind, CTypeKind::Error)
                        {
                            self.emit_type_error(
                                "non-void function must return a value",
                                span.clone(),
                                "return an expression matching the function's return type",
                            );
                        }
                    }
                    Some(e) => {
                        let et = self.check_expr_decayed(e);
                        if ret_is_void {
                            let et_is_void = matches!(self.types.get(et).kind, CTypeKind::Void);
                            if !matches!(self.types.get(et).kind, CTypeKind::Error)
                                && !(self.config.standard.is_gnu() && et_is_void)
                            {
                                self.emit_type_error(
                                    "void function must not return a value",
                                    span.clone(),
                                    "use bare `return;` instead",
                                );
                            }
                        } else {
                            let _ = self.check_assignable(ret_ty, et, e, &e.span);
                            if self.types.is_ptr(ret_ty) {
                                let mut inner = e;
                                while let ExprKind::Paren(p) = &inner.kind {
                                    inner = p;
                                }
                                if let ExprKind::Unary(UnaryOp::AddrOf, target) = &inner.kind {
                                    if let ExprKind::Ident(name) = &target.kind {
                                        if let Some(&sym_id) = self.sym_scopes.lookup(name) {
                                            let sym = &self.symbols[sym_id.0 as usize];
                                            if !sym.is_file_scope
                                                && sym.kind == SymbolKind::Var
                                                && !matches!(
                                                    sym.storage,
                                                    SymbolStorage::Static | SymbolStorage::Extern
                                                )
                                            {
                                                self.diags.push_boxed(type_error(
                                                    "E-CHECK-ESCAPING-LOCAL",
                                                    format!(
                                                        "returning address of local variable `{name}`"
                                                    ),
                                                    e.span.clone(),
                                                    "return by value, allocate dynamically, or make the variable `static`",
                                                ));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Stmt::GotoExpr(e, _) => {
                let _ = self.check_expr_decayed(e);
            }
            Stmt::Label(name, _, inner, _) => {
                self.seen_label_in_fn = true;
                let key = self.resolve_label_key(name);
                let after_term = self.entering_after_terminated;
                if let Some(mut edges) = self.label_goto_edges.get(&key).cloned() {
                    if !after_term {
                        edges.push((self.initialized_locals.clone(), BTreeMap::new()));
                    }
                    for (_, consts) in &mut edges {
                        for s in &self.addr_taken_locals {
                            consts.remove(s);
                        }
                    }
                    self.initialized_locals = Self::intersect_edge_inits(&edges);
                    self.active_label_edges = Some(edges);
                } else {
                    self.active_label_edges = None;
                }
                // Clear single-pass const facts at labels because a later backward goto may mutate locals.
                self.const_locals.clear();
                self.entering_after_terminated = false;
                self.null_ptr_locals.clear();
                self.check_stmt(inner, true);
            }
            Stmt::Case {
                low, high, stmt, ..
            } => {
                let _ = self.eval_const_expr(low);
                if let Some(h) = high {
                    let _ = self.eval_const_expr(h);
                }
                if let Some(BreakTarget::Switch { entry, .. }) = self
                    .break_stack
                    .iter()
                    .rev()
                    .find(|t| matches!(t, BreakTarget::Switch { .. }))
                {
                    if self.entering_after_terminated {
                        self.initialized_locals = entry.clone();
                    } else {
                        self.initialized_locals = self
                            .initialized_locals
                            .intersection(entry)
                            .copied()
                            .collect();
                    }
                }
                self.const_locals.clear();
                self.active_label_edges = None;
                if !matches!(stmt.as_ref(), Stmt::Case { .. } | Stmt::Default(..)) {
                    self.entering_after_terminated = false;
                }
                self.null_ptr_locals.clear();
                self.check_stmt(stmt, true);
            }
            Stmt::Default(inner, _) => {
                if let Some(BreakTarget::Switch { entry, .. }) = self
                    .break_stack
                    .iter()
                    .rev()
                    .find(|t| matches!(t, BreakTarget::Switch { .. }))
                {
                    if self.entering_after_terminated {
                        self.initialized_locals = entry.clone();
                    } else {
                        self.initialized_locals = self
                            .initialized_locals
                            .intersection(entry)
                            .copied()
                            .collect();
                    }
                }
                self.const_locals.clear();
                self.active_label_edges = None;
                if !matches!(inner.as_ref(), Stmt::Case { .. } | Stmt::Default(..)) {
                    self.entering_after_terminated = false;
                }
                self.null_ptr_locals.clear();
                self.check_stmt(inner, true);
            }
            Stmt::Asm(asm) => self.check_asm_stmt(asm),
            Stmt::Break(span) => {
                if self.loop_depth == 0 && self.switch_depth == 0 {
                    self.emit_type_error(
                        "`break` statement not within loop or switch",
                        span.clone(),
                        "move `break` inside a loop or switch statement",
                    );
                } else if let Some(target) = self.break_stack.last_mut() {
                    let breaks = match target {
                        BreakTarget::Loop { breaks, .. } | BreakTarget::Switch { breaks, .. } => {
                            breaks
                        }
                    };
                    match breaks {
                        None => *breaks = Some(self.initialized_locals.clone()),
                        Some(existing) => {
                            *existing = existing
                                .intersection(&self.initialized_locals)
                                .copied()
                                .collect();
                        }
                    }
                }
            }
            Stmt::Continue(span) => {
                if self.loop_depth == 0 {
                    self.emit_type_error(
                        "`continue` statement not within a loop",
                        span.clone(),
                        "move `continue` inside a loop statement",
                    );
                } else if let Some(BreakTarget::Loop { continues, .. }) = self
                    .break_stack
                    .iter_mut()
                    .rev()
                    .find(|t| matches!(t, BreakTarget::Loop { .. }))
                {
                    match continues {
                        None => *continues = Some(self.initialized_locals.clone()),
                        Some(existing) => {
                            *existing = existing
                                .intersection(&self.initialized_locals)
                                .copied()
                                .collect();
                        }
                    }
                }
            }
            Stmt::Goto(name, _) => {
                let key = self.resolve_label_key(name);
                self.label_goto_edges
                    .entry(key)
                    .or_default()
                    .push((self.initialized_locals.clone(), self.const_locals.clone()));
            }
            Stmt::Error(_) => {}
        }
    }

    pub(super) fn check_asm_stmt(&mut self, asm: &AsmStmt) {
        for op in &asm.inputs {
            let _ = self.check_expr_raw(&op.expr);
        }
        for op in &asm.outputs {
            let trimmed = op.constraint.trim_start();
            let is_write_only = trimmed.starts_with('=');
            if is_write_only {
                let mut target = &op.expr;
                while let ExprKind::Paren(inner) = &target.kind {
                    target = inner;
                }
                if let ExprKind::Ident(name) = &target.kind {
                    let ty = self.resolve_ident_mode(name, target, false);
                    let mut cur = &op.expr;
                    loop {
                        self.set_expr_type(cur, ty);
                        if let ExprKind::Paren(inner) = &cur.kind {
                            cur = inner;
                        } else {
                            break;
                        }
                    }
                    if self.unevaluated_depth == 0 {
                        if let Some(sym_id) =
                            self.expr_symbols.get(target.expr_id).copied().flatten()
                        {
                            self.initialized_locals.insert(sym_id);
                            self.written_locals.insert(sym_id);
                            self.null_ptr_locals.remove(&sym_id);
                            self.invalidate_const_local(sym_id);
                        }
                    }
                    continue;
                }
            }
            let _ = self.check_expr_raw(&op.expr);
            if self.unevaluated_depth == 0 {
                self.invalidate_const_expr_target(&op.expr);
                let mut inner = &op.expr;
                while let ExprKind::Paren(e) = &inner.kind {
                    inner = e;
                }
                if let ExprKind::Ident(name) = &inner.kind {
                    if let Some(&sym_id) = self.sym_scopes.lookup(name) {
                        self.null_ptr_locals.remove(&sym_id);
                    }
                }
            }
        }
    }

    pub(super) fn check_static_assert(&mut self, sa: &StaticAssert) {
        match self.eval_const_expr(&sa.cond) {
            None => {
                self.diags.push_boxed(bind_error(
                    "E-C-CONST",
                    "static assertion expression is not an integer constant expression",
                    sa.cond.span.clone(),
                    "use a compile-time constant expression",
                ));
            }
            Some(val) if !val.is_nonzero() => {
                let msg = match &sa.message {
                    Some(s) => format!(
                        "static assertion failed: {}",
                        String::from_utf8_lossy(&s.bytes)
                    ),
                    None => "static assertion failed".to_owned(),
                };
                self.diags.push_boxed(type_error(
                    "E-C-STATIC-ASSERT",
                    msg,
                    sa.span.clone(),
                    "fix the failing compile-time condition",
                ));
            }
            Some(_) => {}
        }
    }
}

impl<'a> Sema<'a> {
    fn call_is_noreturn(&self, expr: &Expr) -> bool {
        let mut e = expr;
        while let ExprKind::Paren(inner) = &e.kind {
            e = inner;
        }
        let ExprKind::Call(callee, _) = &e.kind else {
            return false;
        };
        let mut c = callee.as_ref();
        while let ExprKind::Paren(inner) = &c.kind {
            c = inner;
        }
        if let Some(sym_id) = self.expr_symbols.get(c.expr_id).copied().flatten() {
            return self.symbols[sym_id.0 as usize].is_noreturn;
        }
        let is_builtin_noreturn = matches!(
            &c.kind,
            ExprKind::Ident(n)
                if matches!(
                    n.as_str(),
                    "__builtin_unreachable"
                        | "__builtin_trap"
                        | "__builtin_abort"
                        | "abort"
                        | "exit"
                        | "_Exit"
                )
        );
        if is_builtin_noreturn {
            return true;
        }
        if let ExprKind::Ident(n) = &c.kind {
            if let Some(&sym_id) = self.sym_scopes.lookup(n) {
                return self.symbols[sym_id.0 as usize].is_noreturn;
            }
        }
        false
    }

    fn stmt_definitely_exits(&self, stmt: &Stmt) -> bool {
        match stmt {
            Stmt::Return(..) => true,
            Stmt::Expr(Some(e), _) => self.call_is_noreturn(e),
            Stmt::Compound(items, _) => items.iter().any(|item| match item {
                BlockItem::Stmt(s) => self.stmt_definitely_exits(s),
                _ => false,
            }),
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => match self.eval_const_bool(cond) {
                Some(true) => self.stmt_definitely_exits(then_branch),
                Some(false) => else_branch
                    .as_deref()
                    .is_some_and(|el| self.stmt_definitely_exits(el)),
                None => {
                    self.stmt_definitely_exits(then_branch)
                        && else_branch
                            .as_deref()
                            .is_some_and(|el| self.stmt_definitely_exits(el))
                }
            },
            Stmt::While { cond, body, .. } => {
                self.eval_const_bool(cond) == Some(true) && !stmt_has_break(body)
            }
            Stmt::DoWhile { body, cond, .. } => {
                !stmt_has_break(body)
                    && (self.eval_const_bool(cond) == Some(true)
                        || (!stmt_has_continue(body)
                            && !stmt_has_goto(body)
                            && self.stmt_definitely_exits(body)))
            }
            Stmt::For { cond, body, .. } => {
                !stmt_has_break(body)
                    && cond
                        .as_ref()
                        .is_none_or(|c| self.eval_const_bool(c) == Some(true))
            }
            Stmt::Label(_, _, inner, _)
            | Stmt::Case { stmt: inner, .. }
            | Stmt::Default(inner, _) => self.stmt_definitely_exits(inner),
            Stmt::Switch { body, .. } => {
                switch_has_default(body)
                    && !stmt_has_break(body)
                    && match body.as_ref() {
                        Stmt::Compound(items, _) => {
                            items.iter().rev().find_map(|item| match item {
                                BlockItem::Stmt(s) => Some(self.stmt_definitely_exits(s)),
                                _ => None,
                            })
                        }
                        other => Some(self.stmt_definitely_exits(other)),
                    }
                    .unwrap_or(false)
            }
            _ => false,
        }
    }

    fn stmt_exits_or_jumps(&self, stmt: &Stmt) -> bool {
        if self.stmt_definitely_exits(stmt) {
            return true;
        }
        match stmt {
            Stmt::Goto(..) | Stmt::GotoExpr(..) | Stmt::Break(_) | Stmt::Continue(_) => true,
            Stmt::Compound(items, _) => items.iter().any(|item| match item {
                BlockItem::Stmt(s) => self.stmt_exits_or_jumps(s),
                _ => false,
            }),
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => match self.eval_const_bool(cond) {
                Some(true) => self.stmt_exits_or_jumps(then_branch),
                Some(false) => else_branch
                    .as_deref()
                    .is_some_and(|el| self.stmt_exits_or_jumps(el)),
                None => {
                    self.stmt_exits_or_jumps(then_branch)
                        && else_branch
                            .as_deref()
                            .is_some_and(|el| self.stmt_exits_or_jumps(el))
                }
            },
            Stmt::DoWhile { body, .. } => {
                !stmt_has_break(body)
                    && !stmt_has_continue(body)
                    && !stmt_has_goto(body)
                    && self.stmt_exits_or_jumps(body)
            }
            Stmt::Label(_, _, inner, _)
            | Stmt::Case { stmt: inner, .. }
            | Stmt::Default(inner, _) => self.stmt_exits_or_jumps(inner),
            _ => false,
        }
    }

    fn stmt_ends_terminated(&self, stmt: &Stmt) -> bool {
        match stmt {
            Stmt::Compound(items, _) => items
                .iter()
                .rev()
                .find_map(|item| match item {
                    BlockItem::Stmt(s) => Some(self.stmt_ends_terminated(s)),
                    _ => None,
                })
                .unwrap_or(false),
            Stmt::Label(_, _, inner, _)
            | Stmt::Case { stmt: inner, .. }
            | Stmt::Default(inner, _) => self.stmt_ends_terminated(inner),
            other => {
                self.stmt_definitely_exits(other)
                    || matches!(other, Stmt::Break(_) | Stmt::Continue(_) | Stmt::Goto(..))
            }
        }
    }

    pub(super) fn prescan_fn_uninit_info(&mut self, body: &Stmt) {
        let mut scopes: ScopeStack<(u32, usize)> = ScopeStack::new();
        scopes.push();
        let mut pure_written = BTreeSet::new();
        let mut has_goto = false;
        self.prescan_uninit_stmt(body, &mut scopes, &mut pure_written, &mut has_goto, 0);
        self.fn_pure_written_decls = pure_written;
        self.fn_has_goto = has_goto;
        let (reachable, has_addr_label) = self.compute_reachable_labels(body);
        self.reachable_labels = reachable;
        self.fn_has_addr_label = has_addr_label;
    }

    fn compute_reachable_labels(&self, body: &Stmt) -> (BTreeSet<String>, bool) {
        let mut labels = BTreeSet::new();
        let mut has_addr_label = false;
        loop {
            let prev_len = labels.len();
            let prev_addr = has_addr_label;
            let mut active = true;
            self.walk_reachability_stmt(
                body,
                &mut active,
                false,
                &mut labels,
                &mut has_addr_label,
                0,
            );
            if labels.len() == prev_len && has_addr_label == prev_addr {
                break;
            }
        }
        (labels, has_addr_label)
    }

    fn walk_reachability_stmt(
        &self,
        stmt: &Stmt,
        active: &mut bool,
        in_live_switch: bool,
        labels: &mut BTreeSet<String>,
        has_addr_label: &mut bool,
        depth: usize,
    ) {
        if depth > MAX_SEMA_DEPTH {
            return;
        }
        let next = depth + 1;
        match stmt {
            Stmt::Compound(items, _) => {
                for item in items {
                    match item {
                        BlockItem::Decl(d) => {
                            if *active {
                                self.walk_reachability_decl(d, labels, has_addr_label, next);
                            }
                        }
                        BlockItem::Stmt(s) => {
                            self.walk_reachability_stmt(
                                s,
                                active,
                                in_live_switch,
                                labels,
                                has_addr_label,
                                next,
                            );
                        }
                        BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => {}
                    }
                }
            }
            Stmt::Decl(d) => {
                if *active {
                    self.walk_reachability_decl(d, labels, has_addr_label, next);
                }
            }
            Stmt::Expr(Some(e), _) => {
                if *active {
                    self.walk_reachability_expr(e, labels, has_addr_label, next);
                    if self.call_is_noreturn(e) {
                        *active = false;
                    }
                }
            }
            Stmt::Return(opt, _) => {
                if *active {
                    if let Some(e) = opt {
                        self.walk_reachability_expr(e, labels, has_addr_label, next);
                    }
                    *active = false;
                }
            }
            Stmt::Break(_) | Stmt::Continue(_) => {
                *active = false;
            }
            Stmt::Goto(lbl, _) => {
                if *active {
                    labels.insert(lbl.clone());
                    *active = false;
                }
            }
            Stmt::GotoExpr(e, _) => {
                if *active {
                    self.walk_reachability_expr(e, labels, has_addr_label, next);
                    *has_addr_label = true;
                    *active = false;
                }
            }
            Stmt::Asm(asm) => {
                if *active {
                    for op in asm.outputs.iter().chain(asm.inputs.iter()) {
                        self.walk_reachability_expr(&op.expr, labels, has_addr_label, next);
                    }
                    if asm.is_goto {
                        for lbl in &asm.goto_labels {
                            labels.insert(lbl.clone());
                        }
                    }
                }
            }
            Stmt::Label(name, _, inner, _) => {
                if *active || *has_addr_label || labels.contains(name) {
                    *active = true;
                }
                self.walk_reachability_stmt(
                    inner,
                    active,
                    in_live_switch,
                    labels,
                    has_addr_label,
                    next,
                );
            }
            Stmt::Case { stmt: inner, .. } | Stmt::Default(inner, _) => {
                if in_live_switch {
                    *active = true;
                }
                self.walk_reachability_stmt(
                    inner,
                    active,
                    in_live_switch,
                    labels,
                    has_addr_label,
                    next,
                );
            }
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                if *active {
                    self.walk_reachability_expr(cond, labels, has_addr_label, next);
                }
                let mut then_active = *active;
                let mut else_active = *active;
                match self.eval_const_bool(cond) {
                    Some(true) => else_active = false,
                    Some(false) => then_active = false,
                    None => {}
                }
                self.walk_reachability_stmt(
                    then_branch,
                    &mut then_active,
                    in_live_switch,
                    labels,
                    has_addr_label,
                    next,
                );
                if let Some(el) = else_branch {
                    self.walk_reachability_stmt(
                        el,
                        &mut else_active,
                        in_live_switch,
                        labels,
                        has_addr_label,
                        next,
                    );
                }
                *active = then_active || else_active;
            }
            Stmt::Switch { cond, body, .. } => {
                let switch_live = *active;
                if switch_live {
                    self.walk_reachability_expr(cond, labels, has_addr_label, next);
                }
                let mut body_active = switch_live;
                self.walk_reachability_stmt(
                    body,
                    &mut body_active,
                    switch_live,
                    labels,
                    has_addr_label,
                    next,
                );
                *active = switch_live
                    && (!switch_has_default(body) || body_active || stmt_has_break(body));
            }
            Stmt::While { cond, body, .. } => {
                if *active {
                    self.walk_reachability_expr(cond, labels, has_addr_label, next);
                }
                let cv = self.eval_const_bool(cond);
                let mut body_active = *active && cv != Some(false);
                self.walk_reachability_stmt(
                    body,
                    &mut body_active,
                    in_live_switch,
                    labels,
                    has_addr_label,
                    next,
                );
                if cv == Some(true) && !stmt_has_break(body) {
                    *active = false;
                }
            }
            Stmt::DoWhile { body, cond, .. } => {
                let entered = *active;
                self.walk_reachability_stmt(
                    body,
                    active,
                    in_live_switch,
                    labels,
                    has_addr_label,
                    next,
                );
                let cond_active = *active || (entered && stmt_has_continue(body));
                if cond_active {
                    self.walk_reachability_expr(cond, labels, has_addr_label, next);
                }
                let cv = self.eval_const_bool(cond);
                if cv == Some(true) && !stmt_has_break(body) {
                    *active = false;
                } else if entered && stmt_has_break(body) {
                    *active = true;
                }
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
                ..
            } => {
                if *active {
                    if let Some(fi) = init {
                        match &**fi {
                            ForInit::Decl(d) => {
                                self.walk_reachability_decl(d, labels, has_addr_label, next);
                            }
                            ForInit::Expr(e) => {
                                self.walk_reachability_expr(e, labels, has_addr_label, next);
                            }
                        }
                    }
                    if let Some(c) = cond {
                        self.walk_reachability_expr(c, labels, has_addr_label, next);
                    }
                }
                let cv = cond.as_ref().and_then(|c| self.eval_const_bool(c));
                let entered_body = *active && cv != Some(false);
                let mut body_active = entered_body;
                self.walk_reachability_stmt(
                    body,
                    &mut body_active,
                    in_live_switch,
                    labels,
                    has_addr_label,
                    next,
                );
                if let Some(st) = step
                    && (body_active || (entered_body && stmt_has_continue(body)))
                {
                    self.walk_reachability_expr(st, labels, has_addr_label, next);
                }
                if cond.as_ref().is_none_or(|_| cv == Some(true)) && !stmt_has_break(body) {
                    *active = false;
                }
            }
            Stmt::Expr(None, _) | Stmt::Error(_) => {}
        }
    }

    fn walk_reachability_decl(
        &self,
        decl: &Declaration,
        labels: &mut BTreeSet<String>,
        has_addr_label: &mut bool,
        depth: usize,
    ) {
        if depth > MAX_SEMA_DEPTH {
            return;
        }
        for id_decl in &decl.declarators {
            if let Some(init) = &id_decl.init {
                self.walk_reachability_init(init, labels, has_addr_label, depth + 1);
            }
        }
    }

    fn walk_reachability_init(
        &self,
        init: &Initializer,
        labels: &mut BTreeSet<String>,
        has_addr_label: &mut bool,
        depth: usize,
    ) {
        if depth > MAX_SEMA_DEPTH {
            return;
        }
        match init {
            Initializer::Expr(e) => {
                self.walk_reachability_expr(e, labels, has_addr_label, depth + 1)
            }
            Initializer::List(items, _) => {
                for item in items {
                    self.walk_reachability_init(&item.init, labels, has_addr_label, depth + 1);
                }
            }
        }
    }

    fn walk_reachability_expr(
        &self,
        expr: &Expr,
        labels: &mut BTreeSet<String>,
        has_addr_label: &mut bool,
        depth: usize,
    ) {
        if depth > MAX_SEMA_DEPTH {
            return;
        }
        let next = depth + 1;
        match &expr.kind {
            ExprKind::LabelAddr(lbl) => {
                *has_addr_label = true;
                labels.insert(lbl.clone());
            }
            ExprKind::Paren(e)
            | ExprKind::Unary(_, e)
            | ExprKind::PostInc(e)
            | ExprKind::PostDec(e)
            | ExprKind::Cast(_, e)
            | ExprKind::Member(e, _)
            | ExprKind::PtrMember(e, _)
            | ExprKind::VaArg(e, _) => {
                self.walk_reachability_expr(e, labels, has_addr_label, next);
            }
            ExprKind::Binary(_, l, r)
            | ExprKind::Assign(_, l, r)
            | ExprKind::Comma(l, r)
            | ExprKind::Index(l, r) => {
                self.walk_reachability_expr(l, labels, has_addr_label, next);
                self.walk_reachability_expr(r, labels, has_addr_label, next);
            }
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                self.walk_reachability_expr(cond, labels, has_addr_label, next);
                let cv = self.eval_const_bool(cond);
                if cv != Some(false)
                    && let Some(t) = then_expr
                {
                    self.walk_reachability_expr(t, labels, has_addr_label, next);
                }
                if cv != Some(true) {
                    self.walk_reachability_expr(else_expr, labels, has_addr_label, next);
                }
            }
            ExprKind::ChooseExpr(cond, t, e) => match self.eval_const_bool(cond) {
                Some(true) => self.walk_reachability_expr(t, labels, has_addr_label, next),
                Some(false) => self.walk_reachability_expr(e, labels, has_addr_label, next),
                None => {
                    self.walk_reachability_expr(t, labels, has_addr_label, next);
                    self.walk_reachability_expr(e, labels, has_addr_label, next);
                }
            },
            ExprKind::CompoundLiteral(_, init) => {
                self.walk_reachability_init(init, labels, has_addr_label, next);
            }
            ExprKind::Call(callee, args) => {
                self.walk_reachability_expr(callee, labels, has_addr_label, next);
                for a in args {
                    self.walk_reachability_expr(a, labels, has_addr_label, next);
                }
            }
            ExprKind::Generic {
                controlling,
                assocs,
            } => {
                self.walk_reachability_expr(controlling, labels, has_addr_label, next);
                for a in assocs {
                    self.walk_reachability_expr(&a.expr, labels, has_addr_label, next);
                }
            }
            ExprKind::StmtExpr(items) => {
                let mut active = true;
                for item in items {
                    match item {
                        BlockItem::Decl(d) => {
                            if active {
                                self.walk_reachability_decl(d, labels, has_addr_label, next);
                            }
                        }
                        BlockItem::Stmt(s) => {
                            self.walk_reachability_stmt(
                                s,
                                &mut active,
                                false,
                                labels,
                                has_addr_label,
                                next,
                            );
                        }
                        BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => {}
                    }
                }
            }
            ExprKind::Ident(_)
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Char(_)
            | ExprKind::Str(_)
            | ExprKind::Bool(_)
            | ExprKind::Nullptr
            | ExprKind::SizeofExpr(_)
            | ExprKind::SizeofType(_)
            | ExprKind::AlignofExpr(_)
            | ExprKind::AlignofType(_)
            | ExprKind::TypesCompatibleP(..)
            | ExprKind::Error => {}
            ExprKind::Offsetof(_, steps) => {
                for step in steps {
                    if let OffsetofStep::Index(e) = step {
                        self.walk_reachability_expr(e, labels, has_addr_label, next);
                    }
                }
            }
        }
    }

    fn collect_pure_written_syms_in_stmt(
        &self,
        stmt: &Stmt,
        shadowed: &mut Vec<BTreeSet<String>>,
        out: &mut BTreeSet<SymbolId>,
        depth: usize,
    ) {
        if depth > MAX_SEMA_DEPTH {
            return;
        }
        let next = depth + 1;
        match stmt {
            Stmt::Compound(items, _) => {
                shadowed.push(BTreeSet::new());
                let mut dead = false;
                for item in items {
                    match item {
                        BlockItem::Decl(d) => {
                            if !dead {
                                self.collect_pure_written_syms_in_decl(d, shadowed, out, next);
                            } else {
                                self.record_shadowed_decl(d, shadowed);
                            }
                        }
                        BlockItem::Stmt(s) => {
                            if dead {
                                if stmt_has_label_or_case(s) {
                                    dead = false;
                                } else {
                                    continue;
                                }
                            }
                            self.collect_pure_written_syms_in_stmt(s, shadowed, out, next);
                            if self.stmt_ends_terminated(s) {
                                dead = true;
                            }
                        }
                        BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => {}
                    }
                }
                shadowed.pop();
            }
            Stmt::Decl(d) => self.collect_pure_written_syms_in_decl(d, shadowed, out, next),
            Stmt::Expr(Some(e), _) | Stmt::Return(Some(e), _) | Stmt::GotoExpr(e, _) => {
                self.collect_pure_written_syms_in_expr(e, shadowed, out, next);
            }
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                self.collect_pure_written_syms_in_expr(cond, shadowed, out, next);
                match self.eval_const_bool(cond) {
                    Some(true) => {
                        self.collect_pure_written_syms_in_stmt(then_branch, shadowed, out, next);
                        if let Some(el) = else_branch
                            && stmt_has_label_or_case(el)
                        {
                            self.collect_pure_written_syms_in_stmt(el, shadowed, out, next);
                        }
                    }
                    Some(false) => {
                        if stmt_has_label_or_case(then_branch) {
                            self.collect_pure_written_syms_in_stmt(
                                then_branch,
                                shadowed,
                                out,
                                next,
                            );
                        }
                        if let Some(el) = else_branch {
                            self.collect_pure_written_syms_in_stmt(el, shadowed, out, next);
                        }
                    }
                    None => {
                        self.collect_pure_written_syms_in_stmt(then_branch, shadowed, out, next);
                        if let Some(el) = else_branch {
                            self.collect_pure_written_syms_in_stmt(el, shadowed, out, next);
                        }
                    }
                }
            }
            Stmt::Switch { cond, body, .. } => {
                self.collect_pure_written_syms_in_expr(cond, shadowed, out, next);
                self.collect_pure_written_syms_in_stmt(body, shadowed, out, next);
            }
            Stmt::While { cond, body, .. } => {
                self.collect_pure_written_syms_in_expr(cond, shadowed, out, next);
                if self.eval_const_bool(cond) != Some(false) || stmt_has_label_or_case(body) {
                    self.collect_pure_written_syms_in_stmt(body, shadowed, out, next);
                }
            }
            Stmt::DoWhile { body, cond, .. } => {
                self.collect_pure_written_syms_in_stmt(body, shadowed, out, next);
                self.collect_pure_written_syms_in_expr(cond, shadowed, out, next);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
                ..
            } => {
                shadowed.push(BTreeSet::new());
                if let Some(fi) = init {
                    match &**fi {
                        ForInit::Decl(d) => {
                            self.collect_pure_written_syms_in_decl(d, shadowed, out, next);
                        }
                        ForInit::Expr(e) => {
                            self.collect_pure_written_syms_in_expr(e, shadowed, out, next);
                        }
                    }
                }
                if let Some(c) = cond {
                    self.collect_pure_written_syms_in_expr(c, shadowed, out, next);
                }
                let cond_false = cond
                    .as_ref()
                    .is_some_and(|c| self.eval_const_bool(c) == Some(false));
                if !cond_false || stmt_has_label_or_case(body) {
                    self.collect_pure_written_syms_in_stmt(body, shadowed, out, next);
                    if let Some(st) = step {
                        self.collect_pure_written_syms_in_expr(st, shadowed, out, next);
                    }
                }
                shadowed.pop();
            }
            Stmt::Label(_, _, inner, _)
            | Stmt::Case { stmt: inner, .. }
            | Stmt::Default(inner, _) => {
                self.collect_pure_written_syms_in_stmt(inner, shadowed, out, next);
            }
            Stmt::Asm(asm) => {
                for op in &asm.outputs {
                    if op.constraint.trim_start().starts_with('=') {
                        self.record_pure_write_ident(&op.expr, shadowed, out);
                    }
                    self.collect_pure_written_syms_in_expr(&op.expr, shadowed, out, next);
                }
                for op in &asm.inputs {
                    self.collect_pure_written_syms_in_expr(&op.expr, shadowed, out, next);
                }
            }
            _ => {}
        }
    }

    fn record_shadowed_decl(&self, decl: &Declaration, shadowed: &mut [BTreeSet<String>]) {
        let skip = decl
            .specs
            .storage
            .iter()
            .any(|sc| matches!(sc, StorageClass::Typedef | StorageClass::Extern));
        if skip {
            return;
        }
        if let Some(top) = shadowed.last_mut() {
            for id_decl in &decl.declarators {
                if let Some(name) = &id_decl.declarator.name {
                    top.insert(name.clone());
                }
            }
        }
    }

    fn collect_pure_written_syms_in_decl(
        &self,
        decl: &Declaration,
        shadowed: &mut Vec<BTreeSet<String>>,
        out: &mut BTreeSet<SymbolId>,
        depth: usize,
    ) {
        if depth > MAX_SEMA_DEPTH {
            return;
        }
        let skip = decl
            .specs
            .storage
            .iter()
            .any(|sc| matches!(sc, StorageClass::Typedef | StorageClass::Extern));
        for id_decl in &decl.declarators {
            if !skip
                && let Some(name) = &id_decl.declarator.name
                && let Some(top) = shadowed.last_mut()
            {
                top.insert(name.clone());
            }
            if let Some(init) = &id_decl.init {
                self.collect_pure_written_syms_in_init(init, shadowed, out, depth + 1);
            }
        }
    }

    fn collect_pure_written_syms_in_init(
        &self,
        init: &Initializer,
        shadowed: &mut Vec<BTreeSet<String>>,
        out: &mut BTreeSet<SymbolId>,
        depth: usize,
    ) {
        if depth > MAX_SEMA_DEPTH {
            return;
        }
        match init {
            Initializer::Expr(e) => {
                self.collect_pure_written_syms_in_expr(e, shadowed, out, depth + 1);
            }
            Initializer::List(items, _) => {
                for item in items {
                    self.collect_pure_written_syms_in_init(&item.init, shadowed, out, depth + 1);
                }
            }
        }
    }

    fn record_pure_write_ident(
        &self,
        expr: &Expr,
        shadowed: &[BTreeSet<String>],
        out: &mut BTreeSet<SymbolId>,
    ) {
        let mut inner = expr;
        while let ExprKind::Paren(e) = &inner.kind {
            inner = e;
        }
        if let ExprKind::Ident(name) = &inner.kind
            && !shadowed.iter().any(|s| s.contains(name))
            && let Some(&sid) = self.sym_scopes.lookup(name)
        {
            out.insert(sid);
        }
    }

    fn collect_pure_written_syms_in_expr(
        &self,
        expr: &Expr,
        shadowed: &mut Vec<BTreeSet<String>>,
        out: &mut BTreeSet<SymbolId>,
        depth: usize,
    ) {
        if depth > MAX_SEMA_DEPTH {
            return;
        }
        let next = depth + 1;
        match &expr.kind {
            ExprKind::SizeofExpr(_)
            | ExprKind::SizeofType(_)
            | ExprKind::AlignofExpr(_)
            | ExprKind::AlignofType(_)
            | ExprKind::TypesCompatibleP(_, _) => {}
            ExprKind::Assign(AssignOp::Assign, lhs, rhs) => {
                self.record_pure_write_ident(lhs, shadowed, out);
                self.collect_pure_written_syms_in_expr(lhs, shadowed, out, next);
                self.collect_pure_written_syms_in_expr(rhs, shadowed, out, next);
            }
            ExprKind::Unary(UnaryOp::AddrOf, sub) => {
                let mut inner = sub.as_ref();
                while let ExprKind::Paren(e) | ExprKind::Member(e, _) = &inner.kind {
                    inner = e;
                }
                self.record_pure_write_ident(inner, shadowed, out);
                self.collect_pure_written_syms_in_expr(sub, shadowed, out, next);
            }
            ExprKind::Assign(_, lhs, rhs)
            | ExprKind::Binary(_, lhs, rhs)
            | ExprKind::Comma(lhs, rhs)
            | ExprKind::Index(lhs, rhs) => {
                self.collect_pure_written_syms_in_expr(lhs, shadowed, out, next);
                self.collect_pure_written_syms_in_expr(rhs, shadowed, out, next);
            }
            ExprKind::Unary(_, sub)
            | ExprKind::PostInc(sub)
            | ExprKind::PostDec(sub)
            | ExprKind::Paren(sub)
            | ExprKind::Cast(_, sub)
            | ExprKind::Member(sub, _)
            | ExprKind::PtrMember(sub, _)
            | ExprKind::VaArg(sub, _) => {
                self.collect_pure_written_syms_in_expr(sub, shadowed, out, next);
            }
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                self.collect_pure_written_syms_in_expr(cond, shadowed, out, next);
                if let Some(t) = then_expr {
                    self.collect_pure_written_syms_in_expr(t, shadowed, out, next);
                }
                self.collect_pure_written_syms_in_expr(else_expr, shadowed, out, next);
            }
            ExprKind::Call(callee, args) => {
                self.collect_pure_written_syms_in_expr(callee, shadowed, out, next);
                for a in args {
                    self.collect_pure_written_syms_in_expr(a, shadowed, out, next);
                }
            }
            ExprKind::Generic { assocs, .. } => {
                for assoc in assocs {
                    self.collect_pure_written_syms_in_expr(&assoc.expr, shadowed, out, next);
                }
            }
            ExprKind::ChooseExpr(cond, a, b) => {
                self.collect_pure_written_syms_in_expr(cond, shadowed, out, next);
                self.collect_pure_written_syms_in_expr(a, shadowed, out, next);
                self.collect_pure_written_syms_in_expr(b, shadowed, out, next);
            }
            ExprKind::CompoundLiteral(_, init) => {
                self.collect_pure_written_syms_in_init(init, shadowed, out, next);
            }
            ExprKind::StmtExpr(items) => {
                shadowed.push(BTreeSet::new());
                for item in items {
                    match item {
                        BlockItem::Decl(d) => {
                            self.collect_pure_written_syms_in_decl(d, shadowed, out, next);
                        }
                        BlockItem::Stmt(s) => {
                            self.collect_pure_written_syms_in_stmt(s, shadowed, out, next);
                        }
                        BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => {}
                    }
                }
                shadowed.pop();
            }
            _ => {}
        }
    }

    fn prescan_uninit_decl(
        &self,
        decl: &Declaration,
        scopes: &mut ScopeStack<(u32, usize)>,
        out: &mut BTreeSet<(u32, usize)>,
        has_goto: &mut bool,
        depth: usize,
    ) {
        if depth > MAX_SEMA_DEPTH {
            return;
        }
        let skip_scope = decl
            .specs
            .storage
            .iter()
            .any(|sc| matches!(sc, StorageClass::Typedef | StorageClass::Extern));
        for (idx, id_decl) in decl.declarators.iter().enumerate() {
            if !skip_scope {
                if let Some(name) = &id_decl.declarator.name {
                    scopes.define(name.clone(), (decl.decl_id as u32, idx));
                }
            }
            if let Some(init) = &id_decl.init {
                self.prescan_uninit_init(init, scopes, out, has_goto, depth + 1);
            }
        }
    }

    fn prescan_uninit_init(
        &self,
        init: &Initializer,
        scopes: &mut ScopeStack<(u32, usize)>,
        out: &mut BTreeSet<(u32, usize)>,
        has_goto: &mut bool,
        depth: usize,
    ) {
        if depth > MAX_SEMA_DEPTH {
            return;
        }
        match init {
            Initializer::Expr(e) => self.prescan_uninit_expr(e, scopes, out, has_goto, depth + 1),
            Initializer::List(items, _) => {
                for item in items {
                    self.prescan_uninit_init(&item.init, scopes, out, has_goto, depth + 1);
                }
            }
        }
    }

    fn prescan_uninit_stmt(
        &self,
        stmt: &Stmt,
        scopes: &mut ScopeStack<(u32, usize)>,
        out: &mut BTreeSet<(u32, usize)>,
        has_goto: &mut bool,
        depth: usize,
    ) {
        if depth > MAX_SEMA_DEPTH {
            return;
        }
        let next = depth + 1;
        match stmt {
            Stmt::Compound(items, _) => {
                scopes.push();
                let mut dead = false;
                for item in items {
                    match item {
                        BlockItem::Decl(d) => {
                            if !dead {
                                self.prescan_uninit_decl(d, scopes, out, has_goto, next);
                            } else {
                                let skip_scope = d.specs.storage.iter().any(|sc| {
                                    matches!(sc, StorageClass::Typedef | StorageClass::Extern)
                                });
                                if !skip_scope {
                                    for (idx, id_decl) in d.declarators.iter().enumerate() {
                                        if let Some(name) = &id_decl.declarator.name {
                                            scopes.define(name.clone(), (d.decl_id as u32, idx));
                                        }
                                    }
                                }
                            }
                        }
                        BlockItem::Stmt(s) => {
                            if dead {
                                if stmt_has_label_or_case(s) {
                                    dead = false;
                                } else {
                                    continue;
                                }
                            }
                            self.prescan_uninit_stmt(s, scopes, out, has_goto, next);
                            if self.stmt_ends_terminated(s) {
                                dead = true;
                            }
                        }
                        BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => {}
                    }
                }
                scopes.pop();
            }
            Stmt::Decl(d) => self.prescan_uninit_decl(d, scopes, out, has_goto, next),
            Stmt::Expr(Some(e), _) | Stmt::Return(Some(e), _) => {
                self.prescan_uninit_expr(e, scopes, out, has_goto, next);
            }
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                self.prescan_uninit_expr(cond, scopes, out, has_goto, next);
                match self.eval_const_bool(cond) {
                    Some(true) => {
                        self.prescan_uninit_stmt(then_branch, scopes, out, has_goto, next);
                        if let Some(el) = else_branch
                            && stmt_has_label_or_case(el)
                        {
                            self.prescan_uninit_stmt(el, scopes, out, has_goto, next);
                        }
                    }
                    Some(false) => {
                        if stmt_has_label_or_case(then_branch) {
                            self.prescan_uninit_stmt(then_branch, scopes, out, has_goto, next);
                        }
                        if let Some(el) = else_branch {
                            self.prescan_uninit_stmt(el, scopes, out, has_goto, next);
                        }
                    }
                    None => {
                        self.prescan_uninit_stmt(then_branch, scopes, out, has_goto, next);
                        if let Some(el) = else_branch {
                            self.prescan_uninit_stmt(el, scopes, out, has_goto, next);
                        }
                    }
                }
            }
            Stmt::Switch { cond, body, .. } => {
                self.prescan_uninit_expr(cond, scopes, out, has_goto, next);
                self.prescan_uninit_stmt(body, scopes, out, has_goto, next);
            }
            Stmt::While { cond, body, .. } => {
                self.prescan_uninit_expr(cond, scopes, out, has_goto, next);
                if self.eval_const_bool(cond) != Some(false) || stmt_has_label_or_case(body) {
                    self.prescan_uninit_stmt(body, scopes, out, has_goto, next);
                }
            }
            Stmt::DoWhile { body, cond, .. } => {
                self.prescan_uninit_stmt(body, scopes, out, has_goto, next);
                self.prescan_uninit_expr(cond, scopes, out, has_goto, next);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
                ..
            } => {
                scopes.push();
                if let Some(fi) = init {
                    match &**fi {
                        ForInit::Decl(d) => {
                            self.prescan_uninit_decl(d, scopes, out, has_goto, next);
                        }
                        ForInit::Expr(e) => {
                            self.prescan_uninit_expr(e, scopes, out, has_goto, next);
                        }
                    }
                }
                if let Some(c) = cond {
                    self.prescan_uninit_expr(c, scopes, out, has_goto, next);
                }
                let cond_false = cond
                    .as_ref()
                    .is_some_and(|c| self.eval_const_bool(c) == Some(false));
                if !cond_false || stmt_has_label_or_case(body) {
                    if let Some(st) = step {
                        self.prescan_uninit_expr(st, scopes, out, has_goto, next);
                    }
                    self.prescan_uninit_stmt(body, scopes, out, has_goto, next);
                }
                scopes.pop();
            }
            Stmt::Label(_, _, inner, _) => {
                self.prescan_uninit_stmt(inner, scopes, out, has_goto, next);
            }
            Stmt::Goto(..) | Stmt::GotoExpr(..) => {
                *has_goto = true;
            }
            Stmt::Case { stmt: inner, .. } | Stmt::Default(inner, _) => {
                self.prescan_uninit_stmt(inner, scopes, out, has_goto, next);
            }
            Stmt::Asm(asm) => {
                if asm.is_goto {
                    *has_goto = true;
                }
                for op in &asm.outputs {
                    if op.constraint.trim_start().starts_with('=') {
                        let mut inner = &op.expr;
                        while let ExprKind::Paren(e) = &inner.kind {
                            inner = e;
                        }
                        if let ExprKind::Ident(name) = &inner.kind {
                            if let Some(&key) = scopes.lookup(name) {
                                out.insert(key);
                            }
                        }
                    }
                    self.prescan_uninit_expr(&op.expr, scopes, out, has_goto, next);
                }
                for op in &asm.inputs {
                    self.prescan_uninit_expr(&op.expr, scopes, out, has_goto, next);
                }
            }
            _ => {}
        }
    }

    fn prescan_uninit_expr(
        &self,
        expr: &Expr,
        scopes: &mut ScopeStack<(u32, usize)>,
        out: &mut BTreeSet<(u32, usize)>,
        has_goto: &mut bool,
        depth: usize,
    ) {
        if depth > MAX_SEMA_DEPTH {
            return;
        }
        let next = depth + 1;
        match &expr.kind {
            ExprKind::SizeofExpr(_)
            | ExprKind::SizeofType(_)
            | ExprKind::AlignofExpr(_)
            | ExprKind::AlignofType(_)
            | ExprKind::TypesCompatibleP(_, _) => {}
            ExprKind::Assign(AssignOp::Assign, lhs, rhs) => {
                let mut inner = lhs.as_ref();
                while let ExprKind::Paren(e) = &inner.kind {
                    inner = e;
                }
                if let ExprKind::Ident(name) = &inner.kind {
                    if let Some(&key) = scopes.lookup(name) {
                        out.insert(key);
                    }
                }
                self.prescan_uninit_expr(lhs, scopes, out, has_goto, next);
                self.prescan_uninit_expr(rhs, scopes, out, has_goto, next);
            }
            ExprKind::Assign(_, lhs, rhs)
            | ExprKind::Binary(_, lhs, rhs)
            | ExprKind::Comma(lhs, rhs)
            | ExprKind::Index(lhs, rhs) => {
                self.prescan_uninit_expr(lhs, scopes, out, has_goto, next);
                self.prescan_uninit_expr(rhs, scopes, out, has_goto, next);
            }
            ExprKind::Unary(UnaryOp::AddrOf, sub) => {
                let mut inner = sub.as_ref();
                while let ExprKind::Paren(e) | ExprKind::Member(e, _) = &inner.kind {
                    inner = e;
                }
                if let ExprKind::Ident(name) = &inner.kind {
                    if let Some(&key) = scopes.lookup(name) {
                        out.insert(key);
                    }
                }
                self.prescan_uninit_expr(sub, scopes, out, has_goto, next);
            }
            ExprKind::Unary(_, sub)
            | ExprKind::PostInc(sub)
            | ExprKind::PostDec(sub)
            | ExprKind::Paren(sub)
            | ExprKind::Cast(_, sub)
            | ExprKind::Member(sub, _)
            | ExprKind::PtrMember(sub, _)
            | ExprKind::VaArg(sub, _) => {
                self.prescan_uninit_expr(sub, scopes, out, has_goto, next);
            }
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                self.prescan_uninit_expr(cond, scopes, out, has_goto, next);
                if let Some(t) = then_expr {
                    self.prescan_uninit_expr(t, scopes, out, has_goto, next);
                }
                self.prescan_uninit_expr(else_expr, scopes, out, has_goto, next);
            }
            ExprKind::Call(callee, args) => {
                self.prescan_uninit_expr(callee, scopes, out, has_goto, next);
                for a in args {
                    self.prescan_uninit_expr(a, scopes, out, has_goto, next);
                }
            }
            ExprKind::Generic { assocs, .. } => {
                for assoc in assocs {
                    self.prescan_uninit_expr(&assoc.expr, scopes, out, has_goto, next);
                }
            }
            ExprKind::ChooseExpr(cond, a, b) => {
                self.prescan_uninit_expr(cond, scopes, out, has_goto, next);
                self.prescan_uninit_expr(a, scopes, out, has_goto, next);
                self.prescan_uninit_expr(b, scopes, out, has_goto, next);
            }
            ExprKind::CompoundLiteral(_, init) => {
                self.prescan_uninit_init(init, scopes, out, has_goto, next);
            }
            ExprKind::StmtExpr(items) => {
                scopes.push();
                for item in items {
                    match item {
                        BlockItem::Decl(d) => {
                            self.prescan_uninit_decl(d, scopes, out, has_goto, next);
                        }
                        BlockItem::Stmt(s) => {
                            self.prescan_uninit_stmt(s, scopes, out, has_goto, next);
                        }
                        BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => {}
                    }
                }
                scopes.pop();
            }
            _ => {}
        }
    }

    pub(super) fn can_reach_func_exit(&self, body: &Stmt) -> bool {
        struct CfgBuilder<'a, 'b> {
            sema: &'a Sema<'b>,
            adj: Vec<Vec<usize>>,
            labels: BTreeMap<String, usize>,
            block_scopes: BTreeMap<usize, BTreeMap<String, usize>>,
            local_scopes: Vec<BTreeMap<String, usize>>,
            all_labels: Vec<usize>,
        }
        impl CfgBuilder<'_, '_> {
            fn new_node(&mut self) -> usize {
                let id = self.adj.len();
                self.adj.push(Vec::new());
                id
            }

            fn edge(&mut self, from: usize, to: usize) {
                self.adj[from].push(to);
            }

            fn lookup_label(&self, name: &str) -> Option<usize> {
                for scope in self.local_scopes.iter().rev() {
                    if let Some(&id) = scope.get(name) {
                        return Some(id);
                    }
                }
                self.labels.get(name).copied()
            }

            fn collect_labels(&mut self, stmt: &Stmt, depth: usize) {
                if depth > MAX_SEMA_DEPTH {
                    return;
                }
                let next = depth + 1;
                match stmt {
                    Stmt::Label(name, _, inner, _) => {
                        if let Some(id) = self
                            .local_scopes
                            .iter()
                            .rev()
                            .find_map(|s| s.get(name).copied())
                        {
                            let _ = id;
                        } else if !self.labels.contains_key(name) {
                            let id = self.new_node();
                            self.labels.insert(name.clone(), id);
                            self.all_labels.push(id);
                        }
                        self.collect_labels(inner, next);
                    }
                    Stmt::Compound(items, _) => {
                        let mut scope = BTreeMap::new();
                        for item in items {
                            if let BlockItem::LocalLabels(names, _) = item {
                                for n in names {
                                    let id = self.new_node();
                                    self.all_labels.push(id);
                                    scope.insert(n.clone(), id);
                                }
                            }
                        }
                        let pushed = !scope.is_empty();
                        if pushed {
                            self.block_scopes
                                .insert(items.as_ptr() as usize, scope.clone());
                            self.local_scopes.push(scope);
                        }
                        for item in items {
                            if let BlockItem::Stmt(s) = item {
                                self.collect_labels(s, next);
                            }
                        }
                        if pushed {
                            self.local_scopes.pop();
                        }
                    }
                    Stmt::If {
                        then_branch,
                        else_branch,
                        ..
                    } => {
                        self.collect_labels(then_branch, next);
                        if let Some(el) = else_branch {
                            self.collect_labels(el, next);
                        }
                    }
                    Stmt::Switch { body, .. }
                    | Stmt::While { body, .. }
                    | Stmt::DoWhile { body, .. }
                    | Stmt::For { body, .. } => self.collect_labels(body, next),
                    Stmt::Case { stmt: inner, .. } | Stmt::Default(inner, _) => {
                        self.collect_labels(inner, next);
                    }
                    _ => {}
                }
            }

            fn build(
                &mut self,
                stmt: &Stmt,
                fall: usize,
                brk: Option<usize>,
                cont: Option<usize>,
                sw_cases: &mut Option<(Vec<usize>, bool)>,
                depth: usize,
            ) -> usize {
                let entry = self.new_node();
                if depth > MAX_SEMA_DEPTH {
                    self.edge(entry, fall);
                    return entry;
                }
                let next = depth + 1;
                match stmt {
                    Stmt::Return(..) => {}
                    Stmt::Expr(Some(e), _) if self.sema.call_is_noreturn(e) => {}
                    Stmt::Break(_) => {
                        if let Some(t) = brk {
                            self.edge(entry, t);
                        }
                    }
                    Stmt::Continue(_) => {
                        if let Some(t) = cont {
                            self.edge(entry, t);
                        }
                    }
                    Stmt::Goto(name, _) => {
                        if let Some(lid) = self.lookup_label(name) {
                            self.edge(entry, lid);
                        }
                    }
                    Stmt::GotoExpr(..) => {
                        let targets = self.all_labels.clone();
                        for lid in targets {
                            self.edge(entry, lid);
                        }
                    }
                    Stmt::Asm(asm) => {
                        self.edge(entry, fall);
                        if asm.is_goto {
                            for lbl in &asm.goto_labels {
                                if let Some(lid) = self.lookup_label(lbl) {
                                    self.edge(entry, lid);
                                }
                            }
                        }
                    }
                    Stmt::Label(name, _, inner, _) => {
                        let inner_entry = self.build(inner, fall, brk, cont, sw_cases, next);
                        if let Some(lid) = self.lookup_label(name) {
                            self.edge(entry, lid);
                            self.edge(lid, inner_entry);
                        } else {
                            self.edge(entry, inner_entry);
                        }
                    }
                    Stmt::Case { stmt: inner, .. } => {
                        let cnode = self.new_node();
                        if let Some((cases, _)) = sw_cases.as_mut() {
                            cases.push(cnode);
                        }
                        let inner_entry = self.build(inner, fall, brk, cont, sw_cases, next);
                        self.edge(entry, cnode);
                        self.edge(cnode, inner_entry);
                    }
                    Stmt::Default(inner, _) => {
                        let cnode = self.new_node();
                        if let Some((cases, has_def)) = sw_cases.as_mut() {
                            cases.push(cnode);
                            *has_def = true;
                        }
                        let inner_entry = self.build(inner, fall, brk, cont, sw_cases, next);
                        self.edge(entry, cnode);
                        self.edge(cnode, inner_entry);
                    }
                    Stmt::Compound(items, _) => {
                        let pushed = if let Some(scope) =
                            self.block_scopes.get(&(items.as_ptr() as usize)).cloned()
                        {
                            self.local_scopes.push(scope);
                            true
                        } else {
                            false
                        };
                        let mut cur = fall;
                        for item in items.iter().rev() {
                            if let BlockItem::Stmt(s) = item {
                                cur = self.build(s, cur, brk, cont, sw_cases, next);
                            }
                        }
                        if pushed {
                            self.local_scopes.pop();
                        }
                        self.edge(entry, cur);
                    }
                    Stmt::If {
                        cond,
                        then_branch,
                        else_branch,
                        ..
                    } => {
                        let cc = self.sema.eval_const_bool(cond);
                        let then_entry = self.build(then_branch, fall, brk, cont, sw_cases, next);
                        let else_entry = else_branch
                            .as_deref()
                            .map(|el| self.build(el, fall, brk, cont, sw_cases, next));
                        match cc {
                            Some(true) => self.edge(entry, then_entry),
                            Some(false) => self.edge(entry, else_entry.unwrap_or(fall)),
                            None => {
                                self.edge(entry, then_entry);
                                self.edge(entry, else_entry.unwrap_or(fall));
                            }
                        }
                    }
                    Stmt::While { cond, body, .. } => {
                        let cond_node = self.new_node();
                        let cc = self.sema.eval_const_bool(cond);
                        let body_entry = self.build(
                            body,
                            cond_node,
                            Some(fall),
                            Some(cond_node),
                            sw_cases,
                            next,
                        );
                        self.edge(entry, cond_node);
                        if cc != Some(true) {
                            self.edge(cond_node, fall);
                        }
                        if cc != Some(false) {
                            self.edge(cond_node, body_entry);
                        }
                    }
                    Stmt::DoWhile { body, cond, .. } => {
                        let cond_node = self.new_node();
                        let cc = self.sema.eval_const_bool(cond);
                        let body_entry = self.build(
                            body,
                            cond_node,
                            Some(fall),
                            Some(cond_node),
                            sw_cases,
                            next,
                        );
                        self.edge(entry, body_entry);
                        if cc != Some(true) {
                            self.edge(cond_node, fall);
                        }
                        if cc != Some(false) {
                            self.edge(cond_node, body_entry);
                        }
                    }
                    Stmt::For { cond, body, .. } => {
                        let cond_node = self.new_node();
                        let cc = cond.as_ref().and_then(|c| self.sema.eval_const_bool(c));
                        let body_entry = self.build(
                            body,
                            cond_node,
                            Some(fall),
                            Some(cond_node),
                            sw_cases,
                            next,
                        );
                        self.edge(entry, cond_node);
                        if cond.is_some() && cc != Some(true) {
                            self.edge(cond_node, fall);
                        }
                        if cc != Some(false) {
                            self.edge(cond_node, body_entry);
                        }
                    }
                    Stmt::Switch { body, .. } => {
                        let mut inner_cases = Some((Vec::new(), false));
                        let _body_entry =
                            self.build(body, fall, Some(fall), cont, &mut inner_cases, next);
                        if let Some((cases, has_def)) = inner_cases {
                            for cnode in cases {
                                self.edge(entry, cnode);
                            }
                            if !has_def {
                                self.edge(entry, fall);
                            }
                        }
                    }
                    _ => self.edge(entry, fall),
                }
                entry
            }
        }

        const EXIT: usize = 0;
        let mut cfg = CfgBuilder {
            sema: self,
            adj: vec![Vec::new()],
            labels: BTreeMap::new(),
            block_scopes: BTreeMap::new(),
            local_scopes: Vec::new(),
            all_labels: Vec::new(),
        };
        cfg.collect_labels(body, 0);
        let mut sw = None;
        let root = cfg.build(body, EXIT, None, None, &mut sw, 0);
        let mut visited = vec![false; cfg.adj.len()];
        let mut stack = vec![root];
        while let Some(u) = stack.pop() {
            if u == EXIT {
                return true;
            }
            if visited[u] {
                continue;
            }
            visited[u] = true;
            for &v in &cfg.adj[u] {
                if !visited[v] {
                    stack.push(v);
                }
            }
        }
        false
    }
}

fn stmt_has_label(stmt: &Stmt) -> bool {
    fn inner(stmt: &Stmt, depth: usize) -> bool {
        if depth > MAX_SEMA_DEPTH {
            return false;
        }
        let next = depth + 1;
        match stmt {
            Stmt::Label(..) => true,
            Stmt::Compound(items, _) => items.iter().any(|item| match item {
                BlockItem::Stmt(s) => inner(s, next),
                _ => false,
            }),
            Stmt::If {
                then_branch,
                else_branch,
                ..
            } => inner(then_branch, next) || else_branch.as_deref().is_some_and(|e| inner(e, next)),
            Stmt::Switch { body, .. }
            | Stmt::While { body, .. }
            | Stmt::DoWhile { body, .. }
            | Stmt::For { body, .. } => inner(body, next),
            Stmt::Case { stmt: s, .. } | Stmt::Default(s, _) => inner(s, next),
            _ => false,
        }
    }
    inner(stmt, 0)
}

fn switch_has_default(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Default(..) => true,
        Stmt::Case { stmt: inner, .. } | Stmt::Label(_, _, inner, _) => switch_has_default(inner),
        Stmt::Compound(items, _) => items.iter().any(|item| match item {
            BlockItem::Stmt(s) => switch_has_default(s),
            _ => false,
        }),
        Stmt::If {
            then_branch,
            else_branch,
            ..
        } => {
            switch_has_default(then_branch)
                || else_branch.as_deref().is_some_and(switch_has_default)
        }
        _ => false,
    }
}

fn stmt_has_break(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Break(_) => true,
        Stmt::Compound(items, _) => items.iter().any(|item| match item {
            BlockItem::Stmt(s) => stmt_has_break(s),
            _ => false,
        }),
        Stmt::If {
            then_branch,
            else_branch,
            ..
        } => stmt_has_break(then_branch) || else_branch.as_deref().is_some_and(stmt_has_break),
        Stmt::Label(_, _, inner, _) | Stmt::Case { stmt: inner, .. } | Stmt::Default(inner, _) => {
            stmt_has_break(inner)
        }
        // Inner loops/switches consume their own `break`.
        Stmt::While { .. } | Stmt::DoWhile { .. } | Stmt::For { .. } | Stmt::Switch { .. } => false,
        _ => false,
    }
}

fn stmt_has_continue(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Continue(_) => true,
        Stmt::Compound(items, _) => items.iter().any(|item| match item {
            BlockItem::Stmt(s) => stmt_has_continue(s),
            _ => false,
        }),
        Stmt::If {
            then_branch,
            else_branch,
            ..
        } => {
            stmt_has_continue(then_branch) || else_branch.as_deref().is_some_and(stmt_has_continue)
        }
        // `continue` escapes a `switch` to the enclosing loop.
        Stmt::Switch { body, .. } => stmt_has_continue(body),
        Stmt::Label(_, _, inner, _) | Stmt::Case { stmt: inner, .. } | Stmt::Default(inner, _) => {
            stmt_has_continue(inner)
        }
        // Inner loops consume their own `continue`.
        Stmt::While { .. } | Stmt::DoWhile { .. } | Stmt::For { .. } => false,
        _ => false,
    }
}

fn stmt_has_label_or_case(stmt: &Stmt) -> bool {
    fn inner(stmt: &Stmt, depth: usize) -> bool {
        if depth > MAX_SEMA_DEPTH {
            return false;
        }
        let next = depth + 1;
        match stmt {
            Stmt::Label(..) | Stmt::Case { .. } | Stmt::Default(..) => true,
            Stmt::Compound(items, _) => items.iter().any(|item| match item {
                BlockItem::Stmt(s) => inner(s, next),
                _ => false,
            }),
            Stmt::If {
                then_branch,
                else_branch,
                ..
            } => inner(then_branch, next) || else_branch.as_deref().is_some_and(|e| inner(e, next)),
            Stmt::Switch { body, .. }
            | Stmt::While { body, .. }
            | Stmt::DoWhile { body, .. }
            | Stmt::For { body, .. } => inner(body, next),
            _ => false,
        }
    }
    inner(stmt, 0)
}

fn stmt_has_case_or_reachable_label(
    stmt: &Stmt,
    reachable_labels: &BTreeSet<String>,
    has_addr_label: bool,
) -> bool {
    fn inner(
        stmt: &Stmt,
        reachable_labels: &BTreeSet<String>,
        has_addr_label: bool,
        depth: usize,
    ) -> bool {
        if depth > MAX_SEMA_DEPTH {
            return false;
        }
        let next = depth + 1;
        match stmt {
            Stmt::Case { .. } | Stmt::Default(..) => true,
            Stmt::Label(name, _, inner_stmt, _) => {
                has_addr_label
                    || reachable_labels.contains(name)
                    || inner(inner_stmt, reachable_labels, has_addr_label, next)
            }
            Stmt::Compound(items, _) => items.iter().any(|item| match item {
                BlockItem::Stmt(s) => inner(s, reachable_labels, has_addr_label, next),
                _ => false,
            }),
            Stmt::If {
                then_branch,
                else_branch,
                ..
            } => {
                inner(then_branch, reachable_labels, has_addr_label, next)
                    || else_branch
                        .as_deref()
                        .is_some_and(|e| inner(e, reachable_labels, has_addr_label, next))
            }
            Stmt::Switch { body, .. }
            | Stmt::While { body, .. }
            | Stmt::DoWhile { body, .. }
            | Stmt::For { body, .. } => inner(body, reachable_labels, has_addr_label, next),
            _ => false,
        }
    }
    inner(stmt, reachable_labels, has_addr_label, 0)
}

fn stmt_has_goto(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Goto(..) | Stmt::GotoExpr(..) => true,
        Stmt::Asm(asm) if asm.is_goto => true,
        Stmt::Compound(items, _) => items.iter().any(|item| match item {
            BlockItem::Stmt(s) => stmt_has_goto(s),
            _ => false,
        }),
        Stmt::If {
            then_branch,
            else_branch,
            ..
        } => stmt_has_goto(then_branch) || else_branch.as_deref().is_some_and(stmt_has_goto),
        Stmt::Switch { body, .. }
        | Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::For { body, .. } => stmt_has_goto(body),
        Stmt::Label(_, _, inner, _) | Stmt::Case { stmt: inner, .. } | Stmt::Default(inner, _) => {
            stmt_has_goto(inner)
        }
        _ => false,
    }
}

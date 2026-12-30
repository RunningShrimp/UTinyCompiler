//! Statement checking, control flow, inline asm, `_Static_assert`, reachability, and uninitialized-variable prescan.

use std::collections::{BTreeMap, BTreeSet};

use crate::c_v2::span::CSpan;
use utiny_frontend_kit::ScopeStack;
use utiny_frontend_kit::diag::{bind_error, type_error};

use crate::c_v2::types::{CTypeArena, CTypeKind};
use crate::c_v2::{AsmStmt, BlockItem, Expr, ExprKind, ForInit, StaticAssert, Stmt, UnaryOp};

use super::{BreakTarget, Sema, SymbolId, SymbolKind, SymbolStorage};

mod dataflow;

use dataflow::{
    stmt_has_break, stmt_has_case_or_reachable_label, stmt_has_continue, stmt_has_goto,
    stmt_has_label, switch_has_default,
};

impl<'a> Sema<'a> {
    fn stmt_span(stmt: &Stmt) -> &CSpan {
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
                cond.span,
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
                            BlockItem::Decl(d) => d.span,
                            BlockItem::StaticAssert(sa) => sa.span,
                            BlockItem::LocalLabels(_, sp) => *sp,
                            BlockItem::Stmt(s) => *Self::stmt_span(s),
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
                                        e.span,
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
                                        next_case_start = Some(cs.start as usize);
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
                                    let last_end = Self::stmt_span(last).end as usize;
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
                                        *Self::stmt_span(last),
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
                            *span,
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
                                *span,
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
                                    *span,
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
                                                    self.to_source_span(e.span),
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
                        *span,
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
                        *span,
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
                    self.to_source_span(sa.cond.span),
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
                    self.to_source_span(sa.span),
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
}

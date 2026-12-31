//! Label prescan, local-label scoping, statement-expression tail lowering, and target-label scans.

use std::collections::{BTreeMap, BTreeSet};

use utiny_ir::ssa::{Inst, SsaTypeTable, Term, TrapCode, ValueId};

use crate::c_v2::{BlockItem, Expr, ExprKind, ForInit, Initializer, Stmt};

use super::super::{BlockIdAlias, FuncLower, RValue};

impl<'a, 'b> FuncLower<'a, 'b> {
    pub(in crate::c_v2::lower) fn prescan_labels(&mut self, stmt: &Stmt) {
        self.prescan_labels_at_depth(stmt, 0);
    }

    fn prescan_labels_at_depth(&mut self, stmt: &Stmt, depth: usize) {
        match stmt {
            Stmt::Label(name, _, inner, _) => {
                let is_local = self
                    .local_label_prescan_scopes
                    .iter()
                    .any(|s| s.contains(name));
                if !is_local {
                    if !self.labels.contains_key(name) {
                        let bb = self.fb.new_block(format!("lbl.{name}"));
                        self.labels.insert(name.clone(), bb);
                    }
                    self.label_scope_depths.entry(name.clone()).or_insert(depth);
                }
                self.prescan_labels_at_depth(inner, depth);
            }
            Stmt::Compound(items, _) => {
                let d = depth + 1;
                let mut locals = BTreeSet::new();
                for item in items {
                    if let BlockItem::LocalLabels(names, _) = item {
                        for n in names {
                            locals.insert(n.clone());
                        }
                    }
                }
                let pushed = !locals.is_empty();
                if pushed {
                    self.local_label_prescan_scopes.push(locals);
                }
                for item in items {
                    match item {
                        BlockItem::Stmt(s) => self.prescan_labels_at_depth(s, d),
                        BlockItem::Decl(decl) => {
                            for id in &decl.declarators {
                                if let Some(init) = &id.init {
                                    self.prescan_labels_in_init(init, d);
                                }
                            }
                        }
                        BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => {}
                    }
                }
                if pushed {
                    self.local_label_prescan_scopes.pop();
                }
            }
            Stmt::Expr(Some(e), _) => self.prescan_labels_in_expr(e, depth),
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                self.prescan_labels_in_expr(cond, depth);
                self.prescan_labels_at_depth(then_branch, depth);
                if let Some(el) = else_branch {
                    self.prescan_labels_at_depth(el, depth);
                }
            }
            Stmt::Switch { cond, body, .. } => {
                self.prescan_labels_in_expr(cond, depth);
                self.prescan_labels_at_depth(body, depth + 1);
            }
            Stmt::While { cond, body, .. } => {
                self.prescan_labels_in_expr(cond, depth);
                self.prescan_labels_at_depth(body, depth + 1);
            }
            Stmt::DoWhile { body, cond, .. } => {
                self.prescan_labels_at_depth(body, depth + 1);
                self.prescan_labels_in_expr(cond, depth);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
                ..
            } => {
                let init_d = depth + 1;
                if let Some(fi) = init {
                    match fi.as_ref() {
                        ForInit::Decl(decl) => {
                            for id in &decl.declarators {
                                if let Some(i) = &id.init {
                                    self.prescan_labels_in_init(i, init_d);
                                }
                            }
                        }
                        ForInit::Expr(e) => self.prescan_labels_in_expr(e, init_d),
                    }
                }
                if let Some(c) = cond {
                    self.prescan_labels_in_expr(c, init_d);
                }
                if let Some(st) = step {
                    self.prescan_labels_in_expr(st, init_d);
                }
                self.prescan_labels_at_depth(body, init_d + 1);
            }
            Stmt::Case { stmt: body, .. } | Stmt::Default(body, _) => {
                self.prescan_labels_at_depth(body, depth);
            }
            Stmt::Return(Some(e), _) | Stmt::GotoExpr(e, _) => {
                self.prescan_labels_in_expr(e, depth);
            }
            _ => {}
        }
    }

    fn prescan_labels_in_init(&mut self, init: &Initializer, depth: usize) {
        match init {
            Initializer::Expr(e) => self.prescan_labels_in_expr(e, depth),
            Initializer::List(items, _) => {
                for item in items {
                    self.prescan_labels_in_init(&item.init, depth);
                }
            }
        }
    }

    fn prescan_labels_in_expr(&mut self, expr: &Expr, depth: usize) {
        match &expr.kind {
            ExprKind::StmtExpr(items) => {
                let d = depth + 1;
                let mut locals = BTreeSet::new();
                for item in items {
                    if let BlockItem::LocalLabels(names, _) = item {
                        for n in names {
                            locals.insert(n.clone());
                        }
                    }
                }
                let pushed = !locals.is_empty();
                if pushed {
                    self.local_label_prescan_scopes.push(locals);
                }
                for item in items {
                    if let BlockItem::Stmt(s) = item {
                        self.prescan_labels_at_depth(s, d);
                    }
                }
                if pushed {
                    self.local_label_prescan_scopes.pop();
                }
            }
            ExprKind::Paren(e)
            | ExprKind::Unary(_, e)
            | ExprKind::PostInc(e)
            | ExprKind::PostDec(e)
            | ExprKind::Cast(_, e)
            | ExprKind::VaArg(e, _)
            | ExprKind::BitCast(_, e) => self.prescan_labels_in_expr(e, depth),
            ExprKind::Binary(_, a, b)
            | ExprKind::Assign(_, a, b)
            | ExprKind::Comma(a, b)
            | ExprKind::Index(a, b) => {
                self.prescan_labels_in_expr(a, depth);
                self.prescan_labels_in_expr(b, depth);
            }
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                self.prescan_labels_in_expr(cond, depth);
                if let Some(t) = then_expr {
                    self.prescan_labels_in_expr(t, depth);
                }
                self.prescan_labels_in_expr(else_expr, depth);
            }
            ExprKind::Call(callee, args) => {
                self.prescan_labels_in_expr(callee, depth);
                for a in args {
                    self.prescan_labels_in_expr(a, depth);
                }
            }
            ExprKind::Member(e, _) | ExprKind::PtrMember(e, _) => {
                self.prescan_labels_in_expr(e, depth);
            }
            ExprKind::CompoundLiteral(_, init) => self.prescan_labels_in_init(init, depth),
            _ => {}
        }
    }

    pub(in crate::c_v2::lower) fn push_local_labels(&mut self, items: &[BlockItem]) -> bool {
        let mut scope = BTreeMap::new();
        let depth = self.cleanup_stack.len();
        for item in items {
            if let BlockItem::LocalLabels(names, _) = item {
                for name in names {
                    let id = self.next_local_label_id;
                    self.next_local_label_id += 1;
                    let bb = self.fb.new_block(format!("llbl.{name}.{id}"));
                    scope.insert(name.clone(), (bb, depth));
                }
            }
        }
        if scope.is_empty() {
            false
        } else {
            self.local_label_scopes.push(scope);
            true
        }
    }

    pub(super) fn resolve_label_with_depth(&mut self, name: &str) -> (BlockIdAlias, usize) {
        for scope in self.local_label_scopes.iter().rev() {
            if let Some(&entry) = scope.get(name) {
                return entry;
            }
        }
        let bb = self.get_or_create_label(name);
        let depth = self.label_scope_depths.get(name).copied().unwrap_or(0);
        (bb, depth)
    }

    pub(in crate::c_v2::lower) fn lower_stmt_expr_tail(&mut self, stmt: &Stmt) -> Option<RValue> {
        match stmt {
            Stmt::Expr(Some(e), _) => Some(self.lower_expr_rvalue(e)),
            Stmt::Label(name, _, inner, _) => {
                let (lbl_bb, _) = self.resolve_label_with_depth(name);
                if !self.terminated {
                    self.terminate(Term::Br(lbl_bb));
                }
                self.switch_to_block(lbl_bb);
                self.lower_stmt_expr_tail(inner)
            }
            Stmt::Default(inner, _) => {
                let def_bb = self.new_block("switch.default");
                if !self.terminated {
                    self.terminate(Term::Br(def_bb));
                }
                if let Some(ctx) = self.switch_stack.last_mut() {
                    if ctx.default_bb.is_none() {
                        ctx.default_bb = Some(def_bb);
                    }
                }
                self.switch_to_block(def_bb);
                self.lower_stmt_expr_tail(inner)
            }
            other => {
                self.lower_stmt(other);
                None
            }
        }
    }

    fn get_or_create_label(&mut self, name: &str) -> BlockIdAlias {
        if let Some(&bb) = self.labels.get(name) {
            return bb;
        }
        let bb = self.fb.new_block(format!("lbl.{name}"));
        self.labels.insert(name.to_owned(), bb);
        bb
    }

    pub(in crate::c_v2::lower) fn get_or_create_label_tag(&mut self, name: &str) -> u64 {
        let (bb, _) = self.resolve_label_with_depth(name);
        if let Some(&tag) = self.label_tag_by_bb.get(&bb) {
            return tag;
        }
        let tag = self.next_label_tag;
        self.next_label_tag += 1;
        self.label_ids.entry(name.to_owned()).or_insert(tag);
        self.label_tag_by_bb.insert(bb, tag);
        self.addr_taken_labels.push((tag, bb));
        tag
    }

    pub(in crate::c_v2::lower) fn ensure_goto_expr_hub(&mut self) -> (ValueId, BlockIdAlias) {
        if let Some(hub) = self.goto_expr_hub {
            return hub;
        }
        let slot = self.emit_entry_alloca(SsaTypeTable::I64, 8);
        let hub_bb = self.fb.new_block("goto.dispatch");
        self.goto_expr_hub = Some((slot, hub_bb));
        (slot, hub_bb)
    }

    pub(in crate::c_v2::lower) fn finalize_goto_expr_hub(&mut self) {
        let Some((slot, hub_bb)) = self.goto_expr_hub.take() else {
            return;
        };
        self.switch_to_block(hub_bb);
        let tag_val = self.emit(
            SsaTypeTable::I64,
            Inst::Load {
                ty: SsaTypeTable::I64,
                ptr: slot,
                align: 8,
                volatile: false,
                atomic: None,
            },
            None,
        );
        let mut seen = BTreeSet::new();
        let mut cases = Vec::new();
        for &(tag, bb) in &self.addr_taken_labels {
            if seen.insert(tag) {
                cases.push((u128::from(tag), bb));
            }
        }
        if cases.is_empty() {
            self.terminate(Term::Trap(TrapCode::Unreachable));
        } else {
            let default_bb = cases[0].1;
            self.terminate(Term::Switch {
                scrutinee: tag_val,
                default_bb,
                cases,
            });
        }
    }

    pub(in crate::c_v2::lower) fn collect_static_init_label_tags(
        &mut self,
        init: &Initializer,
    ) -> BTreeMap<String, u64> {
        let mut tags = BTreeMap::new();
        self.collect_label_tags_in_init(init, &mut tags, 0);
        tags
    }

    fn collect_label_tags_in_init(
        &mut self,
        init: &Initializer,
        tags: &mut BTreeMap<String, u64>,
        depth: usize,
    ) {
        if depth > MAX_LABEL_SCAN_DEPTH {
            return;
        }
        match init {
            Initializer::Expr(e) => self.collect_label_tags_in_expr(e, tags, depth + 1),
            Initializer::List(items, _) => {
                for item in items {
                    self.collect_label_tags_in_init(&item.init, tags, depth + 1);
                }
            }
        }
    }

    fn collect_label_tags_in_stmt(
        &mut self,
        stmt: &Stmt,
        tags: &mut BTreeMap<String, u64>,
        depth: usize,
    ) {
        if depth > MAX_LABEL_SCAN_DEPTH {
            return;
        }
        let next = depth + 1;
        match stmt {
            Stmt::Compound(items, _) => {
                for it in items {
                    self.collect_label_tags_in_block_item(it, tags, next);
                }
            }
            Stmt::Decl(d) => {
                for id in &d.declarators {
                    if let Some(init) = &id.init {
                        self.collect_label_tags_in_init(init, tags, next);
                    }
                }
            }
            Stmt::Expr(Some(e), _) | Stmt::Return(Some(e), _) | Stmt::GotoExpr(e, _) => {
                self.collect_label_tags_in_expr(e, tags, next);
            }
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                self.collect_label_tags_in_expr(cond, tags, next);
                self.collect_label_tags_in_stmt(then_branch, tags, next);
                if let Some(el) = else_branch {
                    self.collect_label_tags_in_stmt(el, tags, next);
                }
            }
            Stmt::Switch { cond, body, .. }
            | Stmt::While { cond, body, .. }
            | Stmt::DoWhile { body, cond, .. } => {
                self.collect_label_tags_in_expr(cond, tags, next);
                self.collect_label_tags_in_stmt(body, tags, next);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
                ..
            } => {
                if let Some(fi) = init.as_deref() {
                    match fi {
                        ForInit::Decl(d) => {
                            for id in &d.declarators {
                                if let Some(i) = &id.init {
                                    self.collect_label_tags_in_init(i, tags, next);
                                }
                            }
                        }
                        ForInit::Expr(e) => self.collect_label_tags_in_expr(e, tags, next),
                    }
                }
                if let Some(c) = cond {
                    self.collect_label_tags_in_expr(c, tags, next);
                }
                if let Some(s) = step {
                    self.collect_label_tags_in_expr(s, tags, next);
                }
                self.collect_label_tags_in_stmt(body, tags, next);
            }
            Stmt::Label(_, _, inner, _)
            | Stmt::Case { stmt: inner, .. }
            | Stmt::Default(inner, _) => self.collect_label_tags_in_stmt(inner, tags, next),
            _ => {}
        }
    }

    fn collect_label_tags_in_block_item(
        &mut self,
        item: &BlockItem,
        tags: &mut BTreeMap<String, u64>,
        depth: usize,
    ) {
        if depth > MAX_LABEL_SCAN_DEPTH {
            return;
        }
        let next = depth + 1;
        match item {
            BlockItem::Stmt(s) => self.collect_label_tags_in_stmt(s, tags, next),
            BlockItem::Decl(d) => {
                for id in &d.declarators {
                    if let Some(init) = &id.init {
                        self.collect_label_tags_in_init(init, tags, next);
                    }
                }
            }
            BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => {}
        }
    }

    fn collect_label_tags_in_expr(
        &mut self,
        expr: &Expr,
        tags: &mut BTreeMap<String, u64>,
        depth: usize,
    ) {
        if depth > MAX_LABEL_SCAN_DEPTH {
            return;
        }
        let next = depth + 1;
        match &expr.kind {
            ExprKind::LabelAddr(name) => {
                let tag = self.get_or_create_label_tag(name);
                tags.insert(name.clone(), tag);
            }
            ExprKind::Paren(e)
            | ExprKind::Cast(_, e)
            | ExprKind::BitCast(_, e)
            | ExprKind::Unary(_, e)
            | ExprKind::PostInc(e)
            | ExprKind::PostDec(e)
            | ExprKind::VaArg(e, _)
            | ExprKind::Member(e, _)
            | ExprKind::PtrMember(e, _) => self.collect_label_tags_in_expr(e, tags, next),
            ExprKind::CompoundLiteral(_, init) => {
                self.collect_label_tags_in_init(init, tags, next);
            }
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                self.collect_label_tags_in_expr(cond, tags, next);
                if let Some(t) = then_expr {
                    self.collect_label_tags_in_expr(t, tags, next);
                }
                self.collect_label_tags_in_expr(else_expr, tags, next);
            }
            ExprKind::Binary(_, a, b)
            | ExprKind::Assign(_, a, b)
            | ExprKind::Comma(a, b)
            | ExprKind::Index(a, b) => {
                self.collect_label_tags_in_expr(a, tags, next);
                self.collect_label_tags_in_expr(b, tags, next);
            }
            ExprKind::Generic {
                controlling,
                assocs,
            } => {
                self.collect_label_tags_in_expr(controlling, tags, next);
                for a in assocs {
                    self.collect_label_tags_in_expr(&a.expr, tags, next);
                }
            }
            ExprKind::ChooseExpr(cond, a, b) => {
                self.collect_label_tags_in_expr(cond, tags, next);
                self.collect_label_tags_in_expr(a, tags, next);
                self.collect_label_tags_in_expr(b, tags, next);
            }
            ExprKind::Call(callee, args) => {
                self.collect_label_tags_in_expr(callee, tags, next);
                for a in args {
                    self.collect_label_tags_in_expr(a, tags, next);
                }
            }
            ExprKind::StmtExpr(items) => {
                for it in items {
                    self.collect_label_tags_in_block_item(it, tags, next);
                }
            }
            _ => {}
        }
    }
}

const MAX_LABEL_SCAN_DEPTH: usize = 256;

pub(super) fn stmt_has_target_label(stmt: &Stmt) -> bool {
    stmt_has_target_label_depth(stmt, 0)
}

fn stmt_has_target_label_depth(stmt: &Stmt, depth: usize) -> bool {
    if depth > MAX_LABEL_SCAN_DEPTH {
        return true;
    }
    let next = depth + 1;
    match stmt {
        Stmt::Label(..) | Stmt::Case { .. } | Stmt::Default(..) => true,
        Stmt::Compound(items, _) => items
            .iter()
            .any(|it| block_item_has_target_label_depth(it, next)),
        Stmt::Decl(d) => d.declarators.iter().any(|id| {
            id.init
                .as_ref()
                .is_some_and(|i| init_has_target_label_depth(i, next))
        }),
        Stmt::Expr(Some(e), _) | Stmt::Return(Some(e), _) | Stmt::GotoExpr(e, _) => {
            expr_has_target_label_depth(e, next)
        }
        Stmt::If {
            cond,
            then_branch,
            else_branch,
            ..
        } => {
            expr_has_target_label_depth(cond, next)
                || stmt_has_target_label_depth(then_branch, next)
                || else_branch
                    .as_deref()
                    .is_some_and(|el| stmt_has_target_label_depth(el, next))
        }
        Stmt::Switch { cond, body, .. }
        | Stmt::While { cond, body, .. }
        | Stmt::DoWhile { body, cond, .. } => {
            expr_has_target_label_depth(cond, next) || stmt_has_target_label_depth(body, next)
        }
        Stmt::For {
            init,
            cond,
            step,
            body,
            ..
        } => {
            let init_has = init.as_deref().is_some_and(|fi| match fi {
                ForInit::Decl(d) => d.declarators.iter().any(|id| {
                    id.init
                        .as_ref()
                        .is_some_and(|i| init_has_target_label_depth(i, next))
                }),
                ForInit::Expr(e) => expr_has_target_label_depth(e, next),
            });
            init_has
                || cond
                    .as_ref()
                    .is_some_and(|c| expr_has_target_label_depth(c, next))
                || step
                    .as_ref()
                    .is_some_and(|s| expr_has_target_label_depth(s, next))
                || stmt_has_target_label_depth(body, next)
        }
        Stmt::Expr(None, _)
        | Stmt::Goto(..)
        | Stmt::Break(_)
        | Stmt::Continue(_)
        | Stmt::Return(None, _)
        | Stmt::Asm(_)
        | Stmt::Error(_) => false,
    }
}

pub(super) fn block_item_has_target_label(item: &BlockItem) -> bool {
    block_item_has_target_label_depth(item, 0)
}

fn block_item_has_target_label_depth(item: &BlockItem, depth: usize) -> bool {
    if depth > MAX_LABEL_SCAN_DEPTH {
        return true;
    }
    let next = depth + 1;
    match item {
        BlockItem::Stmt(s) => stmt_has_target_label_depth(s, next),
        BlockItem::Decl(d) => d.declarators.iter().any(|id| {
            id.init
                .as_ref()
                .is_some_and(|i| init_has_target_label_depth(i, next))
        }),
        BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => false,
    }
}

fn init_has_target_label_depth(init: &Initializer, depth: usize) -> bool {
    if depth > MAX_LABEL_SCAN_DEPTH {
        return true;
    }
    let next = depth + 1;
    match init {
        Initializer::Expr(e) => expr_has_target_label_depth(e, next),
        Initializer::List(items, _) => items
            .iter()
            .any(|it| init_has_target_label_depth(&it.init, next)),
    }
}

pub(in crate::c_v2::lower) fn expr_has_target_label(expr: &Expr) -> bool {
    expr_has_target_label_depth(expr, 0)
}

fn expr_has_target_label_depth(expr: &Expr, depth: usize) -> bool {
    if depth > MAX_LABEL_SCAN_DEPTH {
        return true;
    }
    let next = depth + 1;
    match &expr.kind {
        ExprKind::StmtExpr(items) => items
            .iter()
            .any(|it| block_item_has_target_label_depth(it, next)),
        ExprKind::Paren(e)
        | ExprKind::Unary(_, e)
        | ExprKind::PostInc(e)
        | ExprKind::PostDec(e)
        | ExprKind::Cast(_, e)
        | ExprKind::VaArg(e, _)
        | ExprKind::BitCast(_, e)
        | ExprKind::Member(e, _)
        | ExprKind::PtrMember(e, _) => expr_has_target_label_depth(e, next),
        ExprKind::Binary(_, a, b)
        | ExprKind::Assign(_, a, b)
        | ExprKind::Comma(a, b)
        | ExprKind::Index(a, b) => {
            expr_has_target_label_depth(a, next) || expr_has_target_label_depth(b, next)
        }
        ExprKind::Conditional {
            cond,
            then_expr,
            else_expr,
        } => {
            expr_has_target_label_depth(cond, next)
                || then_expr
                    .as_deref()
                    .is_some_and(|t| expr_has_target_label_depth(t, next))
                || expr_has_target_label_depth(else_expr, next)
        }
        ExprKind::Call(callee, args) => {
            expr_has_target_label_depth(callee, next)
                || args.iter().any(|a| expr_has_target_label_depth(a, next))
        }
        ExprKind::CompoundLiteral(_, init) => init_has_target_label_depth(init, next),
        ExprKind::Generic {
            controlling,
            assocs,
        } => {
            expr_has_target_label_depth(controlling, next)
                || assocs
                    .iter()
                    .any(|a| expr_has_target_label_depth(&a.expr, next))
        }
        ExprKind::ChooseExpr(cond, a, b) => {
            expr_has_target_label_depth(cond, next)
                || expr_has_target_label_depth(a, next)
                || expr_has_target_label_depth(b, next)
        }
        _ => false,
    }
}

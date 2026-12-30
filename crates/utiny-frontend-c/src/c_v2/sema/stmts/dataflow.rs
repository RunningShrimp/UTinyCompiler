//! Statement reachability, pure-write scanning, uninitialized-variable prescan, CFG exit analysis, and AST predicates.

use std::collections::{BTreeMap, BTreeSet};

use utiny_frontend_kit::ScopeStack;

use crate::c_v2::sema::{MAX_SEMA_DEPTH, Sema, SymbolId};
use crate::c_v2::{
    AssignOp, BlockItem, Declaration, Expr, ExprKind, ForInit, Initializer, OffsetofStep, Stmt,
    StorageClass, UnaryOp,
};

impl<'a> Sema<'a> {
    pub(super) fn compute_reachable_labels(&self, body: &Stmt) -> (BTreeSet<String>, bool) {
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

    pub(super) fn collect_pure_written_syms_in_stmt(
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

    pub(super) fn collect_pure_written_syms_in_expr(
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

    pub(super) fn prescan_uninit_stmt(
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

    pub(in crate::c_v2::sema) fn can_reach_func_exit(&self, body: &Stmt) -> bool {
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

pub(super) fn stmt_has_label(stmt: &Stmt) -> bool {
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

pub(super) fn switch_has_default(stmt: &Stmt) -> bool {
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

pub(super) fn stmt_has_break(stmt: &Stmt) -> bool {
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

pub(super) fn stmt_has_continue(stmt: &Stmt) -> bool {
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

pub(super) fn stmt_has_case_or_reachable_label(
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

pub(super) fn stmt_has_goto(stmt: &Stmt) -> bool {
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

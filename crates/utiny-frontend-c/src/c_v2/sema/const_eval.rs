//! Compile-time constant expression evaluator, `offsetof`, constant builtins, and branch constant tracking.

use std::collections::BTreeSet;

use crate::c_v2::span::CSpan;

use crate::c_v2::types::{CTypeArena, CTypeKind, TypeId};
use crate::c_v2::{
    BinaryOp, BlockItem, Declaration, Expr, ExprKind, ForInit, Initializer, OffsetofStep, Stmt,
    TypeName, UnaryOp,
};

use super::{ConstVal, EdgeState, MAX_SEMA_DEPTH, Sema, SymbolId, SymbolKind};

impl<'a> Sema<'a> {
    // ========================================================================
    // Constant expression evaluator
    // ========================================================================

    pub(super) fn eval_const_expr_quiet(&mut self, expr: &Expr) -> Option<ConstVal> {
        let mut inner = expr;
        while let ExprKind::Paren(e) = &inner.kind {
            inner = e;
        }
        match &inner.kind {
            ExprKind::Int(lit) => Some(ConstVal::UInt(lit.value)),
            ExprKind::Char(ch) => Some(self.char_lit_val(ch).0),
            ExprKind::Bool(b) => Some(ConstVal::Int(i128::from(*b))),
            ExprKind::Nullptr => Some(ConstVal::Int(0)),
            ExprKind::Ident(name) => {
                let sym_id = self.sym_scopes.lookup(name).copied()?;
                let sym = &self.symbols[sym_id.0 as usize];
                if sym.kind == SymbolKind::EnumConst || self.constexpr_syms.contains(&sym_id) {
                    sym.const_val.map(ConstVal::Int)
                } else {
                    None
                }
            }
            ExprKind::Unary(UnaryOp::Minus, sub) => {
                let v = self.eval_const_expr_quiet(sub)?;
                match v {
                    ConstVal::Int(i) => i.checked_neg().map(ConstVal::Int),
                    ConstVal::UInt(u) => (u as i128).checked_neg().map(ConstVal::Int),
                    ConstVal::Float(f) => Some(ConstVal::Float(-f)),
                }
            }
            ExprKind::Unary(UnaryOp::Plus, sub) => self.eval_const_expr_quiet(sub),
            _ => None,
        }
    }

    fn eval_const_int_readonly_depth(&self, expr: &Expr, mut depth: usize) -> Option<i128> {
        if depth > MAX_SEMA_DEPTH {
            return None;
        }
        let mut inner = expr;
        while let ExprKind::Paren(e) = &inner.kind {
            depth += 1;
            if depth > MAX_SEMA_DEPTH {
                return None;
            }
            inner = e;
        }
        if let Some(cv) = self.const_values.get(&(inner.expr_id as u32)) {
            if let Some(v) = cv.as_i128() {
                return Some(v);
            }
        }
        let next = depth + 1;
        match &inner.kind {
            ExprKind::Int(lit) => Some(lit.value as i128),
            ExprKind::Char(ch) => Some(i128::from(ch.value)),
            ExprKind::Bool(b) => Some(i128::from(*b)),
            ExprKind::Nullptr => Some(0),
            ExprKind::Ident(name) => {
                let sym_id = self.sym_scopes.lookup(name).copied()?;
                let sym = &self.symbols[sym_id.0 as usize];
                if sym.kind == SymbolKind::EnumConst || self.constexpr_syms.contains(&sym_id) {
                    sym.const_val
                } else {
                    None
                }
            }
            ExprKind::Unary(UnaryOp::Plus, sub) => self.eval_const_int_readonly_depth(sub, next),
            ExprKind::Unary(UnaryOp::Minus, sub) => {
                self.eval_const_int_readonly_depth(sub, next)?.checked_neg()
            }
            ExprKind::Unary(UnaryOp::BitNot, sub) => {
                Some(!self.eval_const_int_readonly_depth(sub, next)?)
            }
            ExprKind::Unary(UnaryOp::LogNot, sub) => {
                Some(i128::from(!self.eval_const_bool_depth(sub, next)?))
            }
            ExprKind::Cast(_, sub) => self.eval_const_int_readonly_depth(sub, next),
            ExprKind::Binary(op, l, r) => {
                if matches!(op, BinaryOp::LogAnd | BinaryOp::LogOr) {
                    return self.eval_const_bool_depth(inner, depth).map(i128::from);
                }
                let lv = self.eval_const_int_readonly_depth(l, next)?;
                let rv = self.eval_const_int_readonly_depth(r, next)?;
                match op {
                    BinaryOp::Add => lv.checked_add(rv),
                    BinaryOp::Sub => lv.checked_sub(rv),
                    BinaryOp::Mul => lv.checked_mul(rv),
                    BinaryOp::Div => (rv != 0).then(|| lv.wrapping_div(rv)),
                    BinaryOp::Rem => (rv != 0).then(|| lv.wrapping_rem(rv)),
                    BinaryOp::BitAnd => Some(lv & rv),
                    BinaryOp::BitOr => Some(lv | rv),
                    BinaryOp::BitXor => Some(lv ^ rv),
                    BinaryOp::Shl => (0..128).contains(&rv).then(|| lv.wrapping_shl(rv as u32)),
                    BinaryOp::Shr => (0..128).contains(&rv).then(|| lv.wrapping_shr(rv as u32)),
                    BinaryOp::Eq => Some(i128::from(lv == rv)),
                    BinaryOp::Ne => Some(i128::from(lv != rv)),
                    BinaryOp::Lt => Some(i128::from(lv < rv)),
                    BinaryOp::Le => Some(i128::from(lv <= rv)),
                    BinaryOp::Gt => Some(i128::from(lv > rv)),
                    BinaryOp::Ge => Some(i128::from(lv >= rv)),
                    BinaryOp::LogAnd | BinaryOp::LogOr => None,
                }
            }
            _ => None,
        }
    }

    pub(super) fn eval_const_bool(&self, expr: &Expr) -> Option<bool> {
        self.eval_const_bool_depth(expr, 0)
    }

    fn eval_const_bool_depth(&self, expr: &Expr, mut depth: usize) -> Option<bool> {
        if depth > MAX_SEMA_DEPTH {
            return None;
        }
        let mut inner = expr;
        while let ExprKind::Paren(e) = &inner.kind {
            depth += 1;
            if depth > MAX_SEMA_DEPTH {
                return None;
            }
            inner = e;
        }
        let next = depth + 1;
        match &inner.kind {
            ExprKind::Unary(UnaryOp::LogNot, sub) => {
                self.eval_const_bool_depth(sub, next).map(|b| !b)
            }
            ExprKind::Binary(BinaryOp::LogOr, l, r) => match self.eval_const_bool_depth(l, next) {
                Some(true) => Some(true),
                Some(false) => self.eval_const_bool_depth(r, next),
                None => None,
            },
            ExprKind::Binary(BinaryOp::LogAnd, l, r) => match self.eval_const_bool_depth(l, next) {
                Some(false) => Some(false),
                Some(true) => self.eval_const_bool_depth(r, next),
                None => None,
            },
            _ => {
                if let Some(cv) = self.const_values.get(&(inner.expr_id as u32)) {
                    return Some(cv.is_nonzero());
                }
                self.eval_const_int_readonly_depth(inner, depth)
                    .map(|v| v != 0)
            }
        }
    }

    pub(super) fn is_obvious_null_ptr(&mut self, expr: &Expr) -> bool {
        let mut inner = expr;
        while let ExprKind::Paren(e) = &inner.kind {
            inner = e;
        }
        if matches!(inner.kind, ExprKind::Nullptr) {
            return true;
        }
        if let ExprKind::Ident(name) = &inner.kind {
            if let Some(&sym_id) = self.sym_scopes.lookup(name) {
                return self.null_ptr_locals.contains(&sym_id);
            }
        }
        self.is_null_ptr_const(inner)
    }

    /// Collects local pointer symbols guaranteed to be non-null when `cond`
    /// evaluates to `on_true`.
    pub(super) fn non_null_syms_for_branch(
        &mut self,
        cond: &Expr,
        on_true: bool,
        out: &mut BTreeSet<SymbolId>,
    ) {
        let mut inner = cond;
        while let ExprKind::Paren(e) = &inner.kind {
            inner = e;
        }
        match &inner.kind {
            ExprKind::Ident(name) if on_true => {
                if let Some(&sym_id) = self.sym_scopes.lookup(name) {
                    out.insert(sym_id);
                }
            }
            ExprKind::Unary(UnaryOp::LogNot, sub) => {
                self.non_null_syms_for_branch(sub, !on_true, out);
            }
            ExprKind::Binary(BinaryOp::Ne, lhs, rhs) if on_true => {
                self.insert_non_null_eq_operand(lhs, rhs, out);
                self.insert_non_null_eq_operand(rhs, lhs, out);
            }
            ExprKind::Binary(BinaryOp::Eq, lhs, rhs) if !on_true => {
                self.insert_non_null_eq_operand(lhs, rhs, out);
                self.insert_non_null_eq_operand(rhs, lhs, out);
            }
            ExprKind::Binary(BinaryOp::LogAnd, lhs, rhs) if on_true => {
                self.non_null_syms_for_branch(lhs, true, out);
                self.non_null_syms_for_branch(rhs, true, out);
            }
            ExprKind::Binary(BinaryOp::LogOr, lhs, rhs) if !on_true => {
                self.non_null_syms_for_branch(lhs, false, out);
                self.non_null_syms_for_branch(rhs, false, out);
            }
            _ => {}
        }
    }

    fn insert_non_null_eq_operand(
        &mut self,
        cand: &Expr,
        other: &Expr,
        out: &mut BTreeSet<SymbolId>,
    ) {
        if !self.is_null_ptr_const(other) {
            return;
        }
        let mut inner = cand;
        while let ExprKind::Paren(e) = &inner.kind {
            inner = e;
        }
        if let ExprKind::Ident(name) = &inner.kind {
            if let Some(&sym_id) = self.sym_scopes.lookup(name) {
                out.insert(sym_id);
            }
        }
    }

    pub(super) fn with_unevaluated<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let saved_init = self.initialized_locals.clone();
        let saved_null = self.null_ptr_locals.clone();
        let saved_written = self.written_locals.clone();
        let saved_read = self.read_locals.clone();
        let saved_const = self.const_locals.clone();
        let saved_edges = self.active_label_edges.clone();
        let saved_addr = self.addr_taken_locals.clone();
        self.unevaluated_depth += 1;
        let out = f(self);
        self.unevaluated_depth -= 1;
        self.initialized_locals = saved_init;
        self.null_ptr_locals = saved_null;
        self.written_locals = saved_written;
        self.read_locals = saved_read;
        self.const_locals = saved_const;
        self.active_label_edges = saved_edges;
        self.addr_taken_locals = saved_addr;
        out
    }

    fn eval_const_typed_quiet(&mut self, expr: &Expr) -> Option<(ConstVal, TypeId)> {
        let diag_len = self.diags.len();
        let out = self.with_unevaluated(|s| s.eval_const_typed(expr));
        self.diags.truncate(diag_len);
        out
    }

    fn value_fits_in_type(&self, cv: ConstVal, ty: TypeId) -> bool {
        let unq = self.types.get(ty);
        if matches!(unq.kind, CTypeKind::Bool) {
            return matches!(cv, ConstVal::Int(0 | 1) | ConstVal::UInt(0 | 1));
        }
        if !self.types.is_int(ty) {
            return false;
        }
        let bits = self.types.int_bit_width(ty);
        if self.types.is_signed_int(ty) {
            if bits >= 128 {
                return match cv {
                    ConstVal::Int(_) => true,
                    ConstVal::UInt(u) => u <= i128::MAX as u128,
                    ConstVal::Float(_) => false,
                };
            }
            let min = -(1i128 << (bits - 1));
            let max = (1i128 << (bits - 1)) - 1;
            match cv {
                ConstVal::Int(i) => i >= min && i <= max,
                ConstVal::UInt(u) => u <= max as u128,
                ConstVal::Float(_) => false,
            }
        } else {
            let max = if bits >= 128 {
                u128::MAX
            } else {
                (1u128 << bits) - 1
            };
            match cv {
                ConstVal::Int(i) => i >= 0 && (i as u128) <= max,
                ConstVal::UInt(u) => u <= max,
                ConstVal::Float(_) => false,
            }
        }
    }

    fn eval_const_bits(&mut self, expr: &Expr, ty: TypeId) -> Option<u128> {
        if !(self.types.is_int(ty) || self.types.is_ptr(ty)) {
            return None;
        }
        let (cv, _) = self.eval_const_typed_quiet(expr)?;
        match self.cast_const_val(cv, ty) {
            ConstVal::Int(i) => Some(i as u128),
            ConstVal::UInt(u) => Some(u),
            ConstVal::Float(_) => None,
        }
    }

    pub(super) fn record_const_local(&mut self, sym_id: SymbolId, expr: &Expr, ty: TypeId) {
        if self.addr_taken_locals.contains(&sym_id) {
            self.const_locals.remove(&sym_id);
            return;
        }
        if let Some(bits) = self.eval_const_bits(expr, ty) {
            self.const_locals.insert(sym_id, bits);
        } else {
            self.const_locals.remove(&sym_id);
        }
    }

    pub(super) fn invalidate_const_local(&mut self, sym_id: SymbolId) {
        self.const_locals.remove(&sym_id);
        if let Some(edges) = &mut self.active_label_edges {
            for (_, consts) in edges.iter_mut() {
                consts.remove(&sym_id);
            }
        }
    }

    pub(super) fn invalidate_const_expr_target(&mut self, expr: &Expr) {
        let mut inner = expr;
        while let ExprKind::Paren(e) = &inner.kind {
            inner = e;
        }
        if let ExprKind::Ident(name) = &inner.kind {
            if let Some(&sym_id) = self.sym_scopes.lookup(name) {
                self.invalidate_const_local(sym_id);
            }
        }
    }

    fn extract_eq_const_operand(&mut self, cand: &Expr, other: &Expr) -> Option<(SymbolId, u128)> {
        let mut inner = cand;
        while let ExprKind::Paren(e) = &inner.kind {
            inner = e;
        }
        let ExprKind::Ident(name) = &inner.kind else {
            return None;
        };
        let &sym_id = self.sym_scopes.lookup(name)?;
        if self.addr_taken_locals.contains(&sym_id) {
            return None;
        }
        let sym_ty = self.types.unqual(self.symbols[sym_id.0 as usize].ty);
        let (cv, other_raw_ty) = self.eval_const_typed_quiet(other)?;
        let other_ty = self.types.unqual(other_raw_ty);
        let cast_val = if self.types.is_ptr(sym_ty) {
            if !(self.types.is_ptr(other_ty)
                || (self.types.is_int(other_ty)
                    && matches!(cv, ConstVal::Int(0) | ConstVal::UInt(0))))
            {
                return None;
            }
            self.cast_const_val(cv, sym_ty)
        } else if self.types.is_int(sym_ty) {
            if !self.types.is_int(other_ty) || !self.value_fits_in_type(cv, sym_ty) {
                return None;
            }
            self.cast_const_val(cv, sym_ty)
        } else {
            return None;
        };
        let bits = match cast_val {
            ConstVal::Int(i) => i as u128,
            ConstVal::UInt(u) => u,
            ConstVal::Float(_) => return None,
        };
        Some((sym_id, bits))
    }

    pub(super) fn branch_edge_filter(
        &mut self,
        cond: &Expr,
        branch_true: bool,
    ) -> Option<(SymbolId, u128, bool)> {
        let mut inner = cond;
        while let ExprKind::Paren(e) = &inner.kind {
            inner = e;
        }
        match &inner.kind {
            ExprKind::Binary(BinaryOp::Ne, lhs, rhs) => {
                let (sym, bits) = self
                    .extract_eq_const_operand(lhs, rhs)
                    .or_else(|| self.extract_eq_const_operand(rhs, lhs))?;
                Some((sym, bits, !branch_true))
            }
            ExprKind::Binary(BinaryOp::Eq, lhs, rhs) => {
                let (sym, bits) = self
                    .extract_eq_const_operand(lhs, rhs)
                    .or_else(|| self.extract_eq_const_operand(rhs, lhs))?;
                Some((sym, bits, branch_true))
            }
            ExprKind::Unary(UnaryOp::LogNot, sub) => self.branch_edge_filter(sub, !branch_true),
            _ => None,
        }
    }

    pub(super) fn filter_feasible_edges(
        edges: &[EdgeState],
        sym: SymbolId,
        bits: u128,
        must_eq: bool,
    ) -> Vec<EdgeState> {
        edges
            .iter()
            .filter(|(_, consts)| match consts.get(&sym) {
                Some(&v) if must_eq => v == bits,
                Some(&v) => v != bits,
                None => true,
            })
            .cloned()
            .collect()
    }

    pub(super) fn intersect_edge_inits(edges: &[EdgeState]) -> BTreeSet<SymbolId> {
        let Some((first, rest)) = edges.split_first() else {
            return BTreeSet::new();
        };
        let mut acc = first.0.clone();
        for (inits, _) in rest {
            acc = acc.intersection(inits).copied().collect();
        }
        acc
    }

    fn collect_assigned_syms_in_decl(&self, decl: &Declaration, out: &mut BTreeSet<SymbolId>) {
        for id_decl in &decl.declarators {
            if let Some(init) = &id_decl.init {
                self.collect_assigned_syms_in_init(init, out);
            }
        }
    }

    fn collect_assigned_syms_in_init(&self, init: &Initializer, out: &mut BTreeSet<SymbolId>) {
        match init {
            Initializer::Expr(e) => self.collect_assigned_syms_in_expr(e, out),
            Initializer::List(items, _) => {
                for item in items {
                    self.collect_assigned_syms_in_init(&item.init, out);
                }
            }
        }
    }

    pub(super) fn collect_assigned_syms_in_stmt(&self, stmt: &Stmt, out: &mut BTreeSet<SymbolId>) {
        match stmt {
            Stmt::Compound(items, _) => {
                for item in items {
                    match item {
                        BlockItem::Stmt(s) => self.collect_assigned_syms_in_stmt(s, out),
                        BlockItem::Decl(d) => self.collect_assigned_syms_in_decl(d, out),
                        BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => {}
                    }
                }
            }
            Stmt::Decl(d) => self.collect_assigned_syms_in_decl(d, out),
            Stmt::Expr(Some(e), _) | Stmt::Return(Some(e), _) | Stmt::GotoExpr(e, _) => {
                self.collect_assigned_syms_in_expr(e, out);
            }
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                self.collect_assigned_syms_in_expr(cond, out);
                self.collect_assigned_syms_in_stmt(then_branch, out);
                if let Some(el) = else_branch {
                    self.collect_assigned_syms_in_stmt(el, out);
                }
            }
            Stmt::Switch { cond, body, .. }
            | Stmt::While { cond, body, .. }
            | Stmt::DoWhile { body, cond, .. } => {
                self.collect_assigned_syms_in_expr(cond, out);
                self.collect_assigned_syms_in_stmt(body, out);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
                ..
            } => {
                match init.as_deref() {
                    Some(ForInit::Expr(e)) => self.collect_assigned_syms_in_expr(e, out),
                    Some(ForInit::Decl(d)) => self.collect_assigned_syms_in_decl(d, out),
                    None => {}
                }
                if let Some(c) = cond {
                    self.collect_assigned_syms_in_expr(c, out);
                }
                if let Some(s) = step {
                    self.collect_assigned_syms_in_expr(s, out);
                }
                self.collect_assigned_syms_in_stmt(body, out);
            }
            Stmt::Label(_, _, inner, _)
            | Stmt::Case { stmt: inner, .. }
            | Stmt::Default(inner, _) => {
                self.collect_assigned_syms_in_stmt(inner, out);
            }
            Stmt::Asm(asm) => {
                for op in &asm.outputs {
                    let mut inner = &op.expr;
                    while let ExprKind::Paren(e) = &inner.kind {
                        inner = e;
                    }
                    if let ExprKind::Ident(name) = &inner.kind {
                        if let Some(&sym_id) = self.sym_scopes.lookup(name) {
                            out.insert(sym_id);
                        }
                    }
                    self.collect_assigned_syms_in_expr(&op.expr, out);
                }
                for op in &asm.inputs {
                    self.collect_assigned_syms_in_expr(&op.expr, out);
                }
            }
            _ => {}
        }
    }

    pub(super) fn collect_assigned_syms_in_expr(&self, expr: &Expr, out: &mut BTreeSet<SymbolId>) {
        match &expr.kind {
            ExprKind::Assign(_, lhs, rhs) => {
                let mut inner = lhs.as_ref();
                while let ExprKind::Paren(e) = &inner.kind {
                    inner = e;
                }
                if let ExprKind::Ident(name) = &inner.kind {
                    if let Some(&sym_id) = self.sym_scopes.lookup(name) {
                        out.insert(sym_id);
                    }
                }
                self.collect_assigned_syms_in_expr(lhs, out);
                self.collect_assigned_syms_in_expr(rhs, out);
            }
            ExprKind::Unary(op, sub) => {
                if matches!(op, UnaryOp::PreInc | UnaryOp::PreDec | UnaryOp::AddrOf) {
                    let mut inner = sub.as_ref();
                    while let ExprKind::Paren(e) = &inner.kind {
                        inner = e;
                    }
                    if let ExprKind::Ident(name) = &inner.kind {
                        if let Some(&sym_id) = self.sym_scopes.lookup(name) {
                            out.insert(sym_id);
                        }
                    }
                }
                self.collect_assigned_syms_in_expr(sub, out);
            }
            ExprKind::PostInc(sub) | ExprKind::PostDec(sub) => {
                let mut inner = sub.as_ref();
                while let ExprKind::Paren(e) = &inner.kind {
                    inner = e;
                }
                if let ExprKind::Ident(name) = &inner.kind {
                    if let Some(&sym_id) = self.sym_scopes.lookup(name) {
                        out.insert(sym_id);
                    }
                }
                self.collect_assigned_syms_in_expr(sub, out);
            }
            ExprKind::Paren(sub) | ExprKind::Cast(_, sub) => {
                self.collect_assigned_syms_in_expr(sub, out);
            }
            ExprKind::Binary(_, a, b) | ExprKind::Comma(a, b) | ExprKind::Index(a, b) => {
                self.collect_assigned_syms_in_expr(a, out);
                self.collect_assigned_syms_in_expr(b, out);
            }
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                self.collect_assigned_syms_in_expr(cond, out);
                if let Some(t) = then_expr {
                    self.collect_assigned_syms_in_expr(t, out);
                }
                self.collect_assigned_syms_in_expr(else_expr, out);
            }
            ExprKind::Call(callee, args) => {
                self.collect_assigned_syms_in_expr(callee, out);
                for a in args {
                    self.collect_assigned_syms_in_expr(a, out);
                }
            }
            ExprKind::Member(base, _) | ExprKind::PtrMember(base, _) => {
                self.collect_assigned_syms_in_expr(base, out);
            }
            ExprKind::Generic {
                controlling,
                assocs,
            } => {
                self.collect_assigned_syms_in_expr(controlling, out);
                for assoc in assocs {
                    self.collect_assigned_syms_in_expr(&assoc.expr, out);
                }
            }
            ExprKind::ChooseExpr(cond, a, b) => {
                self.collect_assigned_syms_in_expr(cond, out);
                self.collect_assigned_syms_in_expr(a, out);
                self.collect_assigned_syms_in_expr(b, out);
            }
            ExprKind::CompoundLiteral(_, init) => {
                self.collect_assigned_syms_in_init(init, out);
            }
            ExprKind::StmtExpr(items) => {
                for item in items {
                    match item {
                        BlockItem::Stmt(s) => self.collect_assigned_syms_in_stmt(s, out),
                        BlockItem::Decl(d) => self.collect_assigned_syms_in_decl(d, out),
                        BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => {}
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn eval_const_expr(&mut self, expr: &Expr) -> Option<ConstVal> {
        self.eval_const_typed(expr).map(|(v, _)| v)
    }

    pub(super) fn eval_const_typed(&mut self, expr: &Expr) -> Option<(ConstVal, TypeId)> {
        if !self.enter_depth(&expr.span) {
            return None;
        }
        let res = self.eval_const_inner(expr);
        self.leave_depth();
        if let Some((val, ty)) = res {
            self.const_values.insert(expr.expr_id as u32, val);
            self.set_expr_type(expr, ty);
        }
        res
    }

    pub(super) fn eval_const_inner(&mut self, expr: &Expr) -> Option<(ConstVal, TypeId)> {
        match &expr.kind {
            ExprKind::Int(lit) => {
                let ty = self.int_lit_type(lit);
                let val = self.cast_const_val(ConstVal::UInt(lit.value), ty);
                Some((val, ty))
            }
            ExprKind::Char(ch) => Some(self.char_lit_val(ch)),
            ExprKind::Bool(b) => Some((ConstVal::Int(i128::from(*b)), CTypeArena::BOOL)),
            ExprKind::Nullptr => Some((ConstVal::Int(0), CTypeArena::VOID_PTR)),
            ExprKind::Float(f) => {
                let ty = match f.suffix {
                    crate::c_v2::FloatSuffix::Float | crate::c_v2::FloatSuffix::Float32 => {
                        CTypeArena::FLOAT
                    }
                    crate::c_v2::FloatSuffix::LongDouble => CTypeArena::LONG_DOUBLE,
                    crate::c_v2::FloatSuffix::Float128 => CTypeArena::FLOAT128,
                    _ => CTypeArena::DOUBLE,
                };
                Some((ConstVal::Float(f.value), ty))
            }
            ExprKind::Paren(inner) => self.eval_const_typed(inner),
            ExprKind::Ident(name) => {
                let sym_id = self.sym_scopes.lookup(name).copied()?;
                self.set_expr_symbol(expr, sym_id);
                let sym = &self.symbols[sym_id.0 as usize];
                if sym.kind == SymbolKind::EnumConst || self.constexpr_syms.contains(&sym_id) {
                    let ty = sym.ty;
                    let raw = sym.const_val?;
                    Some((self.cast_const_val(ConstVal::Int(raw), ty), ty))
                } else {
                    None
                }
            }
            ExprKind::Unary(op, inner) => {
                let (v, ty) = self.eval_const_typed(inner)?;
                match op {
                    UnaryOp::Plus => {
                        let pty = if self.types.is_int(ty) {
                            self.types.int_promote(ty)
                        } else {
                            ty
                        };
                        Some((self.cast_const_val(v, pty), pty))
                    }
                    UnaryOp::Minus => {
                        if self.types.is_float(ty) {
                            return Some((ConstVal::Float(-v.as_f64()), ty));
                        }
                        let pty = self.types.int_promote(ty);
                        let cv = self.cast_const_val(v, pty);
                        let neg = match cv {
                            ConstVal::Int(i) => ConstVal::Int(i.wrapping_neg()),
                            ConstVal::UInt(u) => ConstVal::UInt(u.wrapping_neg()),
                            ConstVal::Float(f) => ConstVal::Float(-f),
                        };
                        Some((self.cast_const_val(neg, pty), pty))
                    }
                    UnaryOp::BitNot => {
                        if !self.types.is_int(ty) {
                            return None;
                        }
                        let pty = self.types.int_promote(ty);
                        let cv = self.cast_const_val(v, pty);
                        let inv = match cv {
                            ConstVal::Int(i) => ConstVal::Int(!i),
                            ConstVal::UInt(u) => ConstVal::UInt(!u),
                            ConstVal::Float(_) => return None,
                        };
                        Some((self.cast_const_val(inv, pty), pty))
                    }
                    UnaryOp::LogNot => {
                        Some((ConstVal::Int(i128::from(!v.is_nonzero())), CTypeArena::INT))
                    }
                    _ => None,
                }
            }
            ExprKind::Binary(op, lhs, rhs) => self.eval_const_binary(*op, lhs, rhs),
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                let (c, ct) = self.eval_const_typed(cond)?;
                if c.is_nonzero() {
                    match then_expr {
                        Some(t) => self.eval_const_typed(t),
                        None => Some((c, self.types.decay(ct))),
                    }
                } else {
                    self.eval_const_typed(else_expr)
                }
            }
            ExprKind::Comma(_, b) => self.eval_const_typed(b),
            ExprKind::Cast(tn, inner) => {
                let (val, _) = self.eval_const_typed(inner)?;
                let raw_ty = self.resolve_type_name(tn);
                let ty = self.types.unqual(raw_ty);
                Some((self.cast_const_val(val, ty), ty))
            }
            ExprKind::SizeofType(tn) => {
                let ty = self.resolve_type_name(tn);
                let sz_ty = self.size_t_type();
                self.sizeof_for_expr(ty)
                    .map(|s| (ConstVal::UInt(u128::from(s)), sz_ty))
            }
            ExprKind::SizeofExpr(inner) => {
                let ty = self.with_unevaluated(|s| s.check_expr_raw(inner));
                let sz_ty = self.size_t_type();
                self.sizeof_for_expr(ty)
                    .map(|s| (ConstVal::UInt(u128::from(s)), sz_ty))
            }
            ExprKind::AlignofType(tn) => {
                let ty = self.resolve_type_name(tn);
                let sz_ty = self.size_t_type();
                self.alignof_for_expr(ty)
                    .map(|a| (ConstVal::UInt(u128::from(a)), sz_ty))
            }
            ExprKind::AlignofExpr(inner) => {
                let ty = self.with_unevaluated(|s| s.check_expr_raw(inner));
                let sz_ty = self.size_t_type();
                self.alignof_for_expr(ty)
                    .map(|a| (ConstVal::UInt(u128::from(a)), sz_ty))
            }
            ExprKind::Offsetof(tn, steps) => {
                let sz_ty = self.size_t_type();
                self.eval_offsetof(tn, steps, &expr.span)
                    .map(|v| (v, sz_ty))
            }
            ExprKind::TypesCompatibleP(t1, t2) => {
                let raw_a = self.resolve_type_name(t1);
                let raw_b = self.resolve_type_name(t2);
                let a = self.unqual_for_types_compat(raw_a);
                let b = self.unqual_for_types_compat(raw_b);
                Some((
                    ConstVal::Int(i128::from(self.types.types_compatible(a, b))),
                    CTypeArena::INT,
                ))
            }
            ExprKind::ChooseExpr(cond, a, b) => {
                let (c, _) = self.eval_const_typed(cond)?;
                if c.is_nonzero() {
                    self.eval_const_typed(a)
                } else {
                    self.eval_const_typed(b)
                }
            }
            ExprKind::Generic {
                controlling,
                assocs,
            } => {
                let ctrl_raw = self.with_unevaluated(|s| s.check_expr_decayed(controlling));
                let ctrl_ty = self.types.unqual(ctrl_raw);
                let mut matched: Option<usize> = None;
                let mut default_idx: Option<usize> = None;
                for (idx, assoc) in assocs.iter().enumerate() {
                    if let Some(tn) = &assoc.ty {
                        let raw_a = self.resolve_type_name(tn);
                        let aty = self.types.unqual(raw_a);
                        if matched.is_none() && self.types.types_compatible(ctrl_ty, aty) {
                            matched = Some(idx);
                        }
                    } else {
                        default_idx = Some(idx);
                    }
                }
                let win_idx = matched.or(default_idx)?;
                self.generic_selected.insert(expr.expr_id as u32, win_idx);
                self.eval_const_typed(&assocs[win_idx].expr)
            }
            ExprKind::Call(callee, args) => {
                if let ExprKind::Ident(name) = &callee.kind {
                    self.eval_builtin_const_call(name, args)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    fn eval_const_binary(
        &mut self,
        op: BinaryOp,
        lhs: &Expr,
        rhs: &Expr,
    ) -> Option<(ConstVal, TypeId)> {
        let (lv, lt) = self.eval_const_typed(lhs)?;
        // Short-circuit logical operators before evaluating rhs.
        if op == BinaryOp::LogAnd {
            return if !lv.is_nonzero() {
                Some((ConstVal::Int(0), CTypeArena::INT))
            } else {
                let (rv, _) = self.eval_const_typed(rhs)?;
                Some((ConstVal::Int(i128::from(rv.is_nonzero())), CTypeArena::INT))
            };
        }
        if op == BinaryOp::LogOr {
            return if lv.is_nonzero() {
                Some((ConstVal::Int(1), CTypeArena::INT))
            } else {
                let (rv, _) = self.eval_const_typed(rhs)?;
                Some((ConstVal::Int(i128::from(rv.is_nonzero())), CTypeArena::INT))
            };
        }
        let (rv, rt) = self.eval_const_typed(rhs)?;

        // Shifts use only the promoted left operand type (C11 §6.5.7p3).
        if matches!(op, BinaryOp::Shl | BinaryOp::Shr) {
            if !self.types.is_int(lt) || !self.types.is_int(rt) {
                return None;
            }
            let res_ty = self.types.int_promote(lt);
            let bits = self.types.int_bit_width(res_ty);
            let is_signed = self.types.is_signed_int(res_ty);
            let lv_c = self.cast_const_val(lv, res_ty);
            let ru = rv.as_u128()?;
            let val = match op {
                BinaryOp::Shl => {
                    if ru >= u128::from(bits) {
                        if is_signed {
                            ConstVal::Int(0)
                        } else {
                            ConstVal::UInt(0)
                        }
                    } else {
                        let sh = ru as u32;
                        let raw = lv_c.as_u128()?.wrapping_shl(sh);
                        self.cast_const_val(ConstVal::UInt(raw), res_ty)
                    }
                }
                BinaryOp::Shr => {
                    if ru >= u128::from(bits) {
                        if is_signed && lv_c.as_i128()? < 0 {
                            ConstVal::Int(-1)
                        } else if is_signed {
                            ConstVal::Int(0)
                        } else {
                            ConstVal::UInt(0)
                        }
                    } else {
                        let sh = ru as u32;
                        if is_signed {
                            let li = lv_c.as_i128()?;
                            self.cast_const_val(ConstVal::Int(li >> sh), res_ty)
                        } else {
                            let lu = lv_c.as_u128()?;
                            self.cast_const_val(ConstVal::UInt(lu >> sh), res_ty)
                        }
                    }
                }
                _ => unreachable!(),
            };
            return Some((val, res_ty));
        }

        let common_ty = self.types.usual_arith(lt, rt);
        if self.types.is_float(common_ty)
            || matches!(lv, ConstVal::Float(_))
            || matches!(rv, ConstVal::Float(_))
        {
            let a = lv.as_f64();
            let b = rv.as_f64();
            return Some(match op {
                BinaryOp::Add => (ConstVal::Float(a + b), common_ty),
                BinaryOp::Sub => (ConstVal::Float(a - b), common_ty),
                BinaryOp::Mul => (ConstVal::Float(a * b), common_ty),
                BinaryOp::Div => (ConstVal::Float(a / b), common_ty),
                BinaryOp::Lt => (ConstVal::Int(i128::from(a < b)), CTypeArena::INT),
                BinaryOp::Gt => (ConstVal::Int(i128::from(a > b)), CTypeArena::INT),
                BinaryOp::Le => (ConstVal::Int(i128::from(a <= b)), CTypeArena::INT),
                BinaryOp::Ge => (ConstVal::Int(i128::from(a >= b)), CTypeArena::INT),
                BinaryOp::Eq => (ConstVal::Int(i128::from(a == b)), CTypeArena::INT),
                BinaryOp::Ne => (ConstVal::Int(i128::from(a != b)), CTypeArena::INT),
                _ => return None,
            });
        }

        let bits = self.types.int_bit_width(common_ty);
        let is_signed = self.types.is_signed_int(common_ty);
        let lv_c = self.cast_const_val(lv, common_ty);
        let rv_c = self.cast_const_val(rv, common_ty);
        let li = lv_c.as_i128()?;
        let ri = rv_c.as_i128()?;
        let lu = lv_c.as_u128()?;
        let ru = rv_c.as_u128()?;
        let min_signed = if bits >= 128 {
            i128::MIN
        } else {
            -(1i128 << (bits - 1))
        };

        Some(match op {
            BinaryOp::Add => {
                let raw = lu.wrapping_add(ru);
                (
                    self.cast_const_val(ConstVal::UInt(raw), common_ty),
                    common_ty,
                )
            }
            BinaryOp::Sub => {
                let raw = lu.wrapping_sub(ru);
                (
                    self.cast_const_val(ConstVal::UInt(raw), common_ty),
                    common_ty,
                )
            }
            BinaryOp::Mul => {
                let raw = lu.wrapping_mul(ru);
                (
                    self.cast_const_val(ConstVal::UInt(raw), common_ty),
                    common_ty,
                )
            }
            BinaryOp::Div => {
                if ru == 0 {
                    return None;
                }
                if is_signed {
                    if li == min_signed && ri == -1 {
                        return None;
                    }
                    (
                        self.cast_const_val(ConstVal::Int(li / ri), common_ty),
                        common_ty,
                    )
                } else {
                    (
                        self.cast_const_val(ConstVal::UInt(lu / ru), common_ty),
                        common_ty,
                    )
                }
            }
            BinaryOp::Rem => {
                if ru == 0 {
                    return None;
                }
                if is_signed {
                    if li == min_signed && ri == -1 {
                        return Some((ConstVal::Int(0), common_ty));
                    }
                    (
                        self.cast_const_val(ConstVal::Int(li % ri), common_ty),
                        common_ty,
                    )
                } else {
                    (
                        self.cast_const_val(ConstVal::UInt(lu % ru), common_ty),
                        common_ty,
                    )
                }
            }
            BinaryOp::BitAnd => (
                self.cast_const_val(ConstVal::UInt(lu & ru), common_ty),
                common_ty,
            ),
            BinaryOp::BitXor => (
                self.cast_const_val(ConstVal::UInt(lu ^ ru), common_ty),
                common_ty,
            ),
            BinaryOp::BitOr => (
                self.cast_const_val(ConstVal::UInt(lu | ru), common_ty),
                common_ty,
            ),
            BinaryOp::Lt => (
                ConstVal::Int(i128::from(if is_signed { li < ri } else { lu < ru })),
                CTypeArena::INT,
            ),
            BinaryOp::Gt => (
                ConstVal::Int(i128::from(if is_signed { li > ri } else { lu > ru })),
                CTypeArena::INT,
            ),
            BinaryOp::Le => (
                ConstVal::Int(i128::from(if is_signed { li <= ri } else { lu <= ru })),
                CTypeArena::INT,
            ),
            BinaryOp::Ge => (
                ConstVal::Int(i128::from(if is_signed { li >= ri } else { lu >= ru })),
                CTypeArena::INT,
            ),
            BinaryOp::Eq => (
                ConstVal::Int(i128::from(if is_signed { li == ri } else { lu == ru })),
                CTypeArena::INT,
            ),
            BinaryOp::Ne => (
                ConstVal::Int(i128::from(if is_signed { li != ri } else { lu != ru })),
                CTypeArena::INT,
            ),
            BinaryOp::Shl | BinaryOp::Shr | BinaryOp::LogAnd | BinaryOp::LogOr => unreachable!(),
        })
    }

    pub(super) fn cast_const_val(&self, val: ConstVal, ty: TypeId) -> ConstVal {
        let unq = self.types.get(ty);
        if matches!(unq.kind, CTypeKind::Bool) {
            return ConstVal::Int(i128::from(val.is_nonzero()));
        }
        if self.types.is_float(ty) {
            return ConstVal::Float(val.as_f64());
        }
        if self.types.is_int(ty) || self.types.is_ptr(ty) {
            let bits = self.types.int_bit_width(ty);
            let raw = match val {
                ConstVal::Int(i) => i as u128,
                ConstVal::UInt(u) => u,
                ConstVal::Float(f) => f as i128 as u128,
            };
            let mask = if bits >= 128 {
                u128::MAX
            } else {
                (1u128 << bits) - 1
            };
            let masked = raw & mask;
            if self.types.is_ptr(ty) || !self.types.is_signed_int(ty) {
                return ConstVal::UInt(masked);
            }
            let sign_bit = 1u128 << (bits - 1);
            let signed = if (masked & sign_bit) != 0 && bits < 128 {
                (masked | !mask) as i128
            } else {
                masked as i128
            };
            return ConstVal::Int(signed);
        }
        val
    }

    fn eval_offsetof(
        &mut self,
        tn: &TypeName,
        steps: &[OffsetofStep],
        span: &CSpan,
    ) -> Option<ConstVal> {
        let mut cur_ty = self.resolve_type_name(tn);
        let mut offset: u64 = 0;
        for step in steps {
            match step {
                OffsetofStep::Field(name) => {
                    let CTypeKind::Record(rid) = self.types.get(cur_ty).kind else {
                        return None;
                    };
                    let found = self.types.lookup_field(rid, name)?;
                    if found.bit_width.is_some() {
                        self.emit_type_error(
                            format!("cannot compute offset of bit-field `{name}`"),
                            *span,
                            "`offsetof` cannot be applied to bit-field members",
                        );
                        return None;
                    }
                    offset = offset.checked_add(found.byte_offset)?;
                    cur_ty = found.ty;
                }
                OffsetofStep::Index(idx_expr) => {
                    let idx = self.eval_const_expr(idx_expr)?.as_u64()?;
                    let CTypeKind::Array { elem, .. } = self.types.get(cur_ty).kind else {
                        return None;
                    };
                    let elem_sz = self.types.sizeof(elem)?;
                    offset = offset.checked_add(elem_sz.checked_mul(idx)?)?;
                    cur_ty = elem;
                }
            }
        }
        Some(ConstVal::UInt(u128::from(offset)))
    }

    fn eval_builtin_const_call(&mut self, name: &str, args: &[Expr]) -> Option<(ConstVal, TypeId)> {
        let long_is_64 = self.config.target.pointer_width >= 8;
        match name {
            "__builtin_constant_p" => {
                let is_const = args
                    .first()
                    .is_some_and(|e| self.eval_const_expr(e).is_some());
                Some((ConstVal::Int(i128::from(is_const)), CTypeArena::INT))
            }
            "__builtin_expect" => self.eval_const_typed(args.first()?),
            "__builtin_clz" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u32;
                (v != 0).then(|| {
                    (
                        ConstVal::Int(i128::from(v.leading_zeros())),
                        CTypeArena::INT,
                    )
                })
            }
            "__builtin_clzl" => {
                let raw = self.eval_const_expr(args.first()?)?.as_u128()?;
                if long_is_64 {
                    let v = raw as u64;
                    (v != 0).then(|| {
                        (
                            ConstVal::Int(i128::from(v.leading_zeros())),
                            CTypeArena::INT,
                        )
                    })
                } else {
                    let v = raw as u32;
                    (v != 0).then(|| {
                        (
                            ConstVal::Int(i128::from(v.leading_zeros())),
                            CTypeArena::INT,
                        )
                    })
                }
            }
            "__builtin_clzll" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u64;
                (v != 0).then(|| {
                    (
                        ConstVal::Int(i128::from(v.leading_zeros())),
                        CTypeArena::INT,
                    )
                })
            }
            "__builtin_ctz" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u32;
                (v != 0).then(|| {
                    (
                        ConstVal::Int(i128::from(v.trailing_zeros())),
                        CTypeArena::INT,
                    )
                })
            }
            "__builtin_ctzl" => {
                let raw = self.eval_const_expr(args.first()?)?.as_u128()?;
                if long_is_64 {
                    let v = raw as u64;
                    (v != 0).then(|| {
                        (
                            ConstVal::Int(i128::from(v.trailing_zeros())),
                            CTypeArena::INT,
                        )
                    })
                } else {
                    let v = raw as u32;
                    (v != 0).then(|| {
                        (
                            ConstVal::Int(i128::from(v.trailing_zeros())),
                            CTypeArena::INT,
                        )
                    })
                }
            }
            "__builtin_ctzll" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u64;
                (v != 0).then(|| {
                    (
                        ConstVal::Int(i128::from(v.trailing_zeros())),
                        CTypeArena::INT,
                    )
                })
            }
            "__builtin_ffs" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u32;
                let r = if v == 0 {
                    0
                } else {
                    i128::from(v.trailing_zeros() + 1)
                };
                Some((ConstVal::Int(r), CTypeArena::INT))
            }
            "__builtin_ffsl" => {
                let raw = self.eval_const_expr(args.first()?)?.as_u128()?;
                let r = if long_is_64 {
                    let v = raw as u64;
                    if v == 0 {
                        0
                    } else {
                        i128::from(v.trailing_zeros() + 1)
                    }
                } else {
                    let v = raw as u32;
                    if v == 0 {
                        0
                    } else {
                        i128::from(v.trailing_zeros() + 1)
                    }
                };
                Some((ConstVal::Int(r), CTypeArena::INT))
            }
            "__builtin_ffsll" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u64;
                let r = if v == 0 {
                    0
                } else {
                    i128::from(v.trailing_zeros() + 1)
                };
                Some((ConstVal::Int(r), CTypeArena::INT))
            }
            "__builtin_popcount" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u32;
                Some((ConstVal::Int(i128::from(v.count_ones())), CTypeArena::INT))
            }
            "__builtin_popcountl" => {
                let raw = self.eval_const_expr(args.first()?)?.as_u128()?;
                let c = if long_is_64 {
                    (raw as u64).count_ones()
                } else {
                    (raw as u32).count_ones()
                };
                Some((ConstVal::Int(i128::from(c)), CTypeArena::INT))
            }
            "__builtin_popcountll" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u64;
                Some((ConstVal::Int(i128::from(v.count_ones())), CTypeArena::INT))
            }
            "__builtin_parity" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u32;
                Some((
                    ConstVal::Int(i128::from(v.count_ones() & 1)),
                    CTypeArena::INT,
                ))
            }
            "__builtin_parityl" => {
                let raw = self.eval_const_expr(args.first()?)?.as_u128()?;
                let c = if long_is_64 {
                    (raw as u64).count_ones() & 1
                } else {
                    (raw as u32).count_ones() & 1
                };
                Some((ConstVal::Int(i128::from(c)), CTypeArena::INT))
            }
            "__builtin_parityll" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u64;
                Some((
                    ConstVal::Int(i128::from(v.count_ones() & 1)),
                    CTypeArena::INT,
                ))
            }
            "__builtin_bswap16" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u16;
                Some((
                    ConstVal::UInt(u128::from(v.swap_bytes())),
                    CTypeArena::USHORT,
                ))
            }
            "__builtin_bswap32" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u32;
                Some((ConstVal::UInt(u128::from(v.swap_bytes())), CTypeArena::UINT))
            }
            "__builtin_bswap64" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u64;
                Some((
                    ConstVal::UInt(u128::from(v.swap_bytes())),
                    CTypeArena::ULLONG,
                ))
            }
            "__builtin_expect_with_probability" => self.eval_const_typed(args.first()?),
            "__builtin_huge_val" | "__builtin_inf" => {
                Some((ConstVal::Float(f64::INFINITY), CTypeArena::DOUBLE))
            }
            "__builtin_huge_valf" | "__builtin_inff" => {
                Some((ConstVal::Float(f64::INFINITY), CTypeArena::FLOAT))
            }
            "__builtin_huge_vall" | "__builtin_infl" => {
                Some((ConstVal::Float(f64::INFINITY), CTypeArena::LONG_DOUBLE))
            }
            "__builtin_nan" => {
                let tag = nan_tag_from_expr(args.first())?;
                let payload = parse_nan_payload_tag(&tag)? & ((1u64 << 51) - 1);
                Some((
                    ConstVal::Float(f64::from_bits(0x7ff8_0000_0000_0000 | payload)),
                    CTypeArena::DOUBLE,
                ))
            }
            "__builtin_nanf" => {
                let tag = nan_tag_from_expr(args.first())?;
                let payload = (parse_nan_payload_tag(&tag)? as u32) & ((1u32 << 22) - 1);
                Some((
                    ConstVal::Float(f64::from(f32::from_bits(0x7fc0_0000 | payload))),
                    CTypeArena::FLOAT,
                ))
            }
            "__builtin_nanl" => {
                let tag = nan_tag_from_expr(args.first())?;
                let payload = parse_nan_payload_tag(&tag)? & ((1u64 << 51) - 1);
                Some((
                    ConstVal::Float(f64::from_bits(0x7ff8_0000_0000_0000 | payload)),
                    CTypeArena::LONG_DOUBLE,
                ))
            }
            "__builtin_fabs" => {
                let f = self.eval_const_expr(args.first()?)?.as_f64();
                Some((
                    ConstVal::Float(f64::from_bits(f.to_bits() & 0x7fff_ffff_ffff_ffff)),
                    CTypeArena::DOUBLE,
                ))
            }
            "__builtin_fabsf" => {
                let f = self.eval_const_expr(args.first()?)?.as_f64() as f32;
                Some((
                    ConstVal::Float(f64::from(f32::from_bits(f.to_bits() & 0x7fff_ffff))),
                    CTypeArena::FLOAT,
                ))
            }
            "__builtin_fabsl" => {
                let f = self.eval_const_expr(args.first()?)?.as_f64();
                Some((
                    ConstVal::Float(f64::from_bits(f.to_bits() & 0x7fff_ffff_ffff_ffff)),
                    CTypeArena::LONG_DOUBLE,
                ))
            }
            "__builtin_isinf" => {
                let f = self.eval_const_expr(args.first()?)?.as_f64();
                Some((ConstVal::Int(i128::from(f.is_infinite())), CTypeArena::INT))
            }
            "__builtin_isinf_sign" => {
                let f = self.eval_const_expr(args.first()?)?.as_f64();
                let s = if f.is_infinite() {
                    if (f.to_bits() >> 63) != 0 { -1 } else { 1 }
                } else {
                    0
                };
                Some((ConstVal::Int(s), CTypeArena::INT))
            }
            "__builtin_isfinite" => {
                let f = self.eval_const_expr(args.first()?)?.as_f64();
                Some((ConstVal::Int(i128::from(f.is_finite())), CTypeArena::INT))
            }
            "__builtin_isnan" => {
                let f = self.eval_const_expr(args.first()?)?.as_f64();
                Some((ConstVal::Int(i128::from(f.is_nan())), CTypeArena::INT))
            }
            "__builtin_signbit" => {
                let f = self.eval_const_expr(args.first()?)?.as_f64();
                Some((ConstVal::Int((f.to_bits() >> 63) as i128), CTypeArena::INT))
            }
            "__builtin_classify_type" => {
                let a = args.first()?;
                let ty = self.with_unevaluated(|s| s.check_expr_decayed(a));
                Some((
                    ConstVal::Int(classify_c_type(&self.types, ty)),
                    CTypeArena::INT,
                ))
            }
            _ => None,
        }
    }

    fn eval_null_ptr_int_const(&mut self, expr: &Expr, depth: usize) -> Option<(ConstVal, TypeId)> {
        if depth > MAX_SEMA_DEPTH {
            return None;
        }
        let next = depth + 1;
        match &expr.kind {
            ExprKind::Paren(inner) => self.eval_null_ptr_int_const(inner, next),
            ExprKind::Int(lit) => {
                let ty = self.int_lit_type(lit);
                Some((self.cast_const_val(ConstVal::UInt(lit.value), ty), ty))
            }
            ExprKind::Char(ch) => Some(self.char_lit_val(ch)),
            ExprKind::Bool(b) => Some((ConstVal::Int(i128::from(*b)), CTypeArena::BOOL)),
            ExprKind::Ident(name) => {
                let sym_id = self.sym_scopes.lookup(name).copied()?;
                let sym = &self.symbols[sym_id.0 as usize];
                if sym.kind == SymbolKind::EnumConst || self.constexpr_syms.contains(&sym_id) {
                    let ty = sym.ty;
                    if !self.types.is_int(ty) {
                        return None;
                    }
                    let raw = sym.const_val?;
                    Some((self.cast_const_val(ConstVal::Int(raw), ty), ty))
                } else {
                    None
                }
            }
            ExprKind::SizeofType(tn) => {
                let ty = self.type_name_types.get(tn.type_name_id).copied()?;
                if matches!(self.types.get(ty).kind, CTypeKind::Error) {
                    return None;
                }
                let sz = self.sizeof_for_expr(ty)?;
                Some((ConstVal::UInt(u128::from(sz)), self.size_t_type()))
            }
            ExprKind::SizeofExpr(_)
            | ExprKind::AlignofExpr(_)
            | ExprKind::AlignofType(_)
            | ExprKind::Offsetof(..)
            | ExprKind::TypesCompatibleP(..) => {
                let cv = self.const_values.get(&(expr.expr_id as u32)).copied()?;
                Some((cv, self.size_t_type()))
            }
            ExprKind::Cast(tn, inner) => {
                let raw_t = self.type_name_types.get(tn.type_name_id).copied()?;
                let ty = self.types.unqual(raw_t);
                if !self.types.is_int(ty) {
                    return None;
                }
                let (v, _) = self.eval_null_ptr_int_const(inner, next)?;
                Some((self.cast_const_val(v, ty), ty))
            }
            ExprKind::Unary(op, inner) => {
                let (v, ty) = self.eval_null_ptr_int_const(inner, next)?;
                if !self.types.is_int(ty) {
                    return None;
                }
                let pty = self.types.int_promote(ty);
                let cv = self.cast_const_val(v, pty);
                let res = match op {
                    UnaryOp::Plus => cv,
                    UnaryOp::Minus => match cv {
                        ConstVal::Int(i) => ConstVal::Int(i.wrapping_neg()),
                        ConstVal::UInt(u) => ConstVal::UInt(u.wrapping_neg()),
                        ConstVal::Float(_) => return None,
                    },
                    UnaryOp::BitNot => match cv {
                        ConstVal::Int(i) => ConstVal::Int(!i),
                        ConstVal::UInt(u) => ConstVal::UInt(!u),
                        ConstVal::Float(_) => return None,
                    },
                    UnaryOp::LogNot => {
                        return Some((
                            ConstVal::Int(i128::from(!cv.is_nonzero())),
                            CTypeArena::INT,
                        ));
                    }
                    _ => return None,
                };
                Some((self.cast_const_val(res, pty), pty))
            }
            ExprKind::Binary(op, lhs, rhs) => {
                let (lv, lt) = self.eval_null_ptr_int_const(lhs, next)?;
                if !self.types.is_int(lt) {
                    return None;
                }
                if *op == BinaryOp::LogAnd {
                    if !lv.is_nonzero() {
                        return Some((ConstVal::Int(0), CTypeArena::INT));
                    }
                    let (rv, rt) = self.eval_null_ptr_int_const(rhs, next)?;
                    if !self.types.is_int(rt) {
                        return None;
                    }
                    return Some((ConstVal::Int(i128::from(rv.is_nonzero())), CTypeArena::INT));
                }
                if *op == BinaryOp::LogOr {
                    if lv.is_nonzero() {
                        return Some((ConstVal::Int(1), CTypeArena::INT));
                    }
                    let (rv, rt) = self.eval_null_ptr_int_const(rhs, next)?;
                    if !self.types.is_int(rt) {
                        return None;
                    }
                    return Some((ConstVal::Int(i128::from(rv.is_nonzero())), CTypeArena::INT));
                }
                let (rv, rt) = self.eval_null_ptr_int_const(rhs, next)?;
                if !self.types.is_int(rt) {
                    return None;
                }
                let common = self.types.usual_arith(lt, rt);
                let l = self.cast_const_val(lv, common).as_i128()?;
                let r = self.cast_const_val(rv, common).as_i128()?;
                let val = match op {
                    BinaryOp::Add => l.wrapping_add(r),
                    BinaryOp::Sub => l.wrapping_sub(r),
                    BinaryOp::Mul => l.wrapping_mul(r),
                    BinaryOp::Div => (r != 0).then(|| l.wrapping_div(r))?,
                    BinaryOp::Rem => (r != 0).then(|| l.wrapping_rem(r))?,
                    BinaryOp::BitAnd => l & r,
                    BinaryOp::BitOr => l | r,
                    BinaryOp::BitXor => l ^ r,
                    BinaryOp::Shl => {
                        let res_ty = self.types.int_promote(lt);
                        let ll = self.cast_const_val(lv, res_ty).as_u128()?;
                        let sh = rv.as_u128()?;
                        let bits = self.types.int_bit_width(res_ty);
                        let v = if sh >= u128::from(bits) {
                            0
                        } else {
                            ll.wrapping_shl(sh as u32)
                        };
                        return Some((self.cast_const_val(ConstVal::UInt(v), res_ty), res_ty));
                    }
                    BinaryOp::Shr => {
                        let res_ty = self.types.int_promote(lt);
                        let sh = rv.as_u128()?;
                        let bits = self.types.int_bit_width(res_ty);
                        let signed = self.types.is_signed_int(res_ty);
                        let v = if sh >= u128::from(bits) {
                            if signed && self.cast_const_val(lv, res_ty).as_i128()? < 0 {
                                ConstVal::Int(-1)
                            } else {
                                ConstVal::Int(0)
                            }
                        } else if signed {
                            ConstVal::Int(self.cast_const_val(lv, res_ty).as_i128()? >> (sh as u32))
                        } else {
                            ConstVal::UInt(
                                self.cast_const_val(lv, res_ty).as_u128()? >> (sh as u32),
                            )
                        };
                        return Some((self.cast_const_val(v, res_ty), res_ty));
                    }
                    BinaryOp::Eq => {
                        return Some((ConstVal::Int(i128::from(l == r)), CTypeArena::INT));
                    }
                    BinaryOp::Ne => {
                        return Some((ConstVal::Int(i128::from(l != r)), CTypeArena::INT));
                    }
                    BinaryOp::Lt => {
                        return Some((ConstVal::Int(i128::from(l < r)), CTypeArena::INT));
                    }
                    BinaryOp::Le => {
                        return Some((ConstVal::Int(i128::from(l <= r)), CTypeArena::INT));
                    }
                    BinaryOp::Gt => {
                        return Some((ConstVal::Int(i128::from(l > r)), CTypeArena::INT));
                    }
                    BinaryOp::Ge => {
                        return Some((ConstVal::Int(i128::from(l >= r)), CTypeArena::INT));
                    }
                    BinaryOp::LogAnd | BinaryOp::LogOr => return None,
                };
                Some((self.cast_const_val(ConstVal::Int(val), common), common))
            }
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                let (cv, _) = self.eval_null_ptr_int_const(cond, next)?;
                if cv.is_nonzero() {
                    match then_expr {
                        Some(t) => self.eval_null_ptr_int_const(t, next),
                        None => Some((cv, CTypeArena::INT)),
                    }
                } else {
                    self.eval_null_ptr_int_const(else_expr, next)
                }
            }
            _ => None,
        }
    }

    pub(super) fn is_null_ptr_const(&mut self, expr: &Expr) -> bool {
        if !self.enter_depth(&expr.span) {
            return false;
        }
        let res = match &expr.kind {
            ExprKind::Nullptr => true,
            ExprKind::Int(i) => i.value == 0,
            ExprKind::Paren(inner) => self.is_null_ptr_const(inner),
            ExprKind::Cast(tn, inner) => {
                let raw_t = self.resolve_type_name(tn);
                let t = self.types.unqual(raw_t);
                if matches!(self.types.get(t).kind, CTypeKind::Ptr(p) if matches!(self.types.get(p).kind, CTypeKind::Void))
                {
                    self.is_null_ptr_const(inner)
                } else if self.types.is_int(t) {
                    self.eval_null_ptr_int_const(expr, 0)
                        .is_some_and(|(v, _)| v.as_i128() == Some(0))
                } else {
                    false
                }
            }
            _ => self
                .eval_null_ptr_int_const(expr, 0)
                .is_some_and(|(v, ty)| self.types.is_int(ty) && v.as_i128() == Some(0)),
        };
        self.leave_depth();
        res
    }
}

pub(super) fn string_code_unit_count(parts: &[crate::c_v2::StringLit]) -> u64 {
    let prefix = parts
        .iter()
        .find(|p| p.prefix != crate::c_v2::StringPrefix::None)
        .map(|p| p.prefix)
        .unwrap_or(crate::c_v2::StringPrefix::None);
    let mut total = 0u64;
    for part in parts {
        match prefix {
            crate::c_v2::StringPrefix::None | crate::c_v2::StringPrefix::U8 => {
                total += part.bytes.len() as u64;
            }
            crate::c_v2::StringPrefix::U16 => {
                let mut rest = part.bytes.as_slice();
                while !rest.is_empty() {
                    match std::str::from_utf8(rest) {
                        Ok(s) => {
                            total += s.chars().map(|c| c.len_utf16() as u64).sum::<u64>();
                            break;
                        }
                        Err(e) => {
                            let valid = e.valid_up_to();
                            if valid > 0 {
                                if let Ok(s) = std::str::from_utf8(&rest[..valid]) {
                                    total += s.chars().map(|c| c.len_utf16() as u64).sum::<u64>();
                                }
                            }
                            let skip = e.error_len().unwrap_or(1).max(1);
                            total += skip as u64;
                            rest = &rest[(valid + skip).min(rest.len())..];
                        }
                    }
                }
            }
            crate::c_v2::StringPrefix::L | crate::c_v2::StringPrefix::U32 => {
                let mut rest = part.bytes.as_slice();
                while !rest.is_empty() {
                    match std::str::from_utf8(rest) {
                        Ok(s) => {
                            total += s.chars().count() as u64;
                            break;
                        }
                        Err(e) => {
                            let valid = e.valid_up_to();
                            if valid > 0 {
                                if let Ok(s) = std::str::from_utf8(&rest[..valid]) {
                                    total += s.chars().count() as u64;
                                }
                            }
                            let skip = e.error_len().unwrap_or(1).max(1);
                            total += skip as u64;
                            rest = &rest[(valid + skip).min(rest.len())..];
                        }
                    }
                }
            }
        }
    }
    total
}

pub(crate) fn nan_tag_from_expr(expr: Option<&Expr>) -> Option<String> {
    let mut cur = expr?;
    while let ExprKind::Paren(inner) = &cur.kind {
        cur = inner;
    }
    let ExprKind::Str(parts) = &cur.kind else {
        return None;
    };
    let mut bytes = Vec::new();
    for p in parts {
        bytes.extend_from_slice(&p.bytes);
    }
    std::str::from_utf8(&bytes).ok().map(str::to_owned)
}

pub(crate) fn parse_nan_payload_tag(tag: &str) -> Option<u64> {
    if tag.is_empty() {
        return Some(0);
    }
    if !tag.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    if let Some(hex) = tag.strip_prefix("0x").or_else(|| tag.strip_prefix("0X")) {
        (!hex.is_empty())
            .then(|| u64::from_str_radix(hex, 16).ok())
            .flatten()
    } else if let Some(oct) = tag.strip_prefix('0') {
        if oct.is_empty() {
            Some(0)
        } else {
            u64::from_str_radix(oct, 8).ok()
        }
    } else {
        tag.parse::<u64>().ok()
    }
}

pub(crate) fn classify_c_type(types: &CTypeArena, ty: TypeId) -> i128 {
    match types.get(ty).kind {
        CTypeKind::Void | CTypeKind::VaList | CTypeKind::OpaqueBuiltin(_) | CTypeKind::Error => 0,
        CTypeKind::Char
        | CTypeKind::SChar
        | CTypeKind::UChar
        | CTypeKind::Short
        | CTypeKind::UShort
        | CTypeKind::Int
        | CTypeKind::UInt
        | CTypeKind::Long
        | CTypeKind::ULong
        | CTypeKind::LLong
        | CTypeKind::ULLong
        | CTypeKind::Int128
        | CTypeKind::UInt128
        | CTypeKind::Enum(_)
        | CTypeKind::BitInt { .. } => 1,
        CTypeKind::Bool => 4,
        CTypeKind::Ptr(_) | CTypeKind::Array { .. } | CTypeKind::Func { .. } => 5,
        CTypeKind::Float | CTypeKind::Double | CTypeKind::LongDouble | CTypeKind::Float128 => 8,
        CTypeKind::ComplexFloat | CTypeKind::ComplexDouble | CTypeKind::ComplexLongDouble => 9,
        CTypeKind::Record(rid) => match types.record(rid).kind {
            crate::c_v2::RecordKind::Struct => 12,
            crate::c_v2::RecordKind::Union => 13,
        },
    }
}

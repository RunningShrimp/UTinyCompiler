//! Expression type checking, lvalue/decay rules, operators, calls, builtins, and `_Generic`.

use std::collections::{BTreeMap, BTreeSet};

use utiny_base::diagnostic::Diagnostic;

use crate::c_v2::span::CSpan;
use utiny_frontend_kit::diag::{bind_error, did_you_mean_message, type_error};

use crate::c_v2::types::{CTypeArena, CTypeKind, TypeId};
use crate::c_v2::{
    AssignOp, BinaryOp, BlockItem, Expr, ExprKind, OffsetofStep, RecordKind, Stmt, UnaryOp,
};

use super::const_eval::string_code_unit_count;
use super::{BreakTarget, ConstVal, Sema, SymbolId, SymbolKind, SymbolStorage};

impl<'a> Sema<'a> {
    // ========================================================================
    // Expressions & type checking
    // ========================================================================

    pub(super) fn check_expr_decayed(&mut self, expr: &Expr) -> TypeId {
        let ty = self.check_expr_raw(expr);
        self.types.decay(ty)
    }

    pub(super) fn check_expr_raw(&mut self, expr: &Expr) -> TypeId {
        if !self.enter_depth(&expr.span) {
            return self.set_expr_type(expr, CTypeArena::ERROR);
        }
        let ty = self.check_expr_inner(expr);
        self.leave_depth();
        self.set_expr_type(expr, ty)
    }

    fn check_expr_inner(&mut self, expr: &Expr) -> TypeId {
        match &expr.kind {
            ExprKind::Error => CTypeArena::ERROR,
            ExprKind::Ident(name) => self.resolve_ident_expr(name, expr),
            ExprKind::Int(lit) => self.int_lit_type(lit),
            ExprKind::Float(lit) => match lit.suffix {
                crate::c_v2::FloatSuffix::Float | crate::c_v2::FloatSuffix::Float32 => {
                    CTypeArena::FLOAT
                }
                crate::c_v2::FloatSuffix::LongDouble => CTypeArena::LONG_DOUBLE,
                crate::c_v2::FloatSuffix::Float128 => CTypeArena::FLOAT128,
                _ => CTypeArena::DOUBLE,
            },
            ExprKind::Char(ch) => match ch.prefix {
                crate::c_v2::StringPrefix::L => self.types.wchar_type(),
                crate::c_v2::StringPrefix::U16 => CTypeArena::USHORT,
                crate::c_v2::StringPrefix::U32 => CTypeArena::UINT,
                _ => CTypeArena::INT,
            },
            ExprKind::Str(parts) => {
                let len = string_code_unit_count(parts) + 1;
                let elem = match parts.first().map(|p| p.prefix) {
                    Some(crate::c_v2::StringPrefix::L) => self.types.wchar_type(),
                    Some(crate::c_v2::StringPrefix::U16) => CTypeArena::USHORT,
                    Some(crate::c_v2::StringPrefix::U32) => CTypeArena::UINT,
                    _ => CTypeArena::CHAR,
                };
                self.types.array_of(elem, Some(len))
            }
            ExprKind::Bool(_) => CTypeArena::BOOL,
            ExprKind::Nullptr => CTypeArena::VOID_PTR,
            ExprKind::LabelAddr(_) => CTypeArena::VOID_PTR,
            ExprKind::Paren(inner) => self.check_expr_raw(inner),
            ExprKind::Unary(op, operand) => self.check_unary(*op, operand, &expr.span),
            ExprKind::PostInc(operand) | ExprKind::PostDec(operand) => {
                let ty = self.check_expr_raw(operand);
                if self.reject_opaque_builtin(ty, "increment/decrement", &operand.span)
                    || self.reject_opaque_builtin_pointee(
                        ty,
                        "pointer increment/decrement",
                        &operand.span,
                    )
                {
                    return CTypeArena::ERROR;
                }
                self.check_modifiable(ty, &operand.span);
                if self.unevaluated_depth == 0 {
                    self.invalidate_const_expr_target(operand);
                }
                self.types.unqual(ty)
            }
            ExprKind::Binary(op, lhs, rhs) => self.check_binary(*op, lhs, rhs),
            ExprKind::Assign(op, lhs, rhs) => self.check_assign(*op, lhs, rhs, &expr.span),
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                let cond_ty = self.check_expr_decayed(cond);
                let cond_bad = self.reject_opaque_builtin(cond_ty, "condition", &cond.span);
                let const_cond = self.eval_const_bool(cond);
                let mut then_non_null = BTreeSet::new();
                let mut else_non_null = BTreeSet::new();
                self.non_null_syms_for_branch(cond, true, &mut then_non_null);
                self.non_null_syms_for_branch(cond, false, &mut else_non_null);
                let before_null = self.null_ptr_locals.clone();
                let (lt, rt, final_null) = match const_cond {
                    Some(true) => {
                        for s in &then_non_null {
                            self.null_ptr_locals.remove(s);
                        }
                        let lt = match then_expr {
                            Some(t) => self.check_expr_decayed(t),
                            None => {
                                let ct = self.expr_type_or_check(cond);
                                self.types.decay(ct)
                            }
                        };
                        let after_then_null = self.null_ptr_locals.clone();
                        let rt = self.with_unevaluated(|s| s.check_expr_decayed(else_expr));
                        (lt, rt, after_then_null)
                    }
                    Some(false) => {
                        let lt = match then_expr {
                            Some(t) => self.with_unevaluated(|s| s.check_expr_decayed(t)),
                            None => {
                                let ct = self.expr_type_or_check(cond);
                                self.types.decay(ct)
                            }
                        };
                        self.null_ptr_locals = before_null;
                        for s in &else_non_null {
                            self.null_ptr_locals.remove(s);
                        }
                        let rt = self.check_expr_decayed(else_expr);
                        (lt, rt, self.null_ptr_locals.clone())
                    }
                    None => {
                        for s in &then_non_null {
                            self.null_ptr_locals.remove(s);
                        }
                        let lt = match then_expr {
                            Some(t) => self.check_expr_decayed(t),
                            None => {
                                let ct = self.expr_type_or_check(cond);
                                self.types.decay(ct)
                            }
                        };
                        let after_then_null = self.null_ptr_locals.clone();
                        self.null_ptr_locals = before_null;
                        for s in &else_non_null {
                            self.null_ptr_locals.remove(s);
                        }
                        let rt = self.check_expr_decayed(else_expr);
                        let merged = after_then_null
                            .intersection(&self.null_ptr_locals)
                            .copied()
                            .collect();
                        (lt, rt, merged)
                    }
                };
                self.null_ptr_locals = final_null;
                if cond_bad
                    || self.reject_opaque_builtin(lt, "conditional operand", &expr.span)
                    || self.reject_opaque_builtin(rt, "conditional operand", &expr.span)
                {
                    return CTypeArena::ERROR;
                }
                let then_is_npc = then_expr
                    .as_deref()
                    .is_some_and(|t| self.is_null_ptr_const(t));
                let else_is_npc = self.is_null_ptr_const(else_expr);
                self.merge_cond_types(lt, rt, then_is_npc, else_is_npc)
            }
            ExprKind::Comma(a, b) => {
                let _ = self.check_expr_raw(a);
                self.check_expr_decayed(b)
            }
            ExprKind::Cast(tn, inner) => {
                let ty = self.resolve_type_name(tn);
                let inner_ty = self.check_expr_raw(inner);
                if self.reject_opaque_builtin(ty, "cast target", &expr.span)
                    || self.reject_opaque_builtin(inner_ty, "cast operand", &expr.span)
                {
                    return CTypeArena::ERROR;
                }
                self.types.unqual(ty)
            }
            ExprKind::CompoundLiteral(tn, init) => {
                let ty = self.resolve_type_name(tn);
                let (completed, _) = self.check_initializer(ty, init, &expr.span, "");
                completed
            }
            ExprKind::Call(callee, args) => self.check_call(callee, args),
            ExprKind::Index(base, idx) => {
                let raw_bt = self.check_expr_raw(base);
                let bt = self.types.decay(raw_bt);
                let it = self.check_expr_decayed(idx);
                self.check_array_index_bounds(base, raw_bt, idx, false);
                if let CTypeKind::Ptr(elem) = self.types.get(bt).kind {
                    if self.reject_opaque_builtin_pointee(bt, "subscript", &expr.span) {
                        CTypeArena::ERROR
                    } else {
                        elem
                    }
                } else if let CTypeKind::Ptr(elem) = self.types.get(it).kind {
                    if self.reject_opaque_builtin_pointee(it, "subscript", &expr.span) {
                        CTypeArena::ERROR
                    } else {
                        elem
                    }
                } else {
                    CTypeArena::ERROR
                }
            }
            ExprKind::Member(base, field) => {
                let bt = self.check_expr_raw(base);
                self.check_member_access(bt, field, &expr.span)
            }
            ExprKind::PtrMember(base, field) => {
                let bt = self.check_expr_decayed(base);
                if self.unevaluated_depth == 0 && self.is_obvious_null_ptr(base) {
                    self.diags.push_boxed(type_error(
                        "E-CHECK-NULL-DEREF",
                        "dereference of null pointer",
                        self.to_source_span(base.span),
                        "check that the pointer is non-null before dereferencing",
                    ));
                }
                if let CTypeKind::Ptr(pointee) = self.types.get(bt).kind {
                    self.check_member_access(pointee, field, &expr.span)
                } else {
                    if !matches!(self.types.get(bt).kind, CTypeKind::Error) {
                        self.diags.push_boxed(type_error(
                            "E-TYPE-UNKNOWN-FIELD",
                            format!(
                                "member access `->{field}` requires a pointer to struct or union"
                            ),
                            self.to_source_span(expr.span),
                            "use `->` only on a pointer to a struct or union",
                        ));
                    }
                    CTypeArena::ERROR
                }
            }
            ExprKind::SizeofExpr(inner) => {
                let ty = self.with_unevaluated(|s| s.check_expr_raw(inner));
                self.reject_opaque_builtin(ty, "`sizeof`", &expr.span);
                if let Some(sz) = self.sizeof_for_expr(ty) {
                    self.const_values
                        .insert(expr.expr_id as u32, ConstVal::UInt(u128::from(sz)));
                }
                self.size_t_type()
            }
            ExprKind::SizeofType(tn) => {
                let ty = self.resolve_type_name(tn);
                if !self.reject_opaque_builtin(ty, "`sizeof`", &expr.span)
                    && !self.config.standard.is_gnu()
                    && matches!(self.types.get(ty).kind, CTypeKind::Void)
                {
                    self.emit_type_error(
                        "invalid application of `sizeof` to incomplete type `void`",
                        expr.span,
                        "pass a complete type to `sizeof` or compile in GNU mode",
                    );
                }
                if let Some(sz) = self.sizeof_for_expr(ty) {
                    self.const_values
                        .insert(expr.expr_id as u32, ConstVal::UInt(u128::from(sz)));
                }
                self.size_t_type()
            }
            ExprKind::AlignofExpr(inner) => {
                let ty = self.with_unevaluated(|s| s.check_expr_raw(inner));
                self.reject_opaque_builtin(ty, "`_Alignof`", &expr.span);
                if let Some(al) = self.alignof_for_expr(ty) {
                    self.const_values
                        .insert(expr.expr_id as u32, ConstVal::UInt(u128::from(al)));
                }
                self.size_t_type()
            }
            ExprKind::AlignofType(tn) => {
                let ty = self.resolve_type_name(tn);
                self.reject_opaque_builtin(ty, "`_Alignof`", &expr.span);
                if let Some(al) = self.alignof_for_expr(ty) {
                    self.const_values
                        .insert(expr.expr_id as u32, ConstVal::UInt(u128::from(al)));
                }
                self.size_t_type()
            }
            ExprKind::Generic {
                controlling,
                assocs,
            } => self.check_generic(expr.expr_id, controlling, assocs, &expr.span),
            ExprKind::StmtExpr(items) => {
                self.sym_scopes.push();
                self.tag_scopes.push();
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
                let mut last_ty = CTypeArena::VOID;
                for item in items {
                    match item {
                        BlockItem::Decl(d) => self.check_declaration(d, false),
                        BlockItem::StaticAssert(sa) => self.check_static_assert(sa),
                        BlockItem::LocalLabels(..) => {}
                        BlockItem::Stmt(s) => {
                            last_ty = self.check_stmt_expr_item(s);
                        }
                    }
                }
                if pushed_lbls {
                    self.local_label_scopes.pop();
                }
                self.tag_scopes.pop();
                self.sym_scopes.pop();
                last_ty
            }
            ExprKind::VaArg(ap, tn) => {
                let _ = self.check_expr_raw(ap);
                self.resolve_type_name(tn)
            }
            ExprKind::BitCast(tn, val) => {
                let src_ty = self.check_expr_raw(val);
                let dst_ty = self.resolve_type_name(tn);
                if !matches!(self.types.get(src_ty).kind, CTypeKind::Error)
                    && !matches!(self.types.get(dst_ty).kind, CTypeKind::Error)
                {
                    if let (Some(ss), Some(ds)) =
                        (self.sizeof_for_expr(src_ty), self.sizeof_for_expr(dst_ty))
                    {
                        if ss != ds {
                            self.emit_type_error(
                                format!(
                                    "`__builtin_bit_cast` size mismatch: source is {ss} bytes, target is {ds} bytes"
                                ),
                                expr.span,
                                "cast between types of identical size",
                            );
                            return CTypeArena::ERROR;
                        }
                    }
                }
                dst_ty
            }
            ExprKind::Offsetof(tn, steps) => {
                let mut cur_ty = self.resolve_type_name(tn);
                let mut const_off: u64 = 0;
                let mut all_const = true;
                let mut valid = true;
                for step in steps {
                    match step {
                        OffsetofStep::Field(name) => {
                            if !valid {
                                continue;
                            }
                            let CTypeKind::Record(rid) = self.types.get(cur_ty).kind else {
                                valid = false;
                                continue;
                            };
                            let Some(found) = self.types.lookup_field(rid, name) else {
                                valid = false;
                                continue;
                            };
                            if found.bit_width.is_some() {
                                self.emit_type_error(
                                    format!("cannot compute offset of bit-field `{name}`"),
                                    expr.span,
                                    "`offsetof` cannot be applied to bit-field members",
                                );
                                valid = false;
                                continue;
                            }
                            if all_const {
                                match const_off.checked_add(found.byte_offset) {
                                    Some(next) => const_off = next,
                                    None => valid = false,
                                }
                            }
                            cur_ty = found.ty;
                        }
                        OffsetofStep::Index(idx_expr) => {
                            let _ = self.check_expr_raw(idx_expr);
                            if !valid {
                                continue;
                            }
                            let CTypeKind::Array { elem, .. } = self.types.get(cur_ty).kind else {
                                valid = false;
                                continue;
                            };
                            if let Some(idx) =
                                self.eval_const_expr(idx_expr).and_then(|v| v.as_u64())
                            {
                                if all_const {
                                    match self
                                        .types
                                        .sizeof(elem)
                                        .and_then(|sz| sz.checked_mul(idx))
                                        .and_then(|delta| const_off.checked_add(delta))
                                    {
                                        Some(next) => const_off = next,
                                        None => valid = false,
                                    }
                                }
                            } else {
                                all_const = false;
                            }
                            cur_ty = elem;
                        }
                    }
                }
                if all_const && valid {
                    self.const_values
                        .insert(expr.expr_id as u32, ConstVal::UInt(u128::from(const_off)));
                }
                self.size_t_type()
            }
            ExprKind::TypesCompatibleP(t1, t2) => {
                let raw_a = self.resolve_type_name(t1);
                let raw_b = self.resolve_type_name(t2);
                let a = self.unqual_for_types_compat(raw_a);
                let b = self.unqual_for_types_compat(raw_b);
                let res = i128::from(self.types.types_compatible(a, b));
                self.const_values
                    .insert(expr.expr_id as u32, ConstVal::Int(res));
                CTypeArena::INT
            }
            ExprKind::ChooseExpr(cond, a, b) => match self.eval_const_expr(cond) {
                None => {
                    self.diags.push_boxed(bind_error(
                        "E-C-CONST",
                        "first argument to `__builtin_choose_expr` must be a constant expression",
                        self.to_source_span(cond.span),
                        "use an integer constant expression as the condition",
                    ));
                    CTypeArena::ERROR
                }
                Some(v) if v.is_nonzero() => self.check_expr_raw(a),
                Some(_) => self.check_expr_raw(b),
            },
        }
    }

    fn check_stmt_expr_item(&mut self, stmt: &Stmt) -> TypeId {
        match stmt {
            Stmt::Expr(Some(e), _) => self.check_expr_raw(e),
            Stmt::Label(_, _, inner, _) => self.check_stmt_expr_item(inner),
            Stmt::Case {
                low, high, stmt, ..
            } => {
                let _ = self.eval_const_expr(low);
                if let Some(h) = high {
                    let _ = self.eval_const_expr(h);
                }
                self.check_stmt_expr_item(stmt)
            }
            Stmt::Default(inner, _) => self.check_stmt_expr_item(inner),
            other => {
                self.check_stmt(other, true);
                CTypeArena::VOID
            }
        }
    }

    pub(super) fn size_t_type(&self) -> TypeId {
        if self.config.target.pointer_width >= 8 {
            CTypeArena::ULONG
        } else {
            CTypeArena::UINT
        }
    }

    pub(super) fn int_lit_type(&self, lit: &crate::c_v2::IntLit) -> TypeId {
        let lp64 = self.config.target.pointer_width >= 8;
        let long_max = if lp64 {
            i64::MAX as u128
        } else {
            i32::MAX as u128
        };
        let ulong_max = if lp64 {
            u64::MAX as u128
        } else {
            u32::MAX as u128
        };
        let is_non_decimal = lit.is_non_decimal;
        let v = lit.value;
        if lit.unsigned {
            if lit.long_count >= 2 {
                if v <= u64::MAX as u128 {
                    CTypeArena::ULLONG
                } else {
                    CTypeArena::UINT128
                }
            } else if lit.long_count == 1 {
                if v <= ulong_max {
                    CTypeArena::ULONG
                } else if v <= u64::MAX as u128 {
                    CTypeArena::ULLONG
                } else {
                    CTypeArena::UINT128
                }
            } else if v <= u32::MAX as u128 {
                CTypeArena::UINT
            } else if v <= ulong_max {
                CTypeArena::ULONG
            } else if v <= u64::MAX as u128 {
                CTypeArena::ULLONG
            } else {
                CTypeArena::UINT128
            }
        } else if lit.long_count >= 2 {
            if v <= i64::MAX as u128 {
                CTypeArena::LLONG
            } else if is_non_decimal && v <= u64::MAX as u128 {
                CTypeArena::ULLONG
            } else {
                CTypeArena::INT128
            }
        } else if lit.long_count == 1 {
            if v <= long_max {
                CTypeArena::LONG
            } else if is_non_decimal && v <= ulong_max {
                CTypeArena::ULONG
            } else if v <= i64::MAX as u128 {
                CTypeArena::LLONG
            } else if is_non_decimal && v <= u64::MAX as u128 {
                CTypeArena::ULLONG
            } else {
                CTypeArena::INT128
            }
        } else if v <= i32::MAX as u128 {
            CTypeArena::INT
        } else if is_non_decimal && v <= u32::MAX as u128 {
            CTypeArena::UINT
        } else if v <= long_max {
            CTypeArena::LONG
        } else if is_non_decimal && v <= ulong_max {
            CTypeArena::ULONG
        } else if v <= i64::MAX as u128 {
            CTypeArena::LLONG
        } else if is_non_decimal && v <= u64::MAX as u128 {
            CTypeArena::ULLONG
        } else {
            CTypeArena::INT128
        }
    }

    pub(super) fn char_lit_val(&self, ch: &crate::c_v2::CharLit) -> (ConstVal, TypeId) {
        match ch.prefix {
            crate::c_v2::StringPrefix::L => {
                let ty = self.types.wchar_type();
                (
                    self.cast_const_val(ConstVal::UInt(u128::from(ch.value)), ty),
                    ty,
                )
            }
            crate::c_v2::StringPrefix::U16 => (
                ConstVal::UInt(u128::from(ch.value & 0xffff)),
                CTypeArena::USHORT,
            ),
            crate::c_v2::StringPrefix::U32 => {
                (ConstVal::UInt(u128::from(ch.value)), CTypeArena::UINT)
            }
            crate::c_v2::StringPrefix::U8 => {
                (ConstVal::Int(i128::from(ch.value & 0xff)), CTypeArena::INT)
            }
            crate::c_v2::StringPrefix::None => {
                // Single-byte narrow char literal is signed when target `char` is signed (P2 #32).
                let v = if ch.value <= 0xff && !self.config.char_unsigned {
                    i128::from((ch.value as u8) as i8)
                } else {
                    i128::from(ch.value as i32)
                };
                (ConstVal::Int(v), CTypeArena::INT)
            }
        }
    }

    fn expr_type_or_check(&mut self, expr: &Expr) -> TypeId {
        self.expr_types
            .get(expr.expr_id)
            .copied()
            .filter(|&t| t != CTypeArena::ERROR)
            .unwrap_or_else(|| self.check_expr_decayed(expr))
    }

    fn resolve_ident_expr(&mut self, name: &str, expr: &Expr) -> TypeId {
        self.resolve_ident_mode(name, expr, true)
    }

    pub(super) fn resolve_ident_mode(&mut self, name: &str, expr: &Expr, is_read: bool) -> TypeId {
        if self.in_function && matches!(name, "__func__" | "__FUNCTION__" | "__PRETTY_FUNCTION__") {
            let cc = self.types.qualify(CTypeArena::CHAR, true, false, false);
            return self.types.ptr_to(cc);
        }
        if let Some(&sym_id) = self.sym_scopes.lookup(name) {
            self.symbols[sym_id.0 as usize].referenced = true;
            self.set_expr_symbol(expr, sym_id);
            if self.deprecated_syms.contains(&sym_id) {
                self.emit_warning(
                    "W-C23-DEPRECATED",
                    format!("use of deprecated symbol `{name}`"),
                    expr.span,
                    "migrate away from the deprecated symbol",
                );
            }
            if is_read && self.in_function && self.unevaluated_depth == 0 {
                let sym = &self.symbols[sym_id.0 as usize];
                if !sym.is_file_scope
                    && sym.kind == SymbolKind::Var
                    && sym.storage != SymbolStorage::Static
                    && sym.storage != SymbolStorage::Extern
                    && !self.initialized_locals.contains(&sym_id)
                    && !self.poisoned_locals.contains(&sym_id)
                {
                    let decl_span = sym.span.clone();
                    let enclosing_loop_writes = self.break_stack.iter().any(|t| {
                        matches!(t, BreakTarget::Loop { pure_writes, .. } if pure_writes.contains(&sym_id))
                    });
                    let can_reach_via_backedge =
                        enclosing_loop_writes || (self.fn_has_goto && self.seen_label_in_fn);
                    let is_definite = !self.fn_pure_written_or_addr_taken.contains(&sym_id)
                        || (!self.written_locals.contains(&sym_id)
                            && !self.addr_taken_locals.contains(&sym_id)
                            && !can_reach_via_backedge);
                    let mut diag = if is_definite || !self.config.standard.is_gnu() {
                        Diagnostic::user_source_with_span(
                            "E-CHECK-UNINIT-READ",
                            "type_check",
                            format!("read of uninitialized local variable `{name}`"),
                            self.to_source_span(expr.span),
                            "initialize the variable on all paths before reading it",
                        )
                    } else {
                        Diagnostic::warning_with_span(
                            "W-CHECK-MAYBE-UNINIT",
                            "type_check",
                            format!("variable `{name}` may be uninitialized on this path"),
                            self.to_source_span(expr.span),
                            "initialize the variable on all paths before reading it",
                        )
                    };
                    diag.related.push(utiny_base::diagnostic::RelatedSpan::new(
                        decl_span.file,
                        decl_span.start,
                        decl_span.end,
                        format!("variable `{name}` declared here without initializer"),
                    ));
                    self.diags.push_boxed(diag);
                    // Avoid cascading duplicate uninit reports for the same variable.
                    self.initialized_locals.insert(sym_id);
                }
                self.read_locals.insert(sym_id);
            }
            if self.poisoned_locals.contains(&sym_id) {
                return CTypeArena::ERROR;
            }
            return self.symbols[sym_id.0 as usize].ty;
        }
        let suggestion = self.sym_scopes.find_similar_name(name).map(str::to_owned);
        let suffix = did_you_mean_message(suggestion.as_deref());
        let msg = if suffix.is_empty() {
            format!("use of undeclared identifier `{name}`")
        } else {
            format!("use of undeclared identifier `{name}`; {suffix}")
        };
        let help = if let Some(sim) = suggestion.as_deref() {
            format!("a similar name exists: `{sim}`")
        } else {
            "declare the identifier before referencing it".to_owned()
        };
        let mut diag = bind_error("E-C-UNDEF", msg, self.to_source_span(expr.span), help);
        if let Some(sim) = suggestion.as_deref() {
            if let Some(&sim_id) = self.sym_scopes.lookup(sim) {
                let s = &self.symbols[sim_id.0 as usize].span;
                diag.related.push(utiny_base::diagnostic::RelatedSpan::new(
                    s.file.clone(),
                    s.start,
                    s.end,
                    format!("`{sim}` declared here"),
                ));
            }
        }
        self.diags.push_boxed(diag);
        CTypeArena::ERROR
    }

    fn check_modifiable(&mut self, ty: TypeId, span: &CSpan) {
        match self.types.get(ty).kind {
            CTypeKind::Error => return,
            CTypeKind::Array { .. } => {
                self.emit_type_error(
                    "cannot modify expression of array type",
                    *span,
                    "arrays are not modifiable lvalues",
                );
                return;
            }
            CTypeKind::Func { .. } => {
                self.emit_type_error(
                    "cannot modify expression of function type",
                    *span,
                    "functions are not modifiable lvalues",
                );
                return;
            }
            _ => {}
        }
        if self.types.get(ty).is_const {
            self.diags.push_boxed(type_error(
                "E-TYPE-CONST-WRITE",
                "cannot assign to const-qualified object",
                self.to_source_span(*span),
                "remove `const` or assign to a non-const object",
            ));
        }
    }

    fn check_array_index_bounds(
        &mut self,
        base: &Expr,
        raw_bt: TypeId,
        idx: &Expr,
        allow_one_past_end: bool,
    ) {
        if let CTypeKind::Array {
            len: Some(arr_len), ..
        } = self.types.get(raw_bt).kind
            && let Some(cv) = self.eval_const_expr_quiet(idx)
            && let Some(iv) = cv.as_i128()
            && (iv < 0
                || if allow_one_past_end {
                    (iv as u128) > u128::from(arr_len)
                } else {
                    (iv as u128) >= u128::from(arr_len)
                })
        {
            let mut exempt = false;
            if self.config.standard.is_gnu() && iv >= 0 {
                let mut b = base;
                while let ExprKind::Paren(inner) = &b.kind {
                    b = inner;
                }
                let member_info = match &b.kind {
                    ExprKind::Member(rec_expr, field) => self
                        .expr_types
                        .get(rec_expr.expr_id)
                        .copied()
                        .map(|t| (self.types.unqual(t), field.as_str())),
                    ExprKind::PtrMember(rec_expr, field) => self
                        .expr_types
                        .get(rec_expr.expr_id)
                        .copied()
                        .and_then(|t| {
                            let pty = self.types.decay(t);
                            match self.types.get(pty).kind {
                                CTypeKind::Ptr(pointee) => {
                                    Some((self.types.unqual(pointee), field.as_str()))
                                }
                                _ => None,
                            }
                        }),
                    _ => None,
                };
                if let Some((rty, field)) = member_info
                    && let CTypeKind::Record(rid) = self.types.get(rty).kind
                {
                    let rec = self.types.record(rid);
                    exempt = match rec.kind {
                        RecordKind::Union => true,
                        RecordKind::Struct => {
                            arr_len <= 1
                                && rec
                                    .fields
                                    .last()
                                    .is_some_and(|lf| lf.name.as_deref() == Some(field))
                        }
                    };
                }
            }
            if self.unevaluated_depth == 0 && !exempt {
                self.diags.push_boxed(type_error(
                    "E-CHECK-ARRAY-BOUNDS",
                    format!("array index {iv} is out of bounds for array of length {arr_len}"),
                    self.to_source_span(idx.span),
                    format!("use an index in range `0..{}`", arr_len.saturating_sub(1)),
                ));
            }
        }
    }

    fn peek_lvalue_type_readonly(&self, expr: &Expr) -> Option<TypeId> {
        match &expr.kind {
            ExprKind::Paren(inner) => self.peek_lvalue_type_readonly(inner),
            ExprKind::Ident(name) => self
                .sym_scopes
                .lookup(name)
                .map(|&sid| self.symbols[sid.0 as usize].ty),
            ExprKind::Member(base, field) => {
                let bt = self.peek_lvalue_type_readonly(base)?;
                if let CTypeKind::Record(rid) = self.types.get(bt).kind {
                    self.types.lookup_field(rid, field).map(|f| f.ty)
                } else {
                    None
                }
            }
            ExprKind::Index(base, _) => {
                let bt = self.peek_lvalue_type_readonly(base)?;
                match self.types.get(bt).kind {
                    CTypeKind::Array { elem, .. } => Some(elem),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn check_addr_of_lvalue(&mut self, expr: &Expr, is_outermost: bool) -> TypeId {
        match &expr.kind {
            ExprKind::Paren(inner) => {
                let t = self.check_addr_of_lvalue(inner, is_outermost);
                self.set_expr_type(expr, t);
                t
            }
            ExprKind::Ident(name) => {
                let t = self.resolve_ident_mode(name, expr, false);
                self.set_expr_type(expr, t);
                if self.unevaluated_depth == 0
                    && let Some(&sym_id) = self.sym_scopes.lookup(name)
                {
                    self.initialized_locals.insert(sym_id);
                    self.read_locals.insert(sym_id);
                    self.null_ptr_locals.remove(&sym_id);
                    self.addr_taken_locals.insert(sym_id);
                    self.invalidate_const_local(sym_id);
                }
                t
            }
            ExprKind::Member(base, field) => {
                let bt = self.check_addr_of_lvalue(base, false);
                let ft = self.check_member_access(bt, field, &expr.span);
                self.set_expr_type(expr, ft);
                ft
            }
            ExprKind::Index(base, idx) => {
                let is_array_base = self
                    .peek_lvalue_type_readonly(base)
                    .is_some_and(|t| matches!(self.types.get(t).kind, CTypeKind::Array { .. }));
                let raw_bt = if is_array_base {
                    self.check_addr_of_lvalue(base, false)
                } else {
                    self.check_expr_raw(base)
                };
                let bt = self.types.decay(raw_bt);
                let it = self.check_expr_decayed(idx);
                self.check_array_index_bounds(base, raw_bt, idx, is_outermost);
                let elem_ty = if let CTypeKind::Ptr(elem) = self.types.get(bt).kind {
                    if self.reject_opaque_builtin_pointee(bt, "subscript", &expr.span) {
                        CTypeArena::ERROR
                    } else {
                        elem
                    }
                } else if let CTypeKind::Ptr(elem) = self.types.get(it).kind {
                    if self.reject_opaque_builtin_pointee(it, "subscript", &expr.span) {
                        CTypeArena::ERROR
                    } else {
                        elem
                    }
                } else {
                    CTypeArena::ERROR
                };
                self.set_expr_type(expr, elem_ty);
                elem_ty
            }
            _ => {
                if matches!(
                    expr.kind,
                    ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Char(_)
                ) {
                    self.diags.push_boxed(type_error(
                        "E-C11-LVALUE",
                        "cannot take the address of an rvalue",
                        self.to_source_span(expr.span),
                        "take the address of an addressable lvalue",
                    ));
                }
                let t = self.check_expr_raw(expr);
                self.set_expr_type(expr, t);
                t
            }
        }
    }

    fn check_unary(&mut self, op: UnaryOp, operand: &Expr, span: &CSpan) -> TypeId {
        match op {
            UnaryOp::PreInc | UnaryOp::PreDec => {
                let ty = self.check_expr_raw(operand);
                if self.reject_opaque_builtin(ty, "increment/decrement", &operand.span)
                    || self.reject_opaque_builtin_pointee(
                        ty,
                        "pointer increment/decrement",
                        &operand.span,
                    )
                {
                    return CTypeArena::ERROR;
                }
                self.check_modifiable(ty, &operand.span);
                if self.unevaluated_depth == 0 {
                    self.invalidate_const_expr_target(operand);
                }
                self.types.unqual(ty)
            }
            UnaryOp::AddrOf => {
                let ty = self.check_addr_of_lvalue(operand, true);
                if matches!(self.types.get(ty).kind, CTypeKind::Error) {
                    CTypeArena::ERROR
                } else {
                    self.types.ptr_to(ty)
                }
            }
            UnaryOp::Deref => {
                let ty = self.check_expr_decayed(operand);
                match self.types.get(ty).kind {
                    CTypeKind::Ptr(pointee) => {
                        if matches!(self.types.get(pointee).kind, CTypeKind::Void) {
                            if self.config.standard.is_gnu() {
                                pointee
                            } else {
                                self.diags.push_boxed(type_error(
                                    "E-TYPE-INCOMPLETE",
                                    "dereferencing pointer to incomplete type `void`",
                                    self.to_source_span(*span),
                                    "cast the `void*` to a pointer to a complete object type before dereferencing",
                                ));
                                CTypeArena::ERROR
                            }
                        } else {
                            if self.unevaluated_depth == 0 && self.is_obvious_null_ptr(operand) {
                                self.diags.push_boxed(type_error(
                                    "E-CHECK-NULL-DEREF",
                                    "dereference of null pointer",
                                    self.to_source_span(operand.span),
                                    "check that the pointer is non-null before dereferencing",
                                ));
                            }
                            pointee
                        }
                    }
                    CTypeKind::Error => CTypeArena::ERROR,
                    _ => {
                        self.diags.push_boxed(type_error(
                            "E-TYPE-OPERATOR",
                            "indirection requires pointer operand",
                            self.to_source_span(*span),
                            "dereference a pointer expression",
                        ));
                        CTypeArena::ERROR
                    }
                }
            }
            UnaryOp::Plus | UnaryOp::Minus => {
                let ty = self.check_expr_decayed(operand);
                if self.reject_opaque_builtin(ty, "unary arithmetic", span) {
                    CTypeArena::ERROR
                } else if self.types.is_int(ty) {
                    self.types.int_promote(ty)
                } else {
                    ty
                }
            }
            UnaryOp::RealPart | UnaryOp::ImagPart => {
                let ty = self.check_expr_decayed(operand);
                if self.reject_opaque_builtin(ty, "complex component operator", span) {
                    return CTypeArena::ERROR;
                }
                match self.types.get(ty).kind {
                    CTypeKind::ComplexFloat => CTypeArena::FLOAT,
                    CTypeKind::ComplexDouble => CTypeArena::DOUBLE,
                    CTypeKind::ComplexLongDouble => CTypeArena::LONG_DOUBLE,
                    _ => ty,
                }
            }
            UnaryOp::BitNot => {
                let ty = self.check_expr_decayed(operand);
                if self.reject_opaque_builtin(ty, "bitwise not", span) {
                    CTypeArena::ERROR
                } else if self.types.is_int(ty) {
                    self.types.int_promote(ty)
                } else {
                    ty
                }
            }
            UnaryOp::LogNot => {
                let ty = self.check_expr_decayed(operand);
                if self.reject_opaque_builtin(ty, "logical not", span) {
                    CTypeArena::ERROR
                } else {
                    CTypeArena::INT
                }
            }
        }
    }

    fn check_binary(&mut self, op: BinaryOp, lhs: &Expr, rhs: &Expr) -> TypeId {
        let lt = self.check_expr_decayed(lhs);
        let short_circuit = match op {
            BinaryOp::LogAnd => self.eval_const_bool(lhs) == Some(false),
            BinaryOp::LogOr => self.eval_const_bool(lhs) == Some(true),
            _ => false,
        };
        let saved_null = if matches!(op, BinaryOp::LogAnd | BinaryOp::LogOr) {
            let saved = self.null_ptr_locals.clone();
            let mut non_null = BTreeSet::new();
            self.non_null_syms_for_branch(lhs, op == BinaryOp::LogAnd, &mut non_null);
            for s in &non_null {
                self.null_ptr_locals.remove(s);
            }
            let before_rhs = self.null_ptr_locals.clone();
            Some((saved, before_rhs))
        } else {
            None
        };
        let rt = if short_circuit {
            self.with_unevaluated(|s| s.check_expr_decayed(rhs))
        } else {
            self.check_expr_decayed(rhs)
        };
        if let Some((mut saved, before_rhs)) = saved_null {
            let after_rhs = &self.null_ptr_locals;
            saved.retain(|s| !before_rhs.contains(s) || after_rhs.contains(s));
            self.null_ptr_locals = saved;
        }
        if matches!(self.types.get(lt).kind, CTypeKind::Error)
            || matches!(self.types.get(rt).kind, CTypeKind::Error)
        {
            return CTypeArena::ERROR;
        }
        if self.reject_opaque_builtin(lt, "binary operator", &lhs.span)
            || self.reject_opaque_builtin(rt, "binary operator", &rhs.span)
        {
            return CTypeArena::ERROR;
        }
        if matches!(
            op,
            BinaryOp::Lt | BinaryOp::Gt | BinaryOp::Le | BinaryOp::Ge
        ) {
            let l_complex = matches!(
                self.types.get(lt).kind,
                CTypeKind::ComplexFloat | CTypeKind::ComplexDouble | CTypeKind::ComplexLongDouble
            );
            let r_complex = matches!(
                self.types.get(rt).kind,
                CTypeKind::ComplexFloat | CTypeKind::ComplexDouble | CTypeKind::ComplexLongDouble
            );
            if l_complex || r_complex {
                self.emit_type_error(
                    "ordered relational comparison is invalid on `_Complex` operands",
                    lhs.span,
                    "compare `__real__` and `__imag__` components individually",
                );
                return CTypeArena::ERROR;
            }
        }
        if matches!(op, BinaryOp::Div | BinaryOp::Rem) && self.types.is_int(rt) {
            if let Some(cv) = self.eval_const_expr_quiet(rhs) {
                if cv.as_i128() == Some(0) {
                    self.diags.push_boxed(type_error(
                        "E-CHECK-DIV-ZERO",
                        "division or remainder by zero",
                        self.to_source_span(rhs.span),
                        "ensure the divisor is non-zero",
                    ));
                }
            }
        }
        if matches!(
            op,
            BinaryOp::Lt | BinaryOp::Gt | BinaryOp::Le | BinaryOp::Ge | BinaryOp::Eq | BinaryOp::Ne
        ) && self.types.is_int(lt)
            && self.types.is_int(rt)
        {
            let ls = self.types.is_signed_int(lt);
            let rs = self.types.is_signed_int(rt);
            if ls != rs {
                let lhs_nonneg_lit = self
                    .eval_const_expr_quiet(lhs)
                    .and_then(|v| v.as_i128())
                    .is_some_and(|v| v >= 0);
                let rhs_nonneg_lit = self
                    .eval_const_expr_quiet(rhs)
                    .and_then(|v| v.as_i128())
                    .is_some_and(|v| v >= 0);
                let lit_exempt = (ls && lhs_nonneg_lit && !rs) || (rs && rhs_nonneg_lit && !ls);
                if !lit_exempt {
                    self.emit_warning(
                        "W-C11-SIGN-COMPARE",
                        "comparison of integer expressions with different signedness",
                        lhs.span,
                        "cast both operands explicitly to the same signedness",
                    );
                }
            }
        }
        if matches!(op, BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul)
            && self.types.is_int(lt)
            && self.types.is_int(rt)
            && self.types.is_signed_int(lt)
            && self.types.is_signed_int(rt)
        {
            let lu = self.types.unqual(lt);
            let ru = self.types.unqual(rt);
            let l_is_32 = matches!(self.types.get(lu).kind, CTypeKind::Int);
            let r_is_32 = matches!(self.types.get(ru).kind, CTypeKind::Int);
            if l_is_32 && r_is_32 {
                if let (Some(lv), Some(rv)) = (
                    self.eval_const_expr_quiet(lhs).and_then(|v| v.as_i128()),
                    self.eval_const_expr_quiet(rhs).and_then(|v| v.as_i128()),
                ) {
                    let full = match op {
                        BinaryOp::Add => lv.checked_add(rv),
                        BinaryOp::Sub => lv.checked_sub(rv),
                        BinaryOp::Mul => lv.checked_mul(rv),
                        _ => None,
                    };
                    if let Some(res) = full {
                        if res > i32::MAX as i128 || res < i32::MIN as i128 {
                            self.diags.push_boxed(type_error(
                                "E-CHECK-CONST-OVERFLOW",
                                format!("constant signed integer arithmetic overflow ({res})"),
                                self.to_source_span(lhs.span),
                                "use a wider integer type or reduce the constant operands",
                            ));
                        }
                    }
                }
            }
        }
        match op {
            BinaryOp::Lt
            | BinaryOp::Gt
            | BinaryOp::Le
            | BinaryOp::Ge
            | BinaryOp::Eq
            | BinaryOp::Ne
            | BinaryOp::LogAnd
            | BinaryOp::LogOr => CTypeArena::INT,
            BinaryOp::Shl | BinaryOp::Shr => self.types.int_promote(lt),
            BinaryOp::Add => {
                if self.types.is_ptr(lt) && self.types.is_ptr(rt) {
                    self.diags.push_boxed(type_error(
                        "E-TYPE-PTR-ARITH",
                        "invalid operands to binary `+` (cannot add two pointers)",
                        self.to_source_span(lhs.span),
                        "pointer addition requires one pointer and one integer operand",
                    ));
                    CTypeArena::ERROR
                } else if self.types.is_ptr(lt) {
                    if self.reject_opaque_builtin_pointee(lt, "pointer arithmetic", &lhs.span) {
                        CTypeArena::ERROR
                    } else {
                        lt
                    }
                } else if self.types.is_ptr(rt) {
                    if self.reject_opaque_builtin_pointee(rt, "pointer arithmetic", &rhs.span) {
                        CTypeArena::ERROR
                    } else {
                        rt
                    }
                } else {
                    self.types.usual_arith(lt, rt)
                }
            }
            BinaryOp::Sub => {
                if self.types.is_ptr(lt) && self.types.is_ptr(rt) {
                    if self.reject_opaque_builtin_pointee(lt, "pointer subtraction", &lhs.span)
                        || self.reject_opaque_builtin_pointee(rt, "pointer subtraction", &rhs.span)
                    {
                        CTypeArena::ERROR
                    } else if self.config.target.pointer_width >= 8 {
                        CTypeArena::LONG
                    } else {
                        CTypeArena::INT
                    }
                } else if self.types.is_ptr(lt) {
                    if self.reject_opaque_builtin_pointee(lt, "pointer arithmetic", &lhs.span) {
                        CTypeArena::ERROR
                    } else {
                        lt
                    }
                } else {
                    self.types.usual_arith(lt, rt)
                }
            }
            _ => self.types.usual_arith(lt, rt),
        }
    }

    fn reject_opaque_builtin_pointee(&mut self, ty: TypeId, context: &str, span: &CSpan) -> bool {
        let unq = self.types.unqual(ty);
        match self.types.get(unq).kind {
            CTypeKind::Ptr(inner) | CTypeKind::Array { elem: inner, .. } => {
                self.reject_opaque_builtin(inner, context, span)
            }
            _ => false,
        }
    }

    fn member_write_root_sym(&self, mut expr: &Expr) -> Option<SymbolId> {
        let mut saw_member = false;
        loop {
            match &expr.kind {
                ExprKind::Paren(inner) => expr = inner,
                ExprKind::Member(base, _) => {
                    saw_member = true;
                    expr = base;
                }
                ExprKind::Ident(name) if saw_member => {
                    return self.sym_scopes.lookup(name).copied();
                }
                _ => return None,
            }
        }
    }

    fn check_member_write_lhs(&mut self, expr: &Expr) -> TypeId {
        let ty = match &expr.kind {
            ExprKind::Paren(inner) => self.check_member_write_lhs(inner),
            ExprKind::Ident(name) => self.resolve_ident_mode(name, expr, false),
            ExprKind::Member(base, field) => {
                let bt = self.check_member_write_lhs(base);
                self.check_member_access(bt, field, &expr.span)
            }
            _ => unreachable!("guarded by member_write_root_sym"),
        };
        self.set_expr_type(expr, ty);
        ty
    }

    fn check_assign(&mut self, op: AssignOp, lhs: &Expr, rhs: &Expr, span: &CSpan) -> TypeId {
        let mut parens = Vec::new();
        let mut target = lhs;
        while let ExprKind::Paren(inner) = &target.kind {
            parens.push(target);
            target = inner;
        }
        let mut member_write_sym = None;
        let lt = if op == AssignOp::Assign {
            if let ExprKind::Ident(name) = &target.kind {
                let t = self.resolve_ident_mode(name, target, false);
                self.set_expr_type(target, t);
                for p in &parens {
                    self.set_expr_type(p, t);
                }
                t
            } else if let Some(sym_id) = self.member_write_root_sym(target) {
                member_write_sym = Some(sym_id);
                self.check_member_write_lhs(lhs)
            } else {
                self.check_expr_raw(lhs)
            }
        } else {
            self.check_expr_raw(lhs)
        };
        let rt = self.check_expr_decayed(rhs);
        if matches!(self.types.get(lt).kind, CTypeKind::Error) {
            return CTypeArena::ERROR;
        }
        self.check_modifiable(lt, &lhs.span);
        if op == AssignOp::Assign {
            let _ = self.check_assignable(lt, rt, rhs, span);
        } else if self.reject_opaque_builtin(lt, "compound assignment", span)
            || self.reject_opaque_builtin(rt, "compound assignment", span)
            || (matches!(op, AssignOp::Add | AssignOp::Sub)
                && self.reject_opaque_builtin_pointee(lt, "pointer arithmetic", &lhs.span))
        {
            return CTypeArena::ERROR;
        }
        if let ExprKind::Ident(name) = &target.kind {
            if let Some(&sym_id) = self.sym_scopes.lookup(name) {
                self.initialized_locals.insert(sym_id);
                self.written_locals.insert(sym_id);
                if self.unevaluated_depth == 0 {
                    if let Some(edges) = &mut self.active_label_edges {
                        for (_, consts) in edges.iter_mut() {
                            consts.remove(&sym_id);
                        }
                    }
                    if op == AssignOp::Assign {
                        self.record_const_local(sym_id, rhs, lt);
                    } else {
                        self.const_locals.remove(&sym_id);
                    }
                }
                if op == AssignOp::Assign && self.types.is_ptr(lt) {
                    if self.is_obvious_null_ptr(rhs) {
                        self.null_ptr_locals.insert(sym_id);
                    } else {
                        self.null_ptr_locals.remove(&sym_id);
                    }
                }
            }
        } else if let Some(sym_id) = member_write_sym {
            self.initialized_locals.insert(sym_id);
            self.written_locals.insert(sym_id);
            if self.unevaluated_depth == 0 {
                if let Some(edges) = &mut self.active_label_edges {
                    for (_, consts) in edges.iter_mut() {
                        consts.remove(&sym_id);
                    }
                }
                self.const_locals.remove(&sym_id);
            }
        }
        self.types.unqual(lt)
    }

    fn merge_cond_types(
        &mut self,
        lt: TypeId,
        rt: TypeId,
        then_is_npc: bool,
        else_is_npc: bool,
    ) -> TypeId {
        if matches!(self.types.get(lt).kind, CTypeKind::Error) {
            return rt;
        }
        if matches!(self.types.get(rt).kind, CTypeKind::Error) {
            return lt;
        }
        if self.types.is_arithmetic(lt) && self.types.is_arithmetic(rt) {
            return self.types.usual_arith(lt, rt);
        }
        if then_is_npc && self.types.is_ptr(rt) {
            if let (CTypeKind::Ptr(lp), CTypeKind::Ptr(rp)) = (
                self.types.get(lt).kind.clone(),
                self.types.get(rt).kind.clone(),
            ) {
                let lpt = self.types.get(lp).clone();
                if matches!(lpt.kind, CTypeKind::Void)
                    && (lpt.is_const || lpt.is_volatile || lpt.is_restrict)
                {
                    let rpt = self.types.get(rp).clone();
                    let q = self.types.qualify(
                        rp,
                        rpt.is_const || lpt.is_const,
                        rpt.is_volatile || lpt.is_volatile,
                        rpt.is_restrict || lpt.is_restrict,
                    );
                    return self.types.ptr_to(q);
                }
            }
            return rt;
        }
        if else_is_npc && self.types.is_ptr(lt) {
            if let (CTypeKind::Ptr(lp), CTypeKind::Ptr(rp)) = (
                self.types.get(lt).kind.clone(),
                self.types.get(rt).kind.clone(),
            ) {
                let rpt = self.types.get(rp).clone();
                if matches!(rpt.kind, CTypeKind::Void)
                    && (rpt.is_const || rpt.is_volatile || rpt.is_restrict)
                {
                    let lpt = self.types.get(lp).clone();
                    let q = self.types.qualify(
                        lp,
                        lpt.is_const || rpt.is_const,
                        lpt.is_volatile || rpt.is_volatile,
                        lpt.is_restrict || rpt.is_restrict,
                    );
                    return self.types.ptr_to(q);
                }
            }
            return lt;
        }
        if let (CTypeKind::Ptr(lp), CTypeKind::Ptr(rp)) = (
            self.types.get(lt).kind.clone(),
            self.types.get(rt).kind.clone(),
        ) {
            let lpt = self.types.get(lp).clone();
            let rpt = self.types.get(rp).clone();
            if matches!(lpt.kind, CTypeKind::Void) && !matches!(rpt.kind, CTypeKind::Func { .. }) {
                let q = self.types.qualify(
                    lp,
                    lpt.is_const || rpt.is_const,
                    lpt.is_volatile || rpt.is_volatile,
                    lpt.is_restrict || rpt.is_restrict,
                );
                return self.types.ptr_to(q);
            }
            if matches!(rpt.kind, CTypeKind::Void) && !matches!(lpt.kind, CTypeKind::Func { .. }) {
                let q = self.types.qualify(
                    rp,
                    lpt.is_const || rpt.is_const,
                    lpt.is_volatile || rpt.is_volatile,
                    lpt.is_restrict || rpt.is_restrict,
                );
                return self.types.ptr_to(q);
            }
            return lt;
        }
        if self.types.is_ptr(lt) {
            lt
        } else if self.types.is_ptr(rt) {
            rt
        } else {
            lt
        }
    }

    fn check_call(&mut self, callee: &Expr, args: &[Expr]) -> TypeId {
        if let ExprKind::Ident(name) = &callee.kind {
            if let Some(ret_ty) = self.check_builtin_call_type(name, args, callee.span) {
                return ret_ty;
            }
        }
        let ct = self.check_expr_decayed(callee);
        let mut arg_tys = Vec::with_capacity(args.len());
        for a in args {
            arg_tys.push(self.check_expr_decayed(a));
        }
        let fn_sig = match self.types.get(ct).kind.clone() {
            CTypeKind::Ptr(inner) => match self.types.get(inner).kind.clone() {
                CTypeKind::Func { ret, params, .. } => Some((ret, params)),
                _ => None,
            },
            CTypeKind::Func { ret, params, .. } => Some((ret, params)),
            _ => None,
        };
        let Some((ret, params)) = fn_sig else {
            return CTypeArena::ERROR;
        };
        let mut bad = self.reject_opaque_builtin(ret, "function call return", &callee.span);
        for (idx, p) in params.iter().enumerate() {
            let span = args.get(idx).map_or(&callee.span, |a| &a.span);
            bad |= self.reject_opaque_builtin(*p, "function call parameter", span);
        }
        for (a, aty) in args.iter().zip(arg_tys.iter()) {
            bad |= self.reject_opaque_builtin(*aty, "function call argument", &a.span);
        }
        if bad { CTypeArena::ERROR } else { ret }
    }

    fn check_builtin_call_type(
        &mut self,
        name: &str,
        args: &[Expr],
        span: CSpan,
    ) -> Option<TypeId> {
        let name = canonical_c11_atomic_name(name);
        match name {
            "__builtin_expect" => {
                let first_ty = args
                    .first()
                    .map(|a| self.check_expr_decayed(a))
                    .unwrap_or(CTypeArena::LONG);
                for a in args.iter().skip(1) {
                    let _ = self.check_expr_decayed(a);
                }
                if args.len() != 2 {
                    self.emit_type_error(
                        format!(
                            "wrong number of arguments to `__builtin_expect`: expected 2, got {}",
                            args.len()
                        ),
                        span,
                        "pass `(expr, expected)` to `__builtin_expect`",
                    );
                    return Some(CTypeArena::ERROR);
                }
                Some(first_ty)
            }
            "__builtin_expect_with_probability" => {
                let first_ty = args
                    .first()
                    .map(|a| self.check_expr_decayed(a))
                    .unwrap_or(CTypeArena::LONG);
                let mut third_ty = CTypeArena::ERROR;
                for (idx, a) in args.iter().enumerate().skip(1) {
                    let ty = self.check_expr_decayed(a);
                    if idx == 2 {
                        third_ty = ty;
                    }
                }
                if args.len() != 3 {
                    self.emit_type_error(
                        format!(
                            "wrong number of arguments to `__builtin_expect_with_probability`: expected 3, got {}",
                            args.len()
                        ),
                        span,
                        "pass `(expr, expected, probability)` to `__builtin_expect_with_probability`",
                    );
                    return Some(CTypeArena::ERROR);
                }
                let prob_ok = self.types.is_arithmetic(third_ty)
                    && self.eval_const_expr(&args[2]).is_some_and(|cv| {
                        let p = cv.as_f64();
                        p.is_finite() && (0.0..=1.0).contains(&p)
                    });
                if !prob_ok {
                    self.emit_type_error(
                        "probability argument to `__builtin_expect_with_probability` must be a compile-time constant in [0.0, 1.0]",
                        args[2].span,
                        "pass a finite constant probability between 0.0 and 1.0",
                    );
                    return Some(CTypeArena::ERROR);
                }
                Some(first_ty)
            }
            "__builtin_classify_type" => {
                for a in args {
                    let _ = self.with_unevaluated(|s| s.check_expr_decayed(a));
                }
                Some(CTypeArena::INT)
            }
            "__builtin_huge_val" | "__builtin_inf" => Some(CTypeArena::DOUBLE),
            "__builtin_huge_valf" | "__builtin_inff" => Some(CTypeArena::FLOAT),
            "__builtin_huge_vall" | "__builtin_infl" => Some(CTypeArena::LONG_DOUBLE),
            "__builtin_nan" | "__builtin_nanf" | "__builtin_nanl" | "__builtin_fabs"
            | "__builtin_fabsf" | "__builtin_fabsl" => {
                for a in args {
                    let _ = self.check_expr_decayed(a);
                }
                if args.len() != 1 {
                    self.emit_type_error(
                        format!(
                            "wrong number of arguments to `{name}`: expected 1, got {}",
                            args.len()
                        ),
                        span,
                        "pass exactly 1 argument to this builtin",
                    );
                    return Some(CTypeArena::ERROR);
                }
                let ret = match name {
                    "__builtin_nanf" | "__builtin_fabsf" => CTypeArena::FLOAT,
                    "__builtin_nanl" | "__builtin_fabsl" => CTypeArena::LONG_DOUBLE,
                    _ => CTypeArena::DOUBLE,
                };
                Some(ret)
            }
            "__builtin_launder" => {
                let first_ty = args
                    .first()
                    .map(|a| self.check_expr_decayed(a))
                    .unwrap_or(CTypeArena::VOID_PTR);
                for a in args.iter().skip(1) {
                    let _ = self.check_expr_decayed(a);
                }
                if args.len() != 1 {
                    self.emit_type_error(
                        format!(
                            "wrong number of arguments to `__builtin_launder`: expected 1, got {}",
                            args.len()
                        ),
                        span,
                        "pass exactly 1 pointer argument to `__builtin_launder`",
                    );
                    return Some(CTypeArena::ERROR);
                }
                Some(first_ty)
            }
            "__builtin_constant_p" => {
                for a in args {
                    let _ = self.check_expr_raw(a);
                    let _ = self.eval_const_expr(a);
                }
                Some(CTypeArena::INT)
            }
            "__builtin_clz"
            | "__builtin_clzl"
            | "__builtin_clzll"
            | "__builtin_ctz"
            | "__builtin_ctzl"
            | "__builtin_ctzll"
            | "__builtin_ffs"
            | "__builtin_ffsl"
            | "__builtin_ffsll"
            | "__builtin_popcount"
            | "__builtin_popcountl"
            | "__builtin_popcountll"
            | "__builtin_parity"
            | "__builtin_parityl"
            | "__builtin_parityll"
            | "__builtin_isnan"
            | "__builtin_isinf"
            | "__builtin_isinf_sign"
            | "__builtin_isfinite"
            | "__builtin_signbit" => {
                for a in args {
                    let _ = self.check_expr_decayed(a);
                }
                Some(CTypeArena::INT)
            }
            "__builtin_bswap16" => {
                for a in args {
                    let _ = self.check_expr_decayed(a);
                }
                Some(CTypeArena::USHORT)
            }
            "__builtin_bswap32" => {
                for a in args {
                    let _ = self.check_expr_decayed(a);
                }
                Some(CTypeArena::UINT)
            }
            "__builtin_bswap64" => {
                for a in args {
                    let _ = self.check_expr_decayed(a);
                }
                Some(CTypeArena::ULLONG)
            }
            "__builtin_add_overflow"
            | "__builtin_sub_overflow"
            | "__builtin_mul_overflow"
            | "__builtin_add_overflow_p"
            | "__builtin_sub_overflow_p"
            | "__builtin_mul_overflow_p"
            | "__atomic_compare_exchange_n"
            | "__atomic_compare_exchange"
            | "__c11_atomic_compare_exchange_strong"
            | "__c11_atomic_compare_exchange_weak"
            | "__c11_atomic_is_lock_free"
            | "__sync_bool_compare_and_swap" => {
                for a in args {
                    let _ = self.check_expr_decayed(a);
                }
                Some(CTypeArena::BOOL)
            }
            "__builtin_va_start" | "__builtin_va_copy" => {
                for (idx, a) in args.iter().enumerate() {
                    if idx == 0 {
                        if let ExprKind::Ident(vname) = &a.kind {
                            let t = self.resolve_ident_mode(vname, a, false);
                            self.set_expr_type(a, t);
                            if let Some(&sym_id) = self.sym_scopes.lookup(vname) {
                                self.initialized_locals.insert(sym_id);
                                self.written_locals.insert(sym_id);
                            }
                            continue;
                        }
                    }
                    let _ = self.check_expr_decayed(a);
                }
                Some(CTypeArena::VOID)
            }
            "__builtin_unreachable"
            | "__builtin_trap"
            | "__builtin_abort"
            | "__builtin_prefetch"
            | "__builtin_assume"
            | "__builtin_bzero"
            | "__builtin_va_end"
            | "__atomic_load"
            | "__atomic_store_n"
            | "__atomic_store"
            | "__atomic_thread_fence"
            | "__atomic_signal_fence"
            | "__c11_atomic_init"
            | "__c11_atomic_store"
            | "__c11_atomic_thread_fence"
            | "__c11_atomic_signal_fence"
            | "__sync_synchronize"
            | "__sync_lock_release" => {
                for a in args {
                    let _ = self.check_expr_decayed(a);
                }
                Some(CTypeArena::VOID)
            }
            "__builtin_assume_aligned" => {
                let mut align_ty = CTypeArena::ERROR;
                let mut offset_ty = None;
                for (idx, a) in args.iter().enumerate() {
                    let ty = self.check_expr_decayed(a);
                    if idx == 1 {
                        align_ty = ty;
                    } else if idx == 2 {
                        offset_ty = Some(ty);
                    }
                }
                if !(2..=3).contains(&args.len()) {
                    self.emit_type_error(
                        format!(
                            "wrong number of arguments to `__builtin_assume_aligned`: expected 2 or 3, got {}",
                            args.len()
                        ),
                        span,
                        "pass `(ptr, align[, offset])` to `__builtin_assume_aligned`",
                    );
                    return Some(CTypeArena::ERROR);
                }
                let align_ok = self.types.is_int(align_ty)
                    && self.eval_const_expr(&args[1]).is_some_and(|cv| match cv {
                        ConstVal::Int(v) => v > 0 && (v as u128).is_power_of_two(),
                        ConstVal::UInt(v) => v.is_power_of_two(),
                        ConstVal::Float(_) => false,
                    });
                if !align_ok {
                    self.emit_type_error(
                        "alignment argument to `__builtin_assume_aligned` must be a compile-time constant positive power of 2",
                        args[1].span,
                        "pass a constant power-of-two integer alignment such as 8, 16, or 32",
                    );
                    return Some(CTypeArena::ERROR);
                }
                if let Some(oty) = offset_ty
                    && !self.types.is_int(oty)
                {
                    self.emit_type_error(
                        "offset argument to `__builtin_assume_aligned` must have integer type",
                        args[2].span,
                        "pass an integer misalignment offset",
                    );
                    return Some(CTypeArena::ERROR);
                }
                Some(CTypeArena::VOID_PTR)
            }
            "__builtin_alloca"
            | "__builtin_alloca_uninitialized"
            | "__builtin_memcpy"
            | "__builtin_memmove"
            | "__builtin_memset"
            | "__builtin_return_address"
            | "__builtin_frame_address"
            | "__builtin_extract_return_addr"
            | "__builtin_memchr" => {
                for a in args {
                    let _ = self.check_expr_decayed(a);
                }
                Some(CTypeArena::VOID_PTR)
            }
            "__builtin_strcpy" | "__builtin_strncpy" | "__builtin_strcat" | "__builtin_strncat" => {
                for a in args {
                    let _ = self.check_expr_decayed(a);
                }
                Some(self.types.ptr_to(CTypeArena::CHAR))
            }
            "__builtin_strlen" | "__builtin_object_size" | "__builtin_dynamic_object_size" => {
                for a in args {
                    let _ = self.check_expr_decayed(a);
                }
                Some(self.size_t_type())
            }
            "__builtin_strcmp" | "__builtin_strncmp" | "__builtin_memcmp" => {
                for a in args {
                    let _ = self.check_expr_decayed(a);
                }
                Some(CTypeArena::INT)
            }
            "__atomic_load_n"
            | "__atomic_exchange_n"
            | "__atomic_fetch_add"
            | "__atomic_fetch_sub"
            | "__atomic_fetch_and"
            | "__atomic_fetch_or"
            | "__atomic_fetch_xor"
            | "__atomic_fetch_nand"
            | "__atomic_add_fetch"
            | "__atomic_sub_fetch"
            | "__atomic_and_fetch"
            | "__atomic_or_fetch"
            | "__atomic_xor_fetch"
            | "__atomic_nand_fetch"
            | "__c11_atomic_load"
            | "__c11_atomic_exchange"
            | "__c11_atomic_fetch_add"
            | "__c11_atomic_fetch_sub"
            | "__c11_atomic_fetch_and"
            | "__c11_atomic_fetch_or"
            | "__c11_atomic_fetch_xor"
            | "__sync_fetch_and_add"
            | "__sync_fetch_and_sub"
            | "__sync_fetch_and_and"
            | "__sync_fetch_and_or"
            | "__sync_fetch_and_xor"
            | "__sync_fetch_and_nand"
            | "__sync_add_and_fetch"
            | "__sync_sub_and_fetch"
            | "__sync_and_and_fetch"
            | "__sync_or_and_fetch"
            | "__sync_xor_and_fetch"
            | "__sync_nand_and_fetch"
            | "__sync_val_compare_and_swap"
            | "__sync_lock_test_and_set" => {
                let mut first_pointee = CTypeArena::INT;
                for (idx, a) in args.iter().enumerate() {
                    let aty = self.check_expr_decayed(a);
                    if idx == 0 {
                        if let CTypeKind::Ptr(inner) = self.types.get(aty).kind {
                            first_pointee = self.types.unqual(inner);
                        }
                    }
                }
                Some(first_pointee)
            }
            _ => None,
        }
    }

    fn check_member_access(&mut self, base_ty: TypeId, field: &str, span: &CSpan) -> TypeId {
        if matches!(self.types.get(base_ty).kind, CTypeKind::Error) {
            return CTypeArena::ERROR;
        }
        let base_const = self.types.get(base_ty).is_const;
        let base_vol = self.types.get(base_ty).is_volatile;
        if let CTypeKind::Record(rid) = self.types.get(base_ty).kind {
            if let Some(found) = self.types.lookup_field(rid, field) {
                return self.types.qualify(found.ty, base_const, base_vol, false);
            }
            if self.types.record(rid).complete {
                self.diags.push_boxed(type_error(
                    "E-TYPE-UNKNOWN-FIELD",
                    format!("record has no member named `{field}`"),
                    self.to_source_span(*span),
                    "check the field name on the struct/union definition",
                ));
            }
            return CTypeArena::ERROR;
        }
        self.diags.push_boxed(type_error(
            "E-TYPE-UNKNOWN-FIELD",
            format!("member access `.{field}` requires a struct or union"),
            self.to_source_span(*span),
            "use a record expression or `->` on a pointer to record",
        ));
        CTypeArena::ERROR
    }

    fn check_generic(
        &mut self,
        expr_id: usize,
        controlling: &Expr,
        assocs: &[crate::c_v2::GenericAssoc],
        span: &CSpan,
    ) -> TypeId {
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
        let win_idx = matched.or(default_idx);
        if let Some(idx) = win_idx {
            self.generic_selected.insert(expr_id as u32, idx);
            // Preserve lvalue, const, and array types per C11 §6.5.1.1 (P1 #13).
            self.check_expr_raw(&assocs[idx].expr)
        } else {
            self.emit_type_error(
                "controlling expression type not compatible with any `_Generic` association",
                *span,
                "add a matching type association or a `default:` branch",
            );
            CTypeArena::ERROR
        }
    }
}

pub(crate) fn canonical_c11_atomic_name(name: &str) -> &str {
    match name {
        "__builtin_c11_atomic_init" => "__c11_atomic_init",
        "__builtin_c11_atomic_load" => "__c11_atomic_load",
        "__builtin_c11_atomic_store" => "__c11_atomic_store",
        "__builtin_c11_atomic_exchange" => "__c11_atomic_exchange",
        "__builtin_c11_atomic_compare_exchange_strong" => "__c11_atomic_compare_exchange_strong",
        "__builtin_c11_atomic_compare_exchange_weak" => "__c11_atomic_compare_exchange_weak",
        "__builtin_c11_atomic_fetch_add" => "__c11_atomic_fetch_add",
        "__builtin_c11_atomic_fetch_sub" => "__c11_atomic_fetch_sub",
        "__builtin_c11_atomic_fetch_or" => "__c11_atomic_fetch_or",
        "__builtin_c11_atomic_fetch_xor" => "__c11_atomic_fetch_xor",
        "__builtin_c11_atomic_fetch_and" => "__c11_atomic_fetch_and",
        "__builtin_c11_atomic_thread_fence" => "__c11_atomic_thread_fence",
        _ => name,
    }
}

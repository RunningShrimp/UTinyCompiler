//! Expression lowering dispatch, unary/short-circuit/conditional expressions, VLAs, and calls.

mod builtins;
mod cast;
mod lvalue;
mod ops;

use crate::c_v2::lower::stmt::expr_has_target_label;
use crate::c_v2::lower::{
    CleanupScope, FuncLower, LValue, RValue, concat_string_lits, unwrap_paren,
};
use crate::c_v2::sema::SymbolKind;
use crate::c_v2::span::CSpan;
use crate::c_v2::types::{CTypeArena, CTypeKind, TypeId as CTypeId};
use crate::c_v2::{
    BinaryOp, BlockItem, Expr, ExprKind, FloatSuffix, OffsetofStep, StringPrefix, UnaryOp,
};
use utiny_ir::ssa::{
    BinOp, FpCastOp, Inst, SsaType, SsaTypeTable, SymbolRef, Term, UnaryOp as SsaUnaryOp, ValueId,
};

impl<'a, 'b> FuncLower<'a, 'b> {
    pub(in crate::c_v2::lower) fn lower_expr_rvalue(&mut self, expr: &Expr) -> RValue {
        let expr_c_ty = self.ml.checked.expr_type(expr.expr_id);
        if self.ml.va_list_decays_to_ptr()
            && matches!(self.ml.checked.types.get(expr_c_ty).kind, CTypeKind::VaList)
        {
            let inner = unwrap_paren(expr);
            if let ExprKind::Ident(_) = &inner.kind {
                if let Some(sid) = self.ml.checked.expr_symbol(inner.expr_id) {
                    if self.decayed_va_list_params.contains(&sid) {
                        if let Some(lv) = self.locals.get(&sid).cloned() {
                            let val = self.emit(
                                SsaTypeTable::PTR,
                                Inst::Load {
                                    ptr: lv.ptr,
                                    ty: SsaTypeTable::PTR,
                                    align: lv.align,
                                    volatile: lv.is_volatile,
                                    atomic: None,
                                },
                                Some(&expr.span),
                            );
                            return RValue {
                                val,
                                c_ty: CTypeArena::VOID_PTR,
                                ssa_ty: SsaTypeTable::PTR,
                            };
                        }
                    }
                }
            }
            if let Some(lv) = self.try_lower_lvalue(expr) {
                return RValue {
                    val: lv.ptr,
                    c_ty: CTypeArena::VOID_PTR,
                    ssa_ty: SsaTypeTable::PTR,
                };
            }
        }
        match &expr.kind {
            ExprKind::Paren(inner) => self.lower_expr_rvalue(inner),
            ExprKind::Int(lit) => {
                let c_ty = if matches!(self.ml.checked.types.get(expr_c_ty).kind, CTypeKind::Error)
                {
                    if lit.unsigned {
                        CTypeArena::UINT
                    } else {
                        CTypeArena::INT
                    }
                } else {
                    expr_c_ty
                };
                let ssa_ty = self.ml.lower_value_type(c_ty);
                let val = if self.ml.type_cache.is_int(ssa_ty) {
                    self.emit_const_int(ssa_ty, lit.value, Some(&expr.span))
                } else {
                    self.emit_const_int(SsaTypeTable::I32, lit.value, Some(&expr.span))
                };
                RValue {
                    val,
                    c_ty,
                    ssa_ty: if self.ml.type_cache.is_int(ssa_ty) {
                        ssa_ty
                    } else {
                        SsaTypeTable::I32
                    },
                }
            }
            ExprKind::Char(ch) => {
                let val =
                    self.emit_const_int(SsaTypeTable::I32, u128::from(ch.value), Some(&expr.span));
                RValue {
                    val,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                }
            }
            ExprKind::Bool(b) => {
                let val = self.emit_const_int(SsaTypeTable::I8, u128::from(*b), Some(&expr.span));
                RValue {
                    val,
                    c_ty: CTypeArena::BOOL,
                    ssa_ty: SsaTypeTable::I8,
                }
            }
            ExprKind::Nullptr => {
                let val = self.emit(SsaTypeTable::PTR, Inst::ConstNull, Some(&expr.span));
                RValue {
                    val,
                    c_ty: CTypeArena::VOID_PTR,
                    ssa_ty: SsaTypeTable::PTR,
                }
            }
            ExprKind::Float(f) => {
                let is_imag = f.imaginary;
                if is_imag {
                    let elem_c = match f.suffix {
                        FloatSuffix::Float | FloatSuffix::Float32 => CTypeArena::FLOAT,
                        FloatSuffix::LongDouble => CTypeArena::LONG_DOUBLE,
                        _ => CTypeArena::DOUBLE,
                    };
                    let comp_c = match elem_c {
                        CTypeArena::FLOAT => CTypeArena::COMPLEX_FLOAT,
                        CTypeArena::LONG_DOUBLE => CTypeArena::COMPLEX_LONG_DOUBLE,
                        _ => CTypeArena::COMPLEX_DOUBLE,
                    };
                    let elem_ssa = self.ml.lower_value_type(elem_c);
                    let comp_ssa = self.ml.lower_value_type(comp_c);
                    let zero = self.emit(
                        elem_ssa,
                        Inst::ConstFloat {
                            ty: elem_ssa,
                            bits: 0,
                        },
                        Some(&expr.span),
                    );
                    let bits = match self.ml.type_cache.float_bits(elem_ssa) {
                        Some(32) => u128::from((f.value as f32).to_bits()),
                        Some(80) => {
                            if f.suffix == FloatSuffix::LongDouble {
                                f.f80_bits
                            } else {
                                crate::c_v2::f64_to_f80_bits(f.value)
                            }
                        }
                        _ => u128::from(f.value.to_bits()),
                    };
                    let im = self.emit(
                        elem_ssa,
                        Inst::ConstFloat { ty: elem_ssa, bits },
                        Some(&expr.span),
                    );
                    let val = self.make_complex(comp_ssa, zero, im, &expr.span);
                    return RValue {
                        val,
                        c_ty: comp_c,
                        ssa_ty: comp_ssa,
                    };
                }
                let c_ty = match f.suffix {
                    FloatSuffix::Float | FloatSuffix::Float32 => CTypeArena::FLOAT,
                    FloatSuffix::LongDouble => CTypeArena::LONG_DOUBLE,
                    _ => CTypeArena::DOUBLE,
                };
                let ssa_ty = self.ml.lower_value_type(c_ty);
                let bits = match self.ml.type_cache.float_bits(ssa_ty) {
                    Some(32) => u128::from((f.value as f32).to_bits()),
                    Some(80) => {
                        if f.suffix == FloatSuffix::LongDouble {
                            f.f80_bits
                        } else {
                            crate::c_v2::f64_to_f80_bits(f.value)
                        }
                    }
                    _ => u128::from(f.value.to_bits()),
                };
                let val = self.emit(
                    ssa_ty,
                    Inst::ConstFloat { ty: ssa_ty, bits },
                    Some(&expr.span),
                );
                RValue { val, c_ty, ssa_ty }
            }
            ExprKind::Str(parts) => {
                let (bytes, prefix) = concat_string_lits(parts);
                let gid = self.ml.intern_string_literal(&bytes, prefix);
                let ptr = self.emit(
                    SsaTypeTable::PTR,
                    Inst::ConstAddr {
                        sym: SymbolRef::Global(gid),
                    },
                    Some(&expr.span),
                );
                RValue {
                    val: ptr,
                    c_ty: CTypeArena::CONST_CHAR_PTR,
                    ssa_ty: SsaTypeTable::PTR,
                }
            }
            ExprKind::LabelAddr(name) => {
                let tag = self.get_or_create_label_tag(name);
                let iv = self.emit_const_int(self.ml.ptr_int_ty, u128::from(tag), Some(&expr.span));
                let ptr = self.emit(
                    SsaTypeTable::PTR,
                    Inst::IntToPtr {
                        val: iv,
                        to: SsaTypeTable::PTR,
                    },
                    Some(&expr.span),
                );
                RValue {
                    val: ptr,
                    c_ty: CTypeArena::VOID_PTR,
                    ssa_ty: SsaTypeTable::PTR,
                }
            }
            ExprKind::Ident(name) => {
                if matches!(
                    name.as_str(),
                    "__func__" | "__FUNCTION__" | "__PRETTY_FUNCTION__"
                ) {
                    let bytes = self.fn_name.clone().into_bytes();
                    let gid = self.ml.intern_string_literal(&bytes, StringPrefix::None);
                    let ptr = self.emit(
                        SsaTypeTable::PTR,
                        Inst::ConstAddr {
                            sym: SymbolRef::Global(gid),
                        },
                        Some(&expr.span),
                    );
                    return RValue {
                        val: ptr,
                        c_ty: CTypeArena::CONST_CHAR_PTR,
                        ssa_ty: SsaTypeTable::PTR,
                    };
                }
                if let Some(sid) = self.ml.checked.expr_symbol(expr.expr_id) {
                    let sym = &self.ml.checked.symbols[sid.0 as usize];
                    if sym.kind == SymbolKind::EnumConst {
                        let val_i = sym.const_val.unwrap_or(0) as u128;
                        let ssa_ty = self.ml.lower_value_type(sym.ty);
                        let ty = if self.ml.type_cache.is_int(ssa_ty) {
                            ssa_ty
                        } else {
                            SsaTypeTable::I32
                        };
                        let v = self.emit_const_int(ty, val_i, Some(&expr.span));
                        return RValue {
                            val: v,
                            c_ty: sym.ty,
                            ssa_ty: ty,
                        };
                    }
                }
                if let Some((reg, g_c_ty)) = self.lookup_global_reg(expr) {
                    return self.lower_global_reg_read(&reg, g_c_ty, &expr.span);
                }
                if let Some(lv) = self.try_lower_lvalue(expr) {
                    self.load_from_lvalue(&lv, &expr.span)
                } else {
                    let ssa_ty = self.ml.lower_value_type(expr_c_ty);
                    let v = self.emit_zero_val(ssa_ty, Some(&expr.span));
                    RValue {
                        val: v,
                        c_ty: expr_c_ty,
                        ssa_ty,
                    }
                }
            }
            ExprKind::Member(..)
            | ExprKind::PtrMember(..)
            | ExprKind::Index(..)
            | ExprKind::CompoundLiteral(..) => {
                if let Some(lv) = self.try_lower_lvalue(expr) {
                    self.load_from_lvalue(&lv, &expr.span)
                } else {
                    let ssa_ty = self.ml.lower_value_type(expr_c_ty);
                    let v = self.emit_zero_val(ssa_ty, Some(&expr.span));
                    RValue {
                        val: v,
                        c_ty: expr_c_ty,
                        ssa_ty,
                    }
                }
            }
            ExprKind::Unary(op, inner) => self.lower_unary(*op, inner, expr_c_ty, &expr.span),
            ExprKind::PostInc(inner) => self.lower_inc_dec(inner, true, false, &expr.span),
            ExprKind::PostDec(inner) => self.lower_inc_dec(inner, false, false, &expr.span),
            ExprKind::Binary(op, lhs, rhs) => {
                self.lower_binary(*op, lhs, rhs, expr_c_ty, &expr.span)
            }
            ExprKind::Assign(op, lhs, rhs) => self.lower_assign(*op, lhs, rhs, &expr.span),
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                self.lower_conditional(cond, then_expr.as_deref(), else_expr, expr_c_ty, &expr.span)
            }
            ExprKind::Comma(a, b) => {
                let _ = self.lower_expr_rvalue(a);
                self.lower_expr_rvalue(b)
            }
            ExprKind::Cast(tn, inner) => {
                let dst_c_ty = self.ml.checked.type_name_type(tn.type_name_id);
                let rv = self.lower_expr_rvalue(inner);
                if matches!(self.ml.checked.types.get(dst_c_ty).kind, CTypeKind::Void) {
                    let z = self.emit_const_int(SsaTypeTable::I8, 0, Some(&expr.span));
                    return RValue {
                        val: z,
                        c_ty: CTypeArena::VOID,
                        ssa_ty: SsaTypeTable::I8,
                    };
                }
                let res = self.cast_value(rv, dst_c_ty, &expr.span);
                if let CTypeKind::Ptr(p) = self.ml.checked.types.get(dst_c_ty).kind.clone() {
                    if self.ml.ptr_pointee_has_runtime_dim(dst_c_ty) {
                        let dims = tn
                            .declarator
                            .as_ref()
                            .map(|d| {
                                self.resolve_vla_pointee_dims(
                                    &tn.specs, &d.derived, dst_c_ty, false, &expr.span,
                                )
                            })
                            .unwrap_or_else(|| {
                                self.lookup_typedef_pointee_vla_dims(&tn.specs)
                                    .unwrap_or_default()
                            });
                        let chosen = if !dims.is_empty() {
                            Some(dims)
                        } else {
                            self.decayed_vla_dims(&rv, dst_c_ty)
                                .or_else(|| self.val_vla_pointee_dims.get(&rv.val).cloned())
                        };
                        if let Some(chosen) = chosen {
                            if matches!(self.ml.checked.types.get(p).kind, CTypeKind::Array { .. })
                            {
                                self.val_vla_dims.insert(res.val, chosen);
                            } else {
                                self.val_vla_pointee_dims.insert(res.val, chosen);
                            }
                        }
                    }
                }
                res
            }
            ExprKind::Call(callee, args) => self.lower_call(callee, args, expr_c_ty, &expr.span),
            ExprKind::SizeofType(tn) => {
                let ty = self.ml.checked.type_name_type(tn.type_name_id);
                if matches!(self.ml.checked.types.get(ty).kind, CTypeKind::Array { .. })
                    && self.ml.array_has_runtime_dim(ty)
                {
                    let dims = if let Some(decl) = &tn.declarator {
                        self.resolve_vla_decl_dims(&tn.specs, &decl.derived, ty, &expr.span)
                    } else {
                        self.lookup_typedef_array_vla_dims(&tn.specs)
                            .unwrap_or_default()
                    };
                    if !dims.is_empty() {
                        let v = self.emit_vla_sizeof_dims(ty, &dims, Some(&expr.span));
                        return RValue {
                            val: v,
                            c_ty: expr_c_ty,
                            ssa_ty: self.ml.ptr_int_ty,
                        };
                    }
                }
                let sz = self.ml.c_sizeof(ty);
                let v = self.emit_const_int(self.ml.ptr_int_ty, u128::from(sz), Some(&expr.span));
                RValue {
                    val: v,
                    c_ty: expr_c_ty,
                    ssa_ty: self.ml.ptr_int_ty,
                }
            }
            ExprKind::SizeofExpr(inner) => {
                let ty = self.ml.checked.expr_type(inner.expr_id);
                if matches!(self.ml.checked.types.get(ty).kind, CTypeKind::Array { .. })
                    && self.ml.array_has_runtime_dim(ty)
                {
                    if let Some(dims) = self.resolve_vla_sizeof_expr_dims(inner) {
                        let v = self.emit_vla_sizeof_dims(ty, &dims, Some(&expr.span));
                        return RValue {
                            val: v,
                            c_ty: expr_c_ty,
                            ssa_ty: self.ml.ptr_int_ty,
                        };
                    }
                }
                let sz = self.ml.c_sizeof(ty);
                let v = self.emit_const_int(self.ml.ptr_int_ty, u128::from(sz), Some(&expr.span));
                RValue {
                    val: v,
                    c_ty: expr_c_ty,
                    ssa_ty: self.ml.ptr_int_ty,
                }
            }
            ExprKind::AlignofType(tn) => {
                let ty = self.ml.checked.type_name_type(tn.type_name_id);
                let al = u64::from(self.ml.c_alignof(ty));
                let v = self.emit_const_int(self.ml.ptr_int_ty, u128::from(al), Some(&expr.span));
                RValue {
                    val: v,
                    c_ty: expr_c_ty,
                    ssa_ty: self.ml.ptr_int_ty,
                }
            }
            ExprKind::AlignofExpr(inner) => {
                let ty = self.ml.checked.expr_type(inner.expr_id);
                let al = u64::from(self.ml.c_alignof(ty));
                let v = self.emit_const_int(self.ml.ptr_int_ty, u128::from(al), Some(&expr.span));
                RValue {
                    val: v,
                    c_ty: expr_c_ty,
                    ssa_ty: self.ml.ptr_int_ty,
                }
            }
            ExprKind::Offsetof(tn, steps) => {
                let ssa_ty = self.ml.lower_value_type(expr_c_ty);
                let ty = if self.ml.type_cache.is_int(ssa_ty) {
                    ssa_ty
                } else {
                    self.ml.ptr_int_ty
                };
                if let Some(cv) = self.ml.checked.const_values.get(&(expr.expr_id as u32)) {
                    let v = self.emit_const_int(ty, cv.as_u128().unwrap_or(0), Some(&expr.span));
                    return RValue {
                        val: v,
                        c_ty: expr_c_ty,
                        ssa_ty: ty,
                    };
                }
                let mut cur_ty = self.ml.checked.type_name_type(tn.type_name_id);
                let mut const_off: u64 = 0;
                let mut dyn_acc: Option<ValueId> = None;
                for step in steps {
                    match step {
                        OffsetofStep::Field(name) => {
                            let CTypeKind::Record(rid) = self.ml.checked.types.get(cur_ty).kind
                            else {
                                break;
                            };
                            let Some(found) = self.ml.checked.types.lookup_field(rid, name) else {
                                break;
                            };
                            const_off = const_off.wrapping_add(found.byte_offset);
                            cur_ty = found.ty;
                        }
                        OffsetofStep::Index(idx_expr) => {
                            let CTypeKind::Array { elem, .. } =
                                self.ml.checked.types.get(cur_ty).kind
                            else {
                                break;
                            };
                            let elem_sz = self.ml.c_sizeof(elem);
                            if let Some(cv) =
                                self.ml.eval_const_expr(idx_expr).and_then(|v| v.as_i128())
                            {
                                const_off = const_off
                                    .wrapping_add((cv as i64).wrapping_mul(elem_sz as i64) as u64);
                            } else {
                                let rv = self.lower_expr_rvalue(idx_expr);
                                let idx_val = self.cast_int(
                                    rv.val,
                                    rv.ssa_ty,
                                    ty,
                                    self.ml.c_is_signed(rv.c_ty),
                                    Some(&idx_expr.span),
                                );
                                if elem_sz != 0 {
                                    let scaled = if elem_sz == 1 {
                                        idx_val
                                    } else {
                                        let sz_val = self.emit_const_int(
                                            ty,
                                            u128::from(elem_sz),
                                            Some(&idx_expr.span),
                                        );
                                        self.emit(
                                            ty,
                                            Inst::BinOp {
                                                op: BinOp::Mul,
                                                lhs: idx_val,
                                                rhs: sz_val,
                                            },
                                            Some(&idx_expr.span),
                                        )
                                    };
                                    dyn_acc = Some(match dyn_acc {
                                        None => scaled,
                                        Some(acc) => self.emit(
                                            ty,
                                            Inst::BinOp {
                                                op: BinOp::Add,
                                                lhs: acc,
                                                rhs: scaled,
                                            },
                                            Some(&expr.span),
                                        ),
                                    });
                                }
                            }
                            cur_ty = elem;
                        }
                    }
                }
                let val = match dyn_acc {
                    None => self.emit_const_int(ty, u128::from(const_off), Some(&expr.span)),
                    Some(acc) if const_off == 0 => acc,
                    Some(acc) => {
                        let off_val =
                            self.emit_const_int(ty, u128::from(const_off), Some(&expr.span));
                        self.emit(
                            ty,
                            Inst::BinOp {
                                op: BinOp::Add,
                                lhs: acc,
                                rhs: off_val,
                            },
                            Some(&expr.span),
                        )
                    }
                };
                RValue {
                    val,
                    c_ty: expr_c_ty,
                    ssa_ty: ty,
                }
            }
            ExprKind::TypesCompatibleP(..) => {
                let cv = self
                    .ml
                    .checked
                    .const_values
                    .get(&(expr.expr_id as u32))
                    .and_then(|v| v.as_u128())
                    .unwrap_or(0);
                let ssa_ty = self.ml.lower_value_type(expr_c_ty);
                let ty = if self.ml.type_cache.is_int(ssa_ty) {
                    ssa_ty
                } else {
                    self.ml.ptr_int_ty
                };
                let v = self.emit_const_int(ty, cv, Some(&expr.span));
                RValue {
                    val: v,
                    c_ty: expr_c_ty,
                    ssa_ty: ty,
                }
            }
            ExprKind::Generic { assocs, .. } => {
                if let Some(&idx) = self.ml.checked.generic_selected.get(&(expr.expr_id as u32)) {
                    if let Some(a) = assocs.get(idx) {
                        return self.lower_expr_rvalue(&a.expr);
                    }
                }
                let ssa_ty = self.ml.lower_value_type(expr_c_ty);
                let v = self.emit_zero_val(ssa_ty, Some(&expr.span));
                RValue {
                    val: v,
                    c_ty: expr_c_ty,
                    ssa_ty,
                }
            }
            ExprKind::ChooseExpr(cond, a, b) => {
                let use_a = self
                    .ml
                    .eval_const_expr(cond)
                    .is_some_and(|v| v.is_nonzero());
                if use_a {
                    self.lower_expr_rvalue(a)
                } else {
                    self.lower_expr_rvalue(b)
                }
            }
            ExprKind::StmtExpr(items) => {
                let (vla_save_slots, vla_slot_by_sym) = self.prescan_scope_vla_slots(items);
                let mut scope = CleanupScope::new(false, false);
                scope.vla_save_slots = vla_save_slots;
                scope.vla_slot_by_sym = vla_slot_by_sym;
                self.cleanup_stack.push(scope);
                let pushed_lbls = self.push_local_labels(items);
                let mut last: Option<RValue> = None;
                for (i, item) in items.iter().enumerate() {
                    let is_last = i + 1 == items.len();
                    match item {
                        BlockItem::Decl(d) => {
                            self.lower_local_decl(d);
                            if is_last {
                                last = None;
                            }
                        }
                        BlockItem::Stmt(s) if is_last => {
                            last = self.lower_stmt_expr_tail(s);
                        }
                        BlockItem::Stmt(s) => {
                            self.lower_stmt(s);
                        }
                        BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => {}
                    }
                }
                if pushed_lbls {
                    self.local_label_scopes.pop();
                }
                if let Some(scope) = self.cleanup_stack.pop() {
                    if !self.terminated {
                        self.emit_cleanup_scope(&scope, Some(&expr.span));
                    }
                }
                last.unwrap_or_else(|| {
                    let ssa_ty = self.ml.lower_value_type(expr_c_ty);
                    let v = self.emit_zero_val(ssa_ty, Some(&expr.span));
                    RValue {
                        val: v,
                        c_ty: expr_c_ty,
                        ssa_ty,
                    }
                })
            }
            ExprKind::VaArg(ap, tn) => {
                let ap_ptr = self.lower_va_list_ptr(ap);
                let dst_c_ty = self.ml.checked.type_name_type(tn.type_name_id);
                let dst_ssa = self.ml.lower_value_type(dst_c_ty);
                let v = self.emit(
                    dst_ssa,
                    Inst::VaArg {
                        ap: ap_ptr,
                        ty: dst_ssa,
                    },
                    Some(&expr.span),
                );
                RValue {
                    val: v,
                    c_ty: dst_c_ty,
                    ssa_ty: dst_ssa,
                }
            }
            ExprKind::BitCast(tn, src_expr) => {
                let dst_c_ty = self.ml.checked.type_name_type(tn.type_name_id);
                let dst_ssa = self.ml.lower_value_type(dst_c_ty);
                let src_rv = self.lower_expr_rvalue(src_expr);
                let src_sz = self.ml.c_sizeof(src_rv.c_ty);
                let dst_sz = self.ml.c_sizeof(dst_c_ty);
                let src_is_f80 = self.ml.type_cache.float_bits(src_rv.ssa_ty) == Some(80);
                let src_is_scalar = self.ml.type_cache.is_int(src_rv.ssa_ty)
                    || self
                        .ml
                        .type_cache
                        .float_bits(src_rv.ssa_ty)
                        .is_some_and(|b| b != 80);
                let dst_is_scalar = self.ml.type_cache.is_int(dst_ssa)
                    || self
                        .ml
                        .type_cache
                        .float_bits(dst_ssa)
                        .is_some_and(|b| b != 80);
                let val = if src_is_scalar && dst_is_scalar && src_sz == dst_sz {
                    self.emit(
                        dst_ssa,
                        Inst::BitCast {
                            val: src_rv.val,
                            to: dst_ssa,
                        },
                        Some(&expr.span),
                    )
                } else {
                    let align = self
                        .ml
                        .c_alignof(src_rv.c_ty)
                        .max(self.ml.c_alignof(dst_c_ty))
                        .max(1);
                    let slot_sz = src_sz.max(dst_sz).max(1);
                    let slot = if src_sz == dst_sz {
                        self.emit_entry_alloca(dst_ssa, align)
                    } else {
                        let cnt = self.emit_const_int(
                            SsaTypeTable::I64,
                            u128::from(slot_sz),
                            Some(&expr.span),
                        );
                        self.emit(
                            SsaTypeTable::PTR,
                            Inst::Alloca {
                                ty: SsaTypeTable::I8,
                                align,
                                count: Some(cnt),
                            },
                            Some(&expr.span),
                        )
                    };
                    if src_is_f80 || src_sz != dst_sz {
                        let z8 = self.emit_const_int(SsaTypeTable::I8, 0, Some(&expr.span));
                        let len = self.emit_const_int(
                            SsaTypeTable::I64,
                            u128::from(slot_sz),
                            Some(&expr.span),
                        );
                        self.emit(
                            SsaTypeTable::VOID,
                            Inst::Memset {
                                dst: slot,
                                val: z8,
                                len,
                                volatile: false,
                            },
                            Some(&expr.span),
                        );
                    }
                    if src_rv.ssa_ty == SsaTypeTable::PTR
                        && self.ml.c_is_record(src_rv.c_ty).is_some()
                    {
                        let len = self.emit_const_int(
                            SsaTypeTable::I64,
                            u128::from(src_sz),
                            Some(&expr.span),
                        );
                        self.emit(
                            SsaTypeTable::VOID,
                            Inst::Memcpy {
                                dst: slot,
                                src: src_rv.val,
                                len,
                                volatile: false,
                                allow_overlap: false,
                            },
                            Some(&expr.span),
                        );
                    } else {
                        self.emit(
                            SsaTypeTable::VOID,
                            Inst::Store {
                                ptr: slot,
                                val: src_rv.val,
                                align,
                                volatile: false,
                                atomic: None,
                            },
                            Some(&expr.span),
                        );
                    }
                    self.emit(
                        dst_ssa,
                        Inst::Load {
                            ptr: slot,
                            ty: dst_ssa,
                            align,
                            volatile: false,
                            atomic: None,
                        },
                        Some(&expr.span),
                    )
                };
                RValue {
                    val,
                    c_ty: dst_c_ty,
                    ssa_ty: dst_ssa,
                }
            }
            ExprKind::Error => {
                let v = self.emit_const_int(SsaTypeTable::I32, 0, Some(&expr.span));
                RValue {
                    val: v,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                }
            }
        }
    }

    fn lower_unary(
        &mut self,
        op: UnaryOp,
        inner: &Expr,
        res_c_ty: CTypeId,
        span: &CSpan,
    ) -> RValue {
        match op {
            UnaryOp::AddrOf => {
                let ptr = if let Some(lv) = self.try_lower_lvalue(inner) {
                    lv.ptr
                } else {
                    let rv = self.lower_expr_rvalue(inner);
                    let slot = self.emit_entry_alloca(rv.ssa_ty, self.ml.c_alignof(rv.c_ty));
                    self.emit(
                        SsaTypeTable::VOID,
                        Inst::Store {
                            ptr: slot,
                            val: rv.val,
                            align: self.ml.c_alignof(rv.c_ty),
                            volatile: false,
                            atomic: None,
                        },
                        Some(span),
                    );
                    slot
                };
                RValue {
                    val: ptr,
                    c_ty: res_c_ty,
                    ssa_ty: SsaTypeTable::PTR,
                }
            }
            UnaryOp::Deref => {
                let rv = self.lower_expr_rvalue(inner);
                let ptr = self.ensure_ptr(rv, &inner.span);
                let pointee = match self.ml.checked.types.get(rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    CTypeKind::Array { elem, .. } => elem,
                    _ => res_c_ty,
                };
                let lv = LValue {
                    ptr,
                    c_ty: pointee,
                    align: self.ml.c_alignof(pointee),
                    is_volatile: self.ml.checked.types.get(pointee).is_volatile,
                    is_atomic: self.ml.checked.types.get(pointee).is_atomic,
                    bitfield: None,
                    member_bases: Vec::new(),
                };
                self.load_from_lvalue(&lv, span)
            }
            UnaryOp::PreInc => self.lower_inc_dec(inner, true, true, span),
            UnaryOp::PreDec => self.lower_inc_dec(inner, false, true, span),
            UnaryOp::Plus => self.lower_expr_rvalue(inner),
            UnaryOp::RealPart => {
                let rv = self.lower_expr_rvalue(inner);
                if self.ml.c_is_complex(rv.c_ty) {
                    let (re, _im, elem_ssa) = self.extract_complex(rv.val, rv.ssa_ty, span);
                    RValue {
                        val: re,
                        c_ty: self.ml.complex_elem_c_ty(rv.c_ty),
                        ssa_ty: elem_ssa,
                    }
                } else {
                    rv
                }
            }
            UnaryOp::ImagPart => {
                let rv = self.lower_expr_rvalue(inner);
                if self.ml.c_is_complex(rv.c_ty) {
                    let (_re, im, elem_ssa) = self.extract_complex(rv.val, rv.ssa_ty, span);
                    RValue {
                        val: im,
                        c_ty: self.ml.complex_elem_c_ty(rv.c_ty),
                        ssa_ty: elem_ssa,
                    }
                } else {
                    let val = if self.ml.type_cache.is_float(rv.ssa_ty) {
                        self.emit(
                            rv.ssa_ty,
                            Inst::ConstFloat {
                                ty: rv.ssa_ty,
                                bits: 0,
                            },
                            Some(span),
                        )
                    } else {
                        self.emit_const_int(rv.ssa_ty, 0, Some(span))
                    };
                    RValue {
                        val,
                        c_ty: rv.c_ty,
                        ssa_ty: rv.ssa_ty,
                    }
                }
            }
            UnaryOp::Minus => {
                let rv = self.lower_expr_rvalue(inner);
                if self.ml.c_is_complex(rv.c_ty) {
                    let (re, im, elem_ssa) = self.extract_complex(rv.val, rv.ssa_ty, span);
                    let nre = self.emit(
                        elem_ssa,
                        Inst::UnaryOp {
                            op: SsaUnaryOp::FNeg,
                            operand: re,
                        },
                        Some(span),
                    );
                    let nim = self.emit(
                        elem_ssa,
                        Inst::UnaryOp {
                            op: SsaUnaryOp::FNeg,
                            operand: im,
                        },
                        Some(span),
                    );
                    let val = self.make_complex(rv.ssa_ty, nre, nim, span);
                    return RValue {
                        val,
                        c_ty: rv.c_ty,
                        ssa_ty: rv.ssa_ty,
                    };
                }
                if self.ml.type_cache.is_float(rv.ssa_ty) {
                    let val = self.emit(
                        rv.ssa_ty,
                        Inst::UnaryOp {
                            op: SsaUnaryOp::FNeg,
                            operand: rv.val,
                        },
                        Some(span),
                    );
                    RValue {
                        val,
                        c_ty: rv.c_ty,
                        ssa_ty: rv.ssa_ty,
                    }
                } else {
                    let dst_ssa = self.ml.lower_value_type(res_c_ty);
                    let ty = if self.ml.type_cache.is_int(dst_ssa) {
                        dst_ssa
                    } else {
                        rv.ssa_ty
                    };
                    let v = self.cast_int(
                        rv.val,
                        rv.ssa_ty,
                        ty,
                        self.ml.c_is_signed(rv.c_ty),
                        Some(span),
                    );
                    if self.ml.config.ubsan && self.ml.c_is_signed(res_c_ty) {
                        self.ubsan_check_signed_negate(v, res_c_ty, ty, span);
                    }
                    let z = self.emit_const_int(ty, 0, Some(span));
                    let val = self.emit(
                        ty,
                        Inst::BinOp {
                            op: BinOp::Sub,
                            lhs: z,
                            rhs: v,
                        },
                        Some(span),
                    );
                    RValue {
                        val,
                        c_ty: res_c_ty,
                        ssa_ty: ty,
                    }
                }
            }
            UnaryOp::BitNot => {
                let rv = self.lower_expr_rvalue(inner);
                let dst_ssa = self.ml.lower_value_type(res_c_ty);
                let ty = if self.ml.type_cache.is_int(dst_ssa) {
                    dst_ssa
                } else {
                    rv.ssa_ty
                };
                let v = self.cast_int(
                    rv.val,
                    rv.ssa_ty,
                    ty,
                    self.ml.c_is_signed(rv.c_ty),
                    Some(span),
                );
                let val = self.emit(
                    ty,
                    Inst::UnaryOp {
                        op: SsaUnaryOp::BitNot,
                        operand: v,
                    },
                    Some(span),
                );
                RValue {
                    val,
                    c_ty: res_c_ty,
                    ssa_ty: ty,
                }
            }
            UnaryOp::LogNot => {
                let cond = self.lower_cond_i1(inner);
                let one = self.emit_const_int(SsaTypeTable::I1, 1, Some(span));
                let inv = self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::Xor,
                        lhs: cond,
                        rhs: one,
                    },
                    Some(span),
                );
                let val = self.emit(
                    SsaTypeTable::I32,
                    Inst::ZExt {
                        val: inv,
                        to: SsaTypeTable::I32,
                    },
                    Some(span),
                );
                RValue {
                    val,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                }
            }
        }
    }

    fn resolve_vla_pointee_expr_dims(&mut self, expr: &Expr) -> Option<Vec<ValueId>> {
        match &expr.kind {
            ExprKind::Paren(inner) => self.resolve_vla_pointee_expr_dims(inner),
            ExprKind::Ident(_) => self
                .ml
                .checked
                .expr_symbol(expr.expr_id)
                .and_then(|sid| self.sym_vla_pointee_dims.get(&sid).cloned()),
            ExprKind::Cast(tn, inner) => {
                let dst_c_ty = self.ml.checked.type_name_type(tn.type_name_id);
                if matches!(self.ml.checked.types.get(dst_c_ty).kind, CTypeKind::Ptr(_))
                    && self.ml.ptr_pointee_has_runtime_dim(dst_c_ty)
                {
                    let dims = tn
                        .declarator
                        .as_ref()
                        .map(|d| {
                            self.resolve_vla_pointee_dims(
                                &tn.specs, &d.derived, dst_c_ty, false, &expr.span,
                            )
                        })
                        .unwrap_or_else(|| {
                            self.lookup_typedef_pointee_vla_dims(&tn.specs)
                                .unwrap_or_default()
                        });
                    if !dims.is_empty() {
                        return Some(dims);
                    }
                }
                self.resolve_vla_pointee_expr_dims(inner)
            }
            ExprKind::Binary(BinaryOp::Add | BinaryOp::Sub, lhs, rhs) => {
                let lty = self.ml.checked.expr_type(lhs.expr_id);
                let ptr_expr = if matches!(
                    self.ml.checked.types.get(lty).kind,
                    CTypeKind::Ptr(_) | CTypeKind::Array { .. }
                ) {
                    lhs
                } else {
                    rhs
                };
                self.resolve_vla_pointee_expr_dims(ptr_expr)
            }
            ExprKind::Index(base, idx) => {
                let bty = self.ml.checked.expr_type(base.expr_id);
                let arr_expr = if matches!(
                    self.ml.checked.types.get(bty).kind,
                    CTypeKind::Ptr(_) | CTypeKind::Array { .. }
                ) {
                    base
                } else {
                    idx
                };
                self.resolve_vla_pointee_expr_dims(arr_expr)
            }
            ExprKind::Unary(UnaryOp::Deref, inner) => self.resolve_vla_pointee_expr_dims(inner),
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                let t_expr = then_expr.as_deref().unwrap_or(cond);
                match self.ml.eval_const_bool(cond) {
                    Some(true) => self.resolve_vla_pointee_expr_dims(t_expr),
                    Some(false) => self.resolve_vla_pointee_expr_dims(else_expr),
                    None => self
                        .resolve_vla_pointee_expr_dims(t_expr)
                        .or_else(|| self.resolve_vla_pointee_expr_dims(else_expr)),
                }
            }
            ExprKind::Comma(_, rhs) => self.resolve_vla_pointee_expr_dims(rhs),
            _ => None,
        }
    }

    fn resolve_vla_sizeof_expr_dims(&mut self, expr: &Expr) -> Option<Vec<ValueId>> {
        match &expr.kind {
            ExprKind::Paren(inner) => self.resolve_vla_sizeof_expr_dims(inner),
            ExprKind::Ident(_) => {
                let sid = self.ml.checked.expr_symbol(expr.expr_id)?;
                let ty = self.ml.checked.expr_type(expr.expr_id);
                if matches!(self.ml.checked.types.get(ty).kind, CTypeKind::Ptr(_)) {
                    self.sym_vla_pointee_dims.get(&sid).cloned()
                } else {
                    self.sym_vla_dims.get(&sid).cloned()
                }
            }
            ExprKind::Cast(tn, _) => {
                let dst_c_ty = self.ml.checked.type_name_type(tn.type_name_id);
                if matches!(self.ml.checked.types.get(dst_c_ty).kind, CTypeKind::Ptr(_))
                    && self.ml.ptr_pointee_has_runtime_dim(dst_c_ty)
                {
                    let dims = tn
                        .declarator
                        .as_ref()
                        .map(|d| {
                            self.resolve_vla_pointee_dims(
                                &tn.specs, &d.derived, dst_c_ty, false, &expr.span,
                            )
                        })
                        .unwrap_or_else(|| {
                            self.lookup_typedef_pointee_vla_dims(&tn.specs)
                                .unwrap_or_default()
                        });
                    return (!dims.is_empty()).then_some(dims);
                }
                None
            }
            ExprKind::Index(base, idx) => {
                let bty = self.ml.checked.expr_type(base.expr_id);
                let arr_expr = if matches!(
                    self.ml.checked.types.get(bty).kind,
                    CTypeKind::Ptr(_) | CTypeKind::Array { .. }
                ) {
                    base
                } else {
                    idx
                };
                let expr_ty = self.ml.checked.expr_type(expr.expr_id);
                let arr_ty = self.ml.checked.expr_type(arr_expr.expr_id);
                if matches!(
                    self.ml.checked.types.get(arr_ty).kind,
                    CTypeKind::Array { .. }
                ) && matches!(self.ml.checked.types.get(expr_ty).kind, CTypeKind::Ptr(_))
                {
                    return self.resolve_vla_pointee_expr_dims(arr_expr);
                }
                let mut dims = self.resolve_vla_sizeof_expr_dims(arr_expr)?;
                if matches!(
                    self.ml.checked.types.get(arr_ty).kind,
                    CTypeKind::Array { .. }
                ) && !dims.is_empty()
                {
                    dims.remove(0);
                }
                (!dims.is_empty()).then_some(dims)
            }
            ExprKind::Unary(UnaryOp::Deref, inner) => {
                let expr_ty = self.ml.checked.expr_type(expr.expr_id);
                let inner_ty = self.ml.checked.expr_type(inner.expr_id);
                if matches!(
                    self.ml.checked.types.get(inner_ty).kind,
                    CTypeKind::Array { .. }
                ) && matches!(self.ml.checked.types.get(expr_ty).kind, CTypeKind::Ptr(_))
                {
                    return self.resolve_vla_pointee_expr_dims(inner);
                }
                let mut dims = self.resolve_vla_sizeof_expr_dims(inner)?;
                if matches!(
                    self.ml.checked.types.get(inner_ty).kind,
                    CTypeKind::Array { .. }
                ) && !dims.is_empty()
                {
                    dims.remove(0);
                }
                (!dims.is_empty()).then_some(dims)
            }
            ExprKind::Binary(BinaryOp::Add | BinaryOp::Sub, lhs, rhs) => {
                let lty = self.ml.checked.expr_type(lhs.expr_id);
                let ptr_expr = if matches!(
                    self.ml.checked.types.get(lty).kind,
                    CTypeKind::Ptr(_) | CTypeKind::Array { .. }
                ) {
                    lhs
                } else {
                    rhs
                };
                let expr_ty = self.ml.checked.expr_type(expr.expr_id);
                let pty = self.ml.checked.expr_type(ptr_expr.expr_id);
                if matches!(self.ml.checked.types.get(pty).kind, CTypeKind::Array { .. })
                    && matches!(self.ml.checked.types.get(expr_ty).kind, CTypeKind::Ptr(_))
                {
                    if let Some(pdims) = self.resolve_vla_pointee_expr_dims(ptr_expr) {
                        return Some(pdims);
                    }
                }
                let mut dims = self.resolve_vla_sizeof_expr_dims(ptr_expr)?;
                if matches!(self.ml.checked.types.get(pty).kind, CTypeKind::Array { .. })
                    && !dims.is_empty()
                {
                    dims.remove(0);
                }
                (!dims.is_empty()).then_some(dims)
            }
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                let parent_ty = self.ml.checked.expr_type(expr.expr_id);
                let parent_is_ptr =
                    matches!(self.ml.checked.types.get(parent_ty).kind, CTypeKind::Ptr(_));
                let cond_val = self.ml.eval_const_bool(cond);
                let mut pick_branch = |branch: &Expr| -> Option<Vec<ValueId>> {
                    let bty = self.ml.checked.expr_type(branch.expr_id);
                    if parent_is_ptr
                        && matches!(self.ml.checked.types.get(bty).kind, CTypeKind::Array { .. })
                    {
                        if let Some(pdims) = self.resolve_vla_pointee_expr_dims(branch) {
                            return Some(pdims);
                        }
                    }
                    let mut dims = self.resolve_vla_sizeof_expr_dims(branch)?;
                    if parent_is_ptr
                        && matches!(self.ml.checked.types.get(bty).kind, CTypeKind::Array { .. })
                        && !dims.is_empty()
                    {
                        dims.remove(0);
                    }
                    (!dims.is_empty()).then_some(dims)
                };
                let t_expr = then_expr.as_deref().unwrap_or(cond);
                match cond_val {
                    Some(true) => pick_branch(t_expr),
                    Some(false) => pick_branch(else_expr),
                    None => pick_branch(t_expr).or_else(|| pick_branch(else_expr)),
                }
            }
            ExprKind::Comma(_, rhs) => {
                let parent_ty = self.ml.checked.expr_type(expr.expr_id);
                let rhs_ty = self.ml.checked.expr_type(rhs.expr_id);
                if matches!(self.ml.checked.types.get(parent_ty).kind, CTypeKind::Ptr(_))
                    && matches!(
                        self.ml.checked.types.get(rhs_ty).kind,
                        CTypeKind::Array { .. }
                    )
                {
                    if let Some(pdims) = self.resolve_vla_pointee_expr_dims(rhs) {
                        return Some(pdims);
                    }
                }
                let mut dims = self.resolve_vla_sizeof_expr_dims(rhs)?;
                if matches!(self.ml.checked.types.get(parent_ty).kind, CTypeKind::Ptr(_))
                    && matches!(
                        self.ml.checked.types.get(rhs_ty).kind,
                        CTypeKind::Array { .. }
                    )
                    && !dims.is_empty()
                {
                    dims.remove(0);
                }
                (!dims.is_empty()).then_some(dims)
            }
            _ => None,
        }
    }

    pub(super) fn lower_short_circuit(
        &mut self,
        is_and: bool,
        lhs: &Expr,
        rhs: &Expr,
        span: &CSpan,
    ) -> RValue {
        if let Some(lv) = self.ml.eval_const_bool(lhs) {
            if !expr_has_target_label(rhs) {
                if is_and && !lv {
                    let v = self.emit_const_int(SsaTypeTable::I32, 0, Some(span));
                    return RValue {
                        val: v,
                        c_ty: CTypeArena::INT,
                        ssa_ty: SsaTypeTable::I32,
                    };
                }
                if !is_and && lv {
                    let v = self.emit_const_int(SsaTypeTable::I32, 1, Some(span));
                    return RValue {
                        val: v,
                        c_ty: CTypeArena::INT,
                        ssa_ty: SsaTypeTable::I32,
                    };
                }
                let rcond = self.lower_cond_i1(rhs);
                let rval = self.emit(
                    SsaTypeTable::I32,
                    Inst::ZExt {
                        val: rcond,
                        to: SsaTypeTable::I32,
                    },
                    Some(span),
                );
                return RValue {
                    val: rval,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                };
            }
        }
        let slot = self.emit_entry_alloca(SsaTypeTable::I32, 4);
        let lcond = self.lower_cond_i1(lhs);
        let rhs_bb = self.new_block(if is_and { "and.rhs" } else { "or.rhs" });
        let short_bb = self.new_block(if is_and { "and.false" } else { "or.true" });
        let end_bb = self.new_block(if is_and { "and.end" } else { "or.end" });

        if is_and {
            self.terminate(Term::CondBr {
                cond: lcond,
                then_bb: rhs_bb,
                else_bb: short_bb,
            });
        } else {
            self.terminate(Term::CondBr {
                cond: lcond,
                then_bb: short_bb,
                else_bb: rhs_bb,
            });
        }

        self.switch_to_block(short_bb);
        let short_val = self.emit_const_int(SsaTypeTable::I32, u128::from(!is_and), Some(span));
        self.emit(
            SsaTypeTable::VOID,
            Inst::Store {
                ptr: slot,
                val: short_val,
                align: 4,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        self.terminate(Term::Br(end_bb));

        self.switch_to_block(rhs_bb);
        let rcond = self.lower_cond_i1(rhs);
        let rval = self.emit(
            SsaTypeTable::I32,
            Inst::ZExt {
                val: rcond,
                to: SsaTypeTable::I32,
            },
            Some(span),
        );
        self.emit(
            SsaTypeTable::VOID,
            Inst::Store {
                ptr: slot,
                val: rval,
                align: 4,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        self.terminate(Term::Br(end_bb));

        self.switch_to_block(end_bb);
        let out = self.emit(
            SsaTypeTable::I32,
            Inst::Load {
                ptr: slot,
                ty: SsaTypeTable::I32,
                align: 4,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        RValue {
            val: out,
            c_ty: CTypeArena::INT,
            ssa_ty: SsaTypeTable::I32,
        }
    }

    fn lower_conditional(
        &mut self,
        cond: &Expr,
        then_expr: Option<&Expr>,
        else_expr: &Expr,
        res_c_ty: CTypeId,
        span: &CSpan,
    ) -> RValue {
        let is_void = matches!(self.ml.checked.types.get(res_c_ty).kind, CTypeKind::Void);
        let res_ssa = self.ml.lower_value_type(res_c_ty);
        if let Some(cv) = self.ml.eval_const_bool(cond) {
            if cv && !expr_has_target_label(else_expr) {
                let tv = if let Some(te) = then_expr {
                    self.lower_expr_rvalue(te)
                } else {
                    self.lower_expr_rvalue(cond)
                };
                return if is_void {
                    let z = self.emit_const_int(SsaTypeTable::I8, 0, Some(span));
                    RValue {
                        val: z,
                        c_ty: CTypeArena::VOID,
                        ssa_ty: SsaTypeTable::I8,
                    }
                } else {
                    let dims = self.decayed_vla_dims(&tv, res_c_ty);
                    let coerced = self.cast_to_ssa(tv, res_c_ty, res_ssa, Some(span));
                    if res_ssa == SsaTypeTable::PTR {
                        if let Some(d) = dims {
                            self.val_vla_dims.insert(coerced, d);
                        }
                    }
                    RValue {
                        val: coerced,
                        c_ty: res_c_ty,
                        ssa_ty: res_ssa,
                    }
                };
            }
            if !cv && !then_expr.is_some_and(expr_has_target_label) {
                let ev = self.lower_expr_rvalue(else_expr);
                return if is_void {
                    let z = self.emit_const_int(SsaTypeTable::I8, 0, Some(span));
                    RValue {
                        val: z,
                        c_ty: CTypeArena::VOID,
                        ssa_ty: SsaTypeTable::I8,
                    }
                } else {
                    let dims = self.decayed_vla_dims(&ev, res_c_ty);
                    let coerced = self.cast_to_ssa(ev, res_c_ty, res_ssa, Some(span));
                    if res_ssa == SsaTypeTable::PTR {
                        if let Some(d) = dims {
                            self.val_vla_dims.insert(coerced, d);
                        }
                    }
                    RValue {
                        val: coerced,
                        c_ty: res_c_ty,
                        ssa_ty: res_ssa,
                    }
                };
            }
        }
        let slot = if is_void {
            None
        } else {
            Some(self.emit_entry_alloca(res_ssa, self.ml.c_alignof(res_c_ty)))
        };

        // For GNU omitted middle operand `a ?: b`, evaluate `a` exactly once.
        let (cond_i1, saved_cond) = if then_expr.is_none() {
            let cv = self.lower_expr_rvalue(cond);
            let c = self.value_to_i1(cv, &cond.span);
            (c, Some(cv))
        } else {
            (self.lower_cond_i1(cond), None)
        };

        let then_bb = self.new_block("cond.then");
        let else_bb = self.new_block("cond.else");
        let end_bb = self.new_block("cond.end");
        self.terminate(Term::CondBr {
            cond: cond_i1,
            then_bb,
            else_bb,
        });

        self.switch_to_block(then_bb);
        let tv = if let Some(te) = then_expr {
            self.lower_expr_rvalue(te)
        } else {
            saved_cond.expect("saved cond for ?: ")
        };
        let tv_dims = if res_ssa == SsaTypeTable::PTR {
            self.decayed_vla_dims(&tv, res_c_ty)
        } else {
            None
        };
        if let Some(s) = slot {
            let coerced = self.cast_to_ssa(tv, res_c_ty, res_ssa, Some(span));
            self.emit(
                SsaTypeTable::VOID,
                Inst::Store {
                    ptr: s,
                    val: coerced,
                    align: self.ml.c_alignof(res_c_ty),
                    volatile: false,
                    atomic: None,
                },
                Some(span),
            );
        }
        if !self.terminated {
            self.terminate(Term::Br(end_bb));
        }

        self.switch_to_block(else_bb);
        let ev = self.lower_expr_rvalue(else_expr);
        let ev_dims = if res_ssa == SsaTypeTable::PTR {
            self.decayed_vla_dims(&ev, res_c_ty)
        } else {
            None
        };
        if let Some(s) = slot {
            let coerced = self.cast_to_ssa(ev, res_c_ty, res_ssa, Some(span));
            self.emit(
                SsaTypeTable::VOID,
                Inst::Store {
                    ptr: s,
                    val: coerced,
                    align: self.ml.c_alignof(res_c_ty),
                    volatile: false,
                    atomic: None,
                },
                Some(span),
            );
        }
        if !self.terminated {
            self.terminate(Term::Br(end_bb));
        }

        self.switch_to_block(end_bb);
        if let Some(s) = slot {
            let val = self.emit(
                res_ssa,
                Inst::Load {
                    ptr: s,
                    ty: res_ssa,
                    align: self.ml.c_alignof(res_c_ty),
                    volatile: false,
                    atomic: None,
                },
                Some(span),
            );
            if res_ssa == SsaTypeTable::PTR {
                if let Some(dims) = tv_dims.or(ev_dims) {
                    self.val_vla_dims.insert(val, dims);
                }
            }
            RValue {
                val,
                c_ty: res_c_ty,
                ssa_ty: res_ssa,
            }
        } else {
            let z = self.emit_const_int(SsaTypeTable::I8, 0, Some(span));
            RValue {
                val: z,
                c_ty: CTypeArena::VOID,
                ssa_ty: SsaTypeTable::I8,
            }
        }
    }

    fn promote_variadic_arg(&mut self, rv: RValue, span: &CSpan) -> ValueId {
        if rv.ssa_ty == SsaTypeTable::F32 {
            self.emit(
                SsaTypeTable::F64,
                Inst::FpCast {
                    op: FpCastOp::FpExt,
                    val: rv.val,
                    to: SsaTypeTable::F64,
                },
                Some(span),
            )
        } else if self
            .ml
            .type_cache
            .int_bits(rv.ssa_ty)
            .is_some_and(|b| b < 32)
        {
            self.cast_int(
                rv.val,
                rv.ssa_ty,
                SsaTypeTable::I32,
                self.ml.c_is_signed(rv.c_ty),
                Some(span),
            )
        } else {
            rv.val
        }
    }

    pub(super) fn lower_va_list_ptr(&mut self, expr: &Expr) -> ValueId {
        let c_ty = self.ml.checked.expr_type(expr.expr_id);
        if matches!(self.ml.checked.types.get(c_ty).kind, CTypeKind::Ptr(_)) {
            let rv = self.lower_expr_rvalue(expr);
            return self.ensure_ptr(rv, &expr.span);
        }
        if self.ml.va_list_decays_to_ptr() {
            let inner = unwrap_paren(expr);
            if let ExprKind::Ident(_) = &inner.kind {
                if let Some(sid) = self.ml.checked.expr_symbol(inner.expr_id) {
                    if self.decayed_va_list_params.contains(&sid) {
                        if let Some(lv) = self.locals.get(&sid).cloned() {
                            return self.emit(
                                SsaTypeTable::PTR,
                                Inst::Load {
                                    ptr: lv.ptr,
                                    ty: SsaTypeTable::PTR,
                                    align: lv.align,
                                    volatile: lv.is_volatile,
                                    atomic: None,
                                },
                                Some(&expr.span),
                            );
                        }
                    }
                }
            }
        }
        if let Some(lv) = self.try_lower_lvalue(expr) {
            lv.ptr
        } else {
            let rv = self.lower_expr_rvalue(expr);
            self.ensure_ptr(rv, &expr.span)
        }
    }

    fn lower_call(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        res_c_ty: CTypeId,
        span: &CSpan,
    ) -> RValue {
        if let ExprKind::Ident(name) = &callee.kind {
            if let Some(rv) = self.try_lower_builtin(name, args, res_c_ty, span) {
                return rv;
            }
        }

        // Resolve direct call if callee is a known or deferred inline function symbol.
        let direct_fid = {
            let inner = unwrap_paren(callee);
            if let Some(sid) = self.ml.checked.expr_symbol(inner.expr_id) {
                self.ml.ensure_func_id_by_sym(sid)
            } else if let ExprKind::Ident(name) = &inner.kind {
                self.ml.ensure_func_id_by_name(name)
            } else {
                None
            }
        };

        if let Some(fid) = direct_fid {
            let (param_tys, param_c_tys, ret_ty, variadic) =
                self.ml.func_sigs.get(&fid).cloned().unwrap_or_else(|| {
                    (Vec::new(), Vec::new(), self.ml.lower_type(res_c_ty), false)
                });
            let mut ssa_args = Vec::with_capacity(args.len());
            for (i, a) in args.iter().enumerate() {
                let rv = self.lower_expr_rvalue(a);
                let val = if let Some(&expected_ty) = param_tys.get(i) {
                    let expected_c = param_c_tys.get(i).copied().unwrap_or(rv.c_ty);
                    self.cast_to_ssa(rv, expected_c, expected_ty, Some(&a.span))
                } else {
                    self.promote_variadic_arg(rv, &a.span)
                };
                ssa_args.push(val);
            }
            // Pad missing args if C prototype mismatch occurred.
            while ssa_args.len() < param_tys.len() {
                let expected = param_tys[ssa_args.len()];
                ssa_args.push(self.emit_zero_val(expected, Some(span)));
            }
            if !variadic && ssa_args.len() > param_tys.len() {
                ssa_args.truncate(param_tys.len());
            }
            let call_val = self.emit(
                ret_ty,
                Inst::Call {
                    callee: fid,
                    args: ssa_args,
                },
                Some(span),
            );
            return if ret_ty == SsaTypeTable::VOID {
                let z = self.emit_const_int(SsaTypeTable::I8, 0, Some(span));
                RValue {
                    val: z,
                    c_ty: CTypeArena::VOID,
                    ssa_ty: SsaTypeTable::I8,
                }
            } else {
                RValue {
                    val: call_val,
                    c_ty: res_c_ty,
                    ssa_ty: ret_ty,
                }
            };
        }

        // Indirect call via function pointer.
        let callee_rv = self.lower_expr_rvalue(callee);
        let callee_ptr = self.ensure_ptr(callee_rv, &callee.span);
        let (param_tys, param_c_tys, ret_ty, variadic) =
            self.ml.lower_func_sig_with_c(callee_rv.c_ty);
        let sig_ty = self.ml.intern_type(SsaType::Func {
            params: param_tys.clone(),
            ret: ret_ty,
            variadic,
        });
        let mut ssa_args = Vec::with_capacity(args.len());
        for (i, a) in args.iter().enumerate() {
            let rv = self.lower_expr_rvalue(a);
            let val = if let Some(&expected_ty) = param_tys.get(i) {
                let expected_c = param_c_tys.get(i).copied().unwrap_or(rv.c_ty);
                self.cast_to_ssa(rv, expected_c, expected_ty, Some(&a.span))
            } else {
                self.promote_variadic_arg(rv, &a.span)
            };
            ssa_args.push(val);
        }
        while ssa_args.len() < param_tys.len() {
            let expected = param_tys[ssa_args.len()];
            ssa_args.push(self.emit_zero_val(expected, Some(span)));
        }
        if !variadic && ssa_args.len() > param_tys.len() {
            ssa_args.truncate(param_tys.len());
        }
        let call_val = self.emit(
            ret_ty,
            Inst::CallIndirect {
                callee: callee_ptr,
                sig: sig_ty,
                args: ssa_args,
            },
            Some(span),
        );
        if ret_ty == SsaTypeTable::VOID {
            let z = self.emit_const_int(SsaTypeTable::I8, 0, Some(span));
            RValue {
                val: z,
                c_ty: CTypeArena::VOID,
                ssa_ty: SsaTypeTable::I8,
            }
        } else {
            RValue {
                val: call_val,
                c_ty: res_c_ty,
                ssa_ty: ret_ty,
            }
        }
    }
}

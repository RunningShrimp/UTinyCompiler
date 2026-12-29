//! Assignment, increment/decrement, and binary operator lowering.

use crate::c_v2::lower::{FuncLower, RValue};
use crate::c_v2::types::{CTypeArena, CTypeKind, TypeId as CTypeId};
use crate::c_v2::{AssignOp, BinaryOp, Expr};
use utiny_base::diagnostic::SourceSpan;
use utiny_ir::ssa::{AtomicOrdering, BinOp, FCmpPred, GepIndex, ICmpPred, Inst, SsaTypeTable};

impl<'a, 'b> FuncLower<'a, 'b> {
    fn assign_to_binary_op(op: AssignOp) -> BinaryOp {
        match op {
            AssignOp::Mul => BinaryOp::Mul,
            AssignOp::Div => BinaryOp::Div,
            AssignOp::Rem => BinaryOp::Rem,
            AssignOp::Add => BinaryOp::Add,
            AssignOp::Sub => BinaryOp::Sub,
            AssignOp::Shl => BinaryOp::Shl,
            AssignOp::Shr => BinaryOp::Shr,
            AssignOp::BitAnd => BinaryOp::BitAnd,
            AssignOp::BitXor => BinaryOp::BitXor,
            AssignOp::BitOr => BinaryOp::BitOr,
            AssignOp::Assign => unreachable!(),
        }
    }

    pub(super) fn lower_inc_dec(
        &mut self,
        inner: &Expr,
        is_inc: bool,
        is_pre: bool,
        span: &SourceSpan,
    ) -> RValue {
        let greg = self.lookup_global_reg(inner);
        let (lv_opt, old) = if let Some((ref reg, g_c_ty)) = greg {
            (None, self.lower_global_reg_read(reg, g_c_ty, span))
        } else {
            let Some(lv) = self.try_lower_lvalue(inner) else {
                return self.lower_expr_rvalue(inner);
            };
            let old = self.load_from_lvalue(&lv, span);
            (Some(lv), old)
        };
        let next = if old.ssa_ty == SsaTypeTable::PTR {
            let step = if is_inc { 1u128 } else { (-1i128) as u128 };
            let step_v = self.emit_const_int(SsaTypeTable::I64, step, Some(span));
            let ptr = if let Some((stride_v, rem_dims)) =
                self.emit_vla_elem_stride(old.c_ty, old.val, Some(span))
            {
                let byte_off = self.emit(
                    SsaTypeTable::I64,
                    Inst::BinOp {
                        op: BinOp::Mul,
                        lhs: step_v,
                        rhs: stride_v,
                    },
                    Some(span),
                );
                let p = self.emit(
                    SsaTypeTable::PTR,
                    Inst::Gep {
                        base: old.val,
                        base_ty: SsaTypeTable::I8,
                        indices: vec![GepIndex::Elem(byte_off)],
                    },
                    Some(span),
                );
                if !rem_dims.is_empty() {
                    self.val_vla_dims.insert(p, rem_dims);
                }
                p
            } else {
                let elem_c = match self.ml.checked.types.get(old.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    _ => CTypeArena::CHAR,
                };
                let elem_ssa = self.ml.lower_value_type(elem_c);
                self.emit(
                    SsaTypeTable::PTR,
                    Inst::Gep {
                        base: old.val,
                        base_ty: elem_ssa,
                        indices: vec![GepIndex::Elem(step_v)],
                    },
                    Some(span),
                )
            };
            RValue {
                val: ptr,
                c_ty: old.c_ty,
                ssa_ty: SsaTypeTable::PTR,
            }
        } else if self.ml.type_cache.is_float(old.ssa_ty) {
            let one_bits = match self.ml.type_cache.float_bits(old.ssa_ty) {
                Some(32) => u128::from(1.0f32.to_bits()),
                Some(80) => 0x3FFF_8000_0000_0000_0000u128,
                _ => u128::from(1.0f64.to_bits()),
            };
            let one = self.emit(
                old.ssa_ty,
                Inst::ConstFloat {
                    ty: old.ssa_ty,
                    bits: one_bits,
                },
                Some(span),
            );
            let val = self.emit(
                old.ssa_ty,
                Inst::BinOp {
                    op: if is_inc { BinOp::FAdd } else { BinOp::FSub },
                    lhs: old.val,
                    rhs: one,
                },
                Some(span),
            );
            RValue {
                val,
                c_ty: old.c_ty,
                ssa_ty: old.ssa_ty,
            }
        } else if matches!(self.ml.checked.types.get(old.c_ty).kind, CTypeKind::Bool)
            && old.ssa_ty == SsaTypeTable::I8
        {
            // ISO C11 §6.3.1.2: bool + 1 is always 1; bool - 1 normalizes to old ^ 1 (0->1, 1->0).
            let one = self.emit_const_int(SsaTypeTable::I8, 1, Some(span));
            let val = if is_inc {
                one
            } else {
                self.emit(
                    SsaTypeTable::I8,
                    Inst::BinOp {
                        op: BinOp::Xor,
                        lhs: old.val,
                        rhs: one,
                    },
                    Some(span),
                )
            };
            RValue {
                val,
                c_ty: CTypeArena::BOOL,
                ssa_ty: SsaTypeTable::I8,
            }
        } else {
            let one = self.emit_const_int(old.ssa_ty, 1, Some(span));
            let val = self.emit(
                old.ssa_ty,
                Inst::BinOp {
                    op: if is_inc { BinOp::Add } else { BinOp::Sub },
                    lhs: old.val,
                    rhs: one,
                },
                Some(span),
            );
            if self.ml.config.ubsan
                && self.ml.c_is_signed(old.c_ty)
                && self
                    .ml
                    .type_cache
                    .int_bits(old.ssa_ty)
                    .is_some_and(|b| b >= 32)
            {
                self.ubsan_check_signed_add_sub(
                    is_inc, old.val, one, val, old.c_ty, old.ssa_ty, span,
                );
            }
            RValue {
                val,
                c_ty: old.c_ty,
                ssa_ty: old.ssa_ty,
            }
        };
        let stored = if let Some((reg, g_c_ty)) = greg {
            self.lower_global_reg_write(&reg, g_c_ty, next, span)
        } else {
            let lv = lv_opt.expect("non-register inc/dec has lvalue");
            if let Some(bf) = lv.bitfield {
                self.store_bitfield(lv.ptr, bf, lv.c_ty, lv.is_volatile, next, span)
            } else {
                self.store_to_ptr(
                    lv.ptr,
                    lv.c_ty,
                    lv.align,
                    lv.is_volatile,
                    lv.is_atomic,
                    next,
                    span,
                )
            }
        };
        if is_pre { stored } else { old }
    }

    pub(super) fn lower_assign(
        &mut self,
        op: AssignOp,
        lhs: &Expr,
        rhs: &Expr,
        span: &SourceSpan,
    ) -> RValue {
        if let Some((reg, g_c_ty)) = self.lookup_global_reg(lhs) {
            if op == AssignOp::Assign {
                let rv = self.lower_expr_rvalue(rhs);
                return self.lower_global_reg_write(&reg, g_c_ty, rv, span);
            }
            let bin_op = Self::assign_to_binary_op(op);
            let old = self.lower_global_reg_read(&reg, g_c_ty, span);
            let rhs_rv = self.lower_expr_rvalue(rhs);
            let res = self.lower_binary_values(bin_op, old, rhs_rv, g_c_ty, span);
            return self.lower_global_reg_write(&reg, g_c_ty, res, span);
        }
        let Some(lv) = self.try_lower_lvalue(lhs) else {
            return self.lower_expr_rvalue(rhs);
        };
        if op == AssignOp::Assign {
            // Struct/union copy via Memcpy when rhs is an lvalue record.
            if self.ml.c_is_record(lv.c_ty).is_some() {
                if let Some(src_lv) = self.try_lower_lvalue(rhs) {
                    if self.ml.config.ubsan {
                        self.ubsan_check_lvalue_bases(&lv.member_bases, span);
                        self.ubsan_check_lvalue_bases(&src_lv.member_bases, span);
                        self.ubsan_check_type_mismatch(lv.ptr, lv.c_ty, lv.align, true, span);
                        self.ubsan_check_type_mismatch(
                            src_lv.ptr,
                            src_lv.c_ty,
                            src_lv.align,
                            false,
                            span,
                        );
                    }
                    let sz = self.ml.c_sizeof(lv.c_ty);
                    if sz > 0 {
                        let len_v =
                            self.emit_const_int(SsaTypeTable::I64, u128::from(sz), Some(span));
                        self.emit(
                            SsaTypeTable::VOID,
                            Inst::Memcpy {
                                dst: lv.ptr,
                                src: src_lv.ptr,
                                len: len_v,
                                volatile: lv.is_volatile || src_lv.is_volatile,
                                allow_overlap: false,
                            },
                            Some(span),
                        );
                    }
                    let ssa_ty = self.ml.lower_value_type(lv.c_ty);
                    let atomic = if lv.is_atomic {
                        Some(AtomicOrdering::SeqCst)
                    } else {
                        None
                    };
                    let val = self.emit(
                        ssa_ty,
                        Inst::Load {
                            ptr: lv.ptr,
                            ty: ssa_ty,
                            align: lv.align,
                            volatile: lv.is_volatile,
                            atomic,
                        },
                        Some(span),
                    );
                    return RValue {
                        val,
                        c_ty: lv.c_ty,
                        ssa_ty,
                    };
                }
            }
            let rv = self.lower_expr_rvalue(rhs);
            if self.ml.config.ubsan {
                self.ubsan_check_lvalue_bases(&lv.member_bases, span);
            }
            if let Some(bf) = lv.bitfield {
                return self.store_bitfield(lv.ptr, bf, lv.c_ty, lv.is_volatile, rv, span);
            }
            return self.store_to_ptr(
                lv.ptr,
                lv.c_ty,
                lv.align,
                lv.is_volatile,
                lv.is_atomic,
                rv,
                span,
            );
        }

        let bin_op = Self::assign_to_binary_op(op);
        let old = self.load_from_lvalue(&lv, span);
        let rhs_rv = self.lower_expr_rvalue(rhs);
        let res = self.lower_binary_values(bin_op, old, rhs_rv, lv.c_ty, span);
        if let Some(bf) = lv.bitfield {
            self.store_bitfield(lv.ptr, bf, lv.c_ty, lv.is_volatile, res, span)
        } else {
            self.store_to_ptr(
                lv.ptr,
                lv.c_ty,
                lv.align,
                lv.is_volatile,
                lv.is_atomic,
                res,
                span,
            )
        }
    }

    pub(super) fn lower_binary(
        &mut self,
        op: BinaryOp,
        lhs: &Expr,
        rhs: &Expr,
        res_c_ty: CTypeId,
        span: &SourceSpan,
    ) -> RValue {
        if matches!(op, BinaryOp::LogAnd | BinaryOp::LogOr) {
            return self.lower_short_circuit(op == BinaryOp::LogAnd, lhs, rhs, span);
        }
        let l = self.lower_expr_rvalue(lhs);
        let r = self.lower_expr_rvalue(rhs);
        self.lower_binary_values(op, l, r, res_c_ty, span)
    }

    fn lower_binary_values(
        &mut self,
        op: BinaryOp,
        l: RValue,
        r: RValue,
        res_c_ty: CTypeId,
        span: &SourceSpan,
    ) -> RValue {
        // Pointer arithmetic: ptr + int, int + ptr, ptr - int, ptr - ptr.
        let l_is_ptr = l.ssa_ty == SsaTypeTable::PTR;
        let r_is_ptr = r.ssa_ty == SsaTypeTable::PTR;
        if (l_is_ptr || r_is_ptr) && matches!(op, BinaryOp::Add | BinaryOp::Sub) {
            if op == BinaryOp::Add {
                let (ptr_rv, idx_rv) = if l_is_ptr { (l, r) } else { (r, l) };
                let idx_i64 = self.cast_int(
                    idx_rv.val,
                    idx_rv.ssa_ty,
                    SsaTypeTable::I64,
                    self.ml.c_is_signed(idx_rv.c_ty),
                    Some(span),
                );
                let val = if let Some((stride_v, rem_dims)) =
                    self.emit_vla_elem_stride(ptr_rv.c_ty, ptr_rv.val, Some(span))
                {
                    let byte_off = self.emit(
                        SsaTypeTable::I64,
                        Inst::BinOp {
                            op: BinOp::Mul,
                            lhs: idx_i64,
                            rhs: stride_v,
                        },
                        Some(span),
                    );
                    let p = self.emit(
                        SsaTypeTable::PTR,
                        Inst::Gep {
                            base: ptr_rv.val,
                            base_ty: SsaTypeTable::I8,
                            indices: vec![GepIndex::Elem(byte_off)],
                        },
                        Some(span),
                    );
                    if !rem_dims.is_empty() {
                        self.val_vla_dims.insert(p, rem_dims);
                    }
                    p
                } else {
                    let elem_c = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
                        CTypeKind::Ptr(p) => p,
                        CTypeKind::Array { elem, .. } => elem,
                        _ => CTypeArena::CHAR,
                    };
                    let elem_ssa = self.ml.lower_value_type(elem_c);
                    self.emit(
                        SsaTypeTable::PTR,
                        Inst::Gep {
                            base: ptr_rv.val,
                            base_ty: elem_ssa,
                            indices: vec![GepIndex::Elem(idx_i64)],
                        },
                        Some(span),
                    )
                };
                return RValue {
                    val,
                    c_ty: ptr_rv.c_ty,
                    ssa_ty: SsaTypeTable::PTR,
                };
            }
            if l_is_ptr && r_is_ptr {
                let diff_ty = self.ml.ptr_int_ty;
                let li = self.emit(
                    diff_ty,
                    Inst::PtrToInt {
                        val: l.val,
                        to: diff_ty,
                    },
                    Some(span),
                );
                let ri = self.emit(
                    diff_ty,
                    Inst::PtrToInt {
                        val: r.val,
                        to: diff_ty,
                    },
                    Some(span),
                );
                let diff = self.emit(
                    diff_ty,
                    Inst::BinOp {
                        op: BinOp::Sub,
                        lhs: li,
                        rhs: ri,
                    },
                    Some(span),
                );
                let out = if let Some((stride_v, _)) = self
                    .emit_vla_elem_stride(l.c_ty, l.val, Some(span))
                    .or_else(|| self.emit_vla_elem_stride(r.c_ty, r.val, Some(span)))
                {
                    let stride_d =
                        self.cast_int(stride_v, SsaTypeTable::I64, diff_ty, false, Some(span));
                    self.emit(
                        diff_ty,
                        Inst::BinOp {
                            op: BinOp::SDiv,
                            lhs: diff,
                            rhs: stride_d,
                        },
                        Some(span),
                    )
                } else {
                    let elem_c = match self.ml.checked.types.get(l.c_ty).kind {
                        CTypeKind::Ptr(p) => p,
                        CTypeKind::Array { elem, .. } => elem,
                        _ => CTypeArena::CHAR,
                    };
                    if self.ml.checked.types.opaque_builtin_name(elem_c).is_some() {
                        let _ = self.ml.lower_type(elem_c);
                    }
                    let elem_sz = self.ml.c_sizeof(elem_c).max(1);
                    if elem_sz > 1 {
                        let sz_v = self.emit_const_int(diff_ty, u128::from(elem_sz), Some(span));
                        self.emit(
                            diff_ty,
                            Inst::BinOp {
                                op: BinOp::SDiv,
                                lhs: diff,
                                rhs: sz_v,
                            },
                            Some(span),
                        )
                    } else {
                        diff
                    }
                };
                return RValue {
                    val: out,
                    c_ty: res_c_ty,
                    ssa_ty: diff_ty,
                };
            }
            if l_is_ptr {
                let idx_i64 = self.cast_int(
                    r.val,
                    r.ssa_ty,
                    SsaTypeTable::I64,
                    self.ml.c_is_signed(r.c_ty),
                    Some(span),
                );
                let z = self.emit_const_int(SsaTypeTable::I64, 0, Some(span));
                let neg = self.emit(
                    SsaTypeTable::I64,
                    Inst::BinOp {
                        op: BinOp::Sub,
                        lhs: z,
                        rhs: idx_i64,
                    },
                    Some(span),
                );
                let val = if let Some((stride_v, rem_dims)) =
                    self.emit_vla_elem_stride(l.c_ty, l.val, Some(span))
                {
                    let byte_off = self.emit(
                        SsaTypeTable::I64,
                        Inst::BinOp {
                            op: BinOp::Mul,
                            lhs: neg,
                            rhs: stride_v,
                        },
                        Some(span),
                    );
                    let p = self.emit(
                        SsaTypeTable::PTR,
                        Inst::Gep {
                            base: l.val,
                            base_ty: SsaTypeTable::I8,
                            indices: vec![GepIndex::Elem(byte_off)],
                        },
                        Some(span),
                    );
                    if !rem_dims.is_empty() {
                        self.val_vla_dims.insert(p, rem_dims);
                    }
                    p
                } else {
                    let elem_c = match self.ml.checked.types.get(l.c_ty).kind {
                        CTypeKind::Ptr(p) => p,
                        CTypeKind::Array { elem, .. } => elem,
                        _ => CTypeArena::CHAR,
                    };
                    let elem_ssa = self.ml.lower_value_type(elem_c);
                    self.emit(
                        SsaTypeTable::PTR,
                        Inst::Gep {
                            base: l.val,
                            base_ty: elem_ssa,
                            indices: vec![GepIndex::Elem(neg)],
                        },
                        Some(span),
                    )
                };
                return RValue {
                    val,
                    c_ty: l.c_ty,
                    ssa_ty: SsaTypeTable::PTR,
                };
            }
        }

        // Pointer comparisons.
        if (l_is_ptr || r_is_ptr)
            && matches!(
                op,
                BinaryOp::Eq
                    | BinaryOp::Ne
                    | BinaryOp::Lt
                    | BinaryOp::Le
                    | BinaryOp::Gt
                    | BinaryOp::Ge
            )
        {
            let lv = self.ensure_ptr(l, span);
            let rv = self.ensure_ptr(r, span);
            let pred = match op {
                BinaryOp::Eq => ICmpPred::Eq,
                BinaryOp::Ne => ICmpPred::Ne,
                BinaryOp::Lt => ICmpPred::Ult,
                BinaryOp::Le => ICmpPred::Ule,
                BinaryOp::Gt => ICmpPred::Ugt,
                BinaryOp::Ge => ICmpPred::Uge,
                _ => unreachable!(),
            };
            let cmp = self.emit(
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred,
                    lhs: lv,
                    rhs: rv,
                },
                Some(span),
            );
            let val = self.emit(
                SsaTypeTable::I32,
                Inst::ZExt {
                    val: cmp,
                    to: SsaTypeTable::I32,
                },
                Some(span),
            );
            return RValue {
                val,
                c_ty: CTypeArena::INT,
                ssa_ty: SsaTypeTable::I32,
            };
        }

        // Complex arithmetic.
        if self.ml.c_is_complex(l.c_ty) || self.ml.c_is_complex(r.c_ty) {
            let common_c = self.ml.checked.types.usual_arith(l.c_ty, r.c_ty);
            let common_ssa = self.ml.lower_value_type(common_c);
            let lc = self.cast_to_ssa(l, common_c, common_ssa, Some(span));
            let rc = self.cast_to_ssa(r, common_c, common_ssa, Some(span));
            let (ar, ai, et) = self.extract_complex(lc, common_ssa, span);
            let (br, bi, _) = self.extract_complex(rc, common_ssa, span);
            let (cr, ci) = match op {
                BinaryOp::Add => (
                    self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FAdd,
                            lhs: ar,
                            rhs: br,
                        },
                        Some(span),
                    ),
                    self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FAdd,
                            lhs: ai,
                            rhs: bi,
                        },
                        Some(span),
                    ),
                ),
                BinaryOp::Sub => (
                    self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FSub,
                            lhs: ar,
                            rhs: br,
                        },
                        Some(span),
                    ),
                    self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FSub,
                            lhs: ai,
                            rhs: bi,
                        },
                        Some(span),
                    ),
                ),
                BinaryOp::Mul => {
                    let arbr = self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FMul,
                            lhs: ar,
                            rhs: br,
                        },
                        Some(span),
                    );
                    let aibi = self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FMul,
                            lhs: ai,
                            rhs: bi,
                        },
                        Some(span),
                    );
                    let arbi = self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FMul,
                            lhs: ar,
                            rhs: bi,
                        },
                        Some(span),
                    );
                    let aibr = self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FMul,
                            lhs: ai,
                            rhs: br,
                        },
                        Some(span),
                    );
                    (
                        self.emit(
                            et,
                            Inst::BinOp {
                                op: BinOp::FSub,
                                lhs: arbr,
                                rhs: aibi,
                            },
                            Some(span),
                        ),
                        self.emit(
                            et,
                            Inst::BinOp {
                                op: BinOp::FAdd,
                                lhs: arbi,
                                rhs: aibr,
                            },
                            Some(span),
                        ),
                    )
                }
                BinaryOp::Div => {
                    let br2 = self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FMul,
                            lhs: br,
                            rhs: br,
                        },
                        Some(span),
                    );
                    let bi2 = self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FMul,
                            lhs: bi,
                            rhs: bi,
                        },
                        Some(span),
                    );
                    let den = self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FAdd,
                            lhs: br2,
                            rhs: bi2,
                        },
                        Some(span),
                    );
                    let arbr = self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FMul,
                            lhs: ar,
                            rhs: br,
                        },
                        Some(span),
                    );
                    let aibi = self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FMul,
                            lhs: ai,
                            rhs: bi,
                        },
                        Some(span),
                    );
                    let aibr = self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FMul,
                            lhs: ai,
                            rhs: br,
                        },
                        Some(span),
                    );
                    let arbi = self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FMul,
                            lhs: ar,
                            rhs: bi,
                        },
                        Some(span),
                    );
                    let nr = self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FAdd,
                            lhs: arbr,
                            rhs: aibi,
                        },
                        Some(span),
                    );
                    let ni = self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FSub,
                            lhs: aibr,
                            rhs: arbi,
                        },
                        Some(span),
                    );
                    (
                        self.emit(
                            et,
                            Inst::BinOp {
                                op: BinOp::FDiv,
                                lhs: nr,
                                rhs: den,
                            },
                            Some(span),
                        ),
                        self.emit(
                            et,
                            Inst::BinOp {
                                op: BinOp::FDiv,
                                lhs: ni,
                                rhs: den,
                            },
                            Some(span),
                        ),
                    )
                }
                BinaryOp::Eq | BinaryOp::Ne => {
                    let eq_r = self.emit(
                        SsaTypeTable::I1,
                        Inst::FCmp {
                            pred: FCmpPred::Oeq,
                            lhs: ar,
                            rhs: br,
                        },
                        Some(span),
                    );
                    let eq_i = self.emit(
                        SsaTypeTable::I1,
                        Inst::FCmp {
                            pred: FCmpPred::Oeq,
                            lhs: ai,
                            rhs: bi,
                        },
                        Some(span),
                    );
                    let both = self.emit(
                        SsaTypeTable::I1,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: eq_r,
                            rhs: eq_i,
                        },
                        Some(span),
                    );
                    let b = if op == BinaryOp::Ne {
                        let one = self.emit_const_int(SsaTypeTable::I1, 1, Some(span));
                        self.emit(
                            SsaTypeTable::I1,
                            Inst::BinOp {
                                op: BinOp::Xor,
                                lhs: both,
                                rhs: one,
                            },
                            Some(span),
                        )
                    } else {
                        both
                    };
                    let out = self.emit(
                        SsaTypeTable::I32,
                        Inst::ZExt {
                            val: b,
                            to: SsaTypeTable::I32,
                        },
                        Some(span),
                    );
                    return RValue {
                        val: out,
                        c_ty: CTypeArena::INT,
                        ssa_ty: SsaTypeTable::I32,
                    };
                }
                _ => (ar, ai),
            };
            let val = self.make_complex(common_ssa, cr, ci, span);
            return RValue {
                val,
                c_ty: common_c,
                ssa_ty: common_ssa,
            };
        }

        let common_c = if matches!(op, BinaryOp::Shl | BinaryOp::Shr) {
            self.ml.checked.types.int_promote(l.c_ty)
        } else {
            self.ml.checked.types.usual_arith(l.c_ty, r.c_ty)
        };
        let common_ssa = self.ml.lower_value_type(common_c);

        if self.ml.type_cache.is_float(common_ssa) {
            let lv = self.cast_to_ssa(l, common_c, common_ssa, Some(span));
            let rv = self.cast_to_ssa(r, common_c, common_ssa, Some(span));
            if matches!(
                op,
                BinaryOp::Eq
                    | BinaryOp::Ne
                    | BinaryOp::Lt
                    | BinaryOp::Le
                    | BinaryOp::Gt
                    | BinaryOp::Ge
            ) {
                let pred = match op {
                    BinaryOp::Eq => FCmpPred::Oeq,
                    BinaryOp::Ne => FCmpPred::Une,
                    BinaryOp::Lt => FCmpPred::Olt,
                    BinaryOp::Le => FCmpPred::Ole,
                    BinaryOp::Gt => FCmpPred::Ogt,
                    BinaryOp::Ge => FCmpPred::Oge,
                    _ => unreachable!(),
                };
                let cmp = self.emit(
                    SsaTypeTable::I1,
                    Inst::FCmp {
                        pred,
                        lhs: lv,
                        rhs: rv,
                    },
                    Some(span),
                );
                let val = self.emit(
                    SsaTypeTable::I32,
                    Inst::ZExt {
                        val: cmp,
                        to: SsaTypeTable::I32,
                    },
                    Some(span),
                );
                return RValue {
                    val,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                };
            }
            let fop = match op {
                BinaryOp::Add => BinOp::FAdd,
                BinaryOp::Sub => BinOp::FSub,
                BinaryOp::Mul => BinOp::FMul,
                BinaryOp::Div => BinOp::FDiv,
                BinaryOp::Rem => BinOp::FRem,
                _ => BinOp::FAdd,
            };
            let val = self.emit(
                common_ssa,
                Inst::BinOp {
                    op: fop,
                    lhs: lv,
                    rhs: rv,
                },
                Some(span),
            );
            return RValue {
                val,
                c_ty: common_c,
                ssa_ty: common_ssa,
            };
        }

        // Integer ops.
        let int_ssa = if self.ml.type_cache.is_int(common_ssa) {
            common_ssa
        } else {
            SsaTypeTable::I32
        };
        let signed = self.ml.c_is_signed(common_c);
        let lv = self.cast_to_ssa(l, common_c, int_ssa, Some(span));
        let shift_rhs_ubsan = if self.ml.config.ubsan && matches!(op, BinaryOp::Shl | BinaryOp::Shr)
        {
            let r_prom_c = self.ml.checked.types.int_promote(r.c_ty);
            let r_prom_ssa = self.ml.lower_value_type(r_prom_c);
            let r_orig = self.cast_to_ssa(r, r_prom_c, r_prom_ssa, Some(span));
            Some((r_orig, r_prom_c, r_prom_ssa))
        } else {
            None
        };
        let rv = self.cast_to_ssa(r, common_c, int_ssa, Some(span));

        if matches!(
            op,
            BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge
        ) {
            let pred = match (op, signed) {
                (BinaryOp::Eq, _) => ICmpPred::Eq,
                (BinaryOp::Ne, _) => ICmpPred::Ne,
                (BinaryOp::Lt, true) => ICmpPred::Slt,
                (BinaryOp::Lt, false) => ICmpPred::Ult,
                (BinaryOp::Le, true) => ICmpPred::Sle,
                (BinaryOp::Le, false) => ICmpPred::Ule,
                (BinaryOp::Gt, true) => ICmpPred::Sgt,
                (BinaryOp::Gt, false) => ICmpPred::Ugt,
                (BinaryOp::Ge, true) => ICmpPred::Sge,
                (BinaryOp::Ge, false) => ICmpPred::Uge,
                _ => unreachable!(),
            };
            let cmp = self.emit(
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred,
                    lhs: lv,
                    rhs: rv,
                },
                Some(span),
            );
            let val = self.emit(
                SsaTypeTable::I32,
                Inst::ZExt {
                    val: cmp,
                    to: SsaTypeTable::I32,
                },
                Some(span),
            );
            return RValue {
                val,
                c_ty: CTypeArena::INT,
                ssa_ty: SsaTypeTable::I32,
            };
        }

        if self.ml.config.ubsan {
            match op {
                BinaryOp::Mul if signed => {
                    self.ubsan_check_signed_mul(lv, rv, common_c, int_ssa, span);
                }
                BinaryOp::Div | BinaryOp::Rem => {
                    self.ubsan_check_divrem(signed, lv, rv, common_c, int_ssa, span);
                }
                BinaryOp::Shl | BinaryOp::Shr => {
                    if let Some((r_orig, r_prom_c, r_prom_ssa)) = shift_rhs_ubsan {
                        self.ubsan_check_shift(
                            op == BinaryOp::Shl,
                            lv,
                            common_c,
                            int_ssa,
                            r_orig,
                            r_prom_c,
                            r_prom_ssa,
                            span,
                        );
                    }
                }
                _ => {}
            }
        }

        let iop = match (op, signed) {
            (BinaryOp::Add, _) => BinOp::Add,
            (BinaryOp::Sub, _) => BinOp::Sub,
            (BinaryOp::Mul, _) => BinOp::Mul,
            (BinaryOp::Div, true) => BinOp::SDiv,
            (BinaryOp::Div, false) => BinOp::UDiv,
            (BinaryOp::Rem, true) => BinOp::SRem,
            (BinaryOp::Rem, false) => BinOp::URem,
            (BinaryOp::Shl, _) => BinOp::Shl,
            (BinaryOp::Shr, true) => BinOp::AShr,
            (BinaryOp::Shr, false) => BinOp::LShr,
            (BinaryOp::BitAnd, _) => BinOp::And,
            (BinaryOp::BitXor, _) => BinOp::Xor,
            (BinaryOp::BitOr, _) => BinOp::Or,
            _ => BinOp::Add,
        };
        let val = self.emit(
            int_ssa,
            Inst::BinOp {
                op: iop,
                lhs: lv,
                rhs: rv,
            },
            Some(span),
        );
        if self.ml.config.ubsan && signed && matches!(op, BinaryOp::Add | BinaryOp::Sub) {
            self.ubsan_check_signed_add_sub(
                op == BinaryOp::Add,
                lv,
                rv,
                val,
                common_c,
                int_ssa,
                span,
            );
        }
        RValue {
            val,
            c_ty: common_c,
            ssa_ty: int_ssa,
        }
    }
}

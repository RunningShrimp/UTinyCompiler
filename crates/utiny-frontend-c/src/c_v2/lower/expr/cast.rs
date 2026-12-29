//! Scalar/complex/pointer casts and boolean condition conversions.

use crate::c_v2::Expr;
use crate::c_v2::lower::{FuncLower, RValue};
use crate::c_v2::types::{CTypeKind, TypeId as CTypeId};
use utiny_base::diagnostic::SourceSpan;
use utiny_ir::ssa::{
    BinOp, FCmpPred, FpCastOp, GepIndex, ICmpPred, Inst, SsaType, SsaTypeTable,
    TypeId as SsaTypeId, ValueId,
};

impl<'a, 'b> FuncLower<'a, 'b> {
    pub(super) fn make_complex(
        &mut self,
        comp_ssa: SsaTypeId,
        re: ValueId,
        im: ValueId,
        span: &SourceSpan,
    ) -> ValueId {
        let elem_ssa = match self.ml.type_cache.get(comp_ssa) {
            Some(SsaType::Struct { fields, .. }) => fields[0],
            _ => SsaTypeTable::F64,
        };
        let elem_align = self
            .ml
            .type_cache
            .align_of(&self.ml.config.target, elem_ssa)
            .unwrap_or(8) as u32;
        let slot = self.emit_entry_alloca(comp_ssa, elem_align);
        let zero_idx = self.emit_const_int(SsaTypeTable::I64, 0, Some(span));
        let re_ptr = self.emit(
            SsaTypeTable::PTR,
            Inst::Gep {
                base: slot,
                base_ty: comp_ssa,
                indices: vec![GepIndex::Elem(zero_idx), GepIndex::Field(0)],
            },
            Some(span),
        );
        self.emit(
            SsaTypeTable::VOID,
            Inst::Store {
                ptr: re_ptr,
                val: re,
                align: elem_align,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        let im_ptr = self.emit(
            SsaTypeTable::PTR,
            Inst::Gep {
                base: slot,
                base_ty: comp_ssa,
                indices: vec![GepIndex::Elem(zero_idx), GepIndex::Field(1)],
            },
            Some(span),
        );
        self.emit(
            SsaTypeTable::VOID,
            Inst::Store {
                ptr: im_ptr,
                val: im,
                align: elem_align,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        self.emit(
            comp_ssa,
            Inst::Load {
                ptr: slot,
                ty: comp_ssa,
                align: elem_align,
                volatile: false,
                atomic: None,
            },
            Some(span),
        )
    }

    pub(super) fn extract_complex(
        &mut self,
        val: ValueId,
        comp_ssa: SsaTypeId,
        span: &SourceSpan,
    ) -> (ValueId, ValueId, SsaTypeId) {
        let elem_ssa = match self.ml.type_cache.get(comp_ssa) {
            Some(SsaType::Struct { fields, .. }) => fields[0],
            _ => SsaTypeTable::F64,
        };
        let re = self.emit(
            elem_ssa,
            Inst::ExtractValue {
                agg: val,
                agg_ty: comp_ssa,
                indices: vec![0],
            },
            Some(span),
        );
        let im = self.emit(
            elem_ssa,
            Inst::ExtractValue {
                agg: val,
                agg_ty: comp_ssa,
                indices: vec![1],
            },
            Some(span),
        );
        (re, im, elem_ssa)
    }

    pub(super) fn ensure_ptr(&mut self, rv: RValue, span: &SourceSpan) -> ValueId {
        if rv.ssa_ty == SsaTypeTable::PTR {
            rv.val
        } else if self.ml.type_cache.is_int(rv.ssa_ty) {
            self.emit(
                SsaTypeTable::PTR,
                Inst::IntToPtr {
                    val: rv.val,
                    to: SsaTypeTable::PTR,
                },
                Some(span),
            )
        } else {
            self.emit(SsaTypeTable::PTR, Inst::ConstNull, Some(span))
        }
    }

    pub(in crate::c_v2::lower) fn lower_cond_i1(&mut self, expr: &Expr) -> ValueId {
        let rv = self.lower_expr_rvalue(expr);
        self.value_to_i1(rv, &expr.span)
    }

    pub(super) fn value_to_i1(&mut self, rv: RValue, span: &SourceSpan) -> ValueId {
        if rv.ssa_ty == SsaTypeTable::I1 {
            rv.val
        } else if self.ml.type_cache.is_int(rv.ssa_ty) {
            let z = self.emit_const_int(rv.ssa_ty, 0, Some(span));
            self.emit(
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred: ICmpPred::Ne,
                    lhs: rv.val,
                    rhs: z,
                },
                Some(span),
            )
        } else if self.ml.type_cache.is_float(rv.ssa_ty) {
            let z = self.emit(
                rv.ssa_ty,
                Inst::ConstFloat {
                    ty: rv.ssa_ty,
                    bits: 0,
                },
                Some(span),
            );
            self.emit(
                SsaTypeTable::I1,
                Inst::FCmp {
                    pred: FCmpPred::Une,
                    lhs: rv.val,
                    rhs: z,
                },
                Some(span),
            )
        } else if rv.ssa_ty == SsaTypeTable::PTR {
            let z = self.emit(SsaTypeTable::PTR, Inst::ConstNull, Some(span));
            self.emit(
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred: ICmpPred::Ne,
                    lhs: rv.val,
                    rhs: z,
                },
                Some(span),
            )
        } else if self.ml.c_is_complex(rv.c_ty) {
            let (re, im, et) = self.extract_complex(rv.val, rv.ssa_ty, span);
            let z = self.emit(et, Inst::ConstFloat { ty: et, bits: 0 }, Some(span));
            let rnz = self.emit(
                SsaTypeTable::I1,
                Inst::FCmp {
                    pred: FCmpPred::Une,
                    lhs: re,
                    rhs: z,
                },
                Some(span),
            );
            let inz = self.emit(
                SsaTypeTable::I1,
                Inst::FCmp {
                    pred: FCmpPred::Une,
                    lhs: im,
                    rhs: z,
                },
                Some(span),
            );
            self.emit(
                SsaTypeTable::I1,
                Inst::BinOp {
                    op: BinOp::Or,
                    lhs: rnz,
                    rhs: inz,
                },
                Some(span),
            )
        } else {
            self.emit_const_int(SsaTypeTable::I1, 1, Some(span))
        }
    }

    pub(super) fn cast_value(
        &mut self,
        rv: RValue,
        dst_c_ty: CTypeId,
        span: &SourceSpan,
    ) -> RValue {
        let dst_ssa = self.ml.lower_value_type(dst_c_ty);
        let val = self.cast_to_ssa(rv, dst_c_ty, dst_ssa, Some(span));
        RValue {
            val,
            c_ty: dst_c_ty,
            ssa_ty: dst_ssa,
        }
    }

    pub(in crate::c_v2::lower) fn cast_to_ssa(
        &mut self,
        rv: RValue,
        dst_c_ty: CTypeId,
        dst_ssa: SsaTypeId,
        span: Option<&SourceSpan>,
    ) -> ValueId {
        let dummy_span = SourceSpan {
            file: String::new(),
            start: 0,
            end: 0,
        };
        let sp = span.unwrap_or(&dummy_span);

        // _Bool normalization (non-zero -> 1, zero -> 0).
        // Must run BEFORE both the same-SSA-type fast path (P0 #3: char/u8 -> _Bool)
        // and the complex-to-real extraction (P0 #5: _Complex -> _Bool must check im too).
        if matches!(self.ml.checked.types.get(dst_c_ty).kind, CTypeKind::Bool)
            && dst_ssa == SsaTypeTable::I8
            && !matches!(self.ml.checked.types.get(rv.c_ty).kind, CTypeKind::Bool)
        {
            let b = self.value_to_i1(rv, sp);
            return self.emit(
                SsaTypeTable::I8,
                Inst::ZExt {
                    val: b,
                    to: SsaTypeTable::I8,
                },
                Some(sp),
            );
        }

        if rv.ssa_ty == dst_ssa {
            return rv.val;
        }

        // Complex <-> real / int / complex conversions.
        if self.ml.c_is_complex(dst_c_ty)
            && matches!(self.ml.type_cache.get(dst_ssa), Some(SsaType::Struct { fields, .. }) if fields.len() == 2)
        {
            let elem_c = self.ml.complex_elem_c_ty(dst_c_ty);
            let elem_ssa = self.ml.lower_value_type(elem_c);
            if self.ml.c_is_complex(rv.c_ty) {
                let (re, im, src_et) = self.extract_complex(rv.val, rv.ssa_ty, sp);
                let cre = self.cast_float_or_int(re, src_et, elem_ssa, false, true, sp);
                let cim = self.cast_float_or_int(im, src_et, elem_ssa, false, true, sp);
                return self.make_complex(dst_ssa, cre, cim, sp);
            }
            let re = self.cast_float_or_int(
                rv.val,
                rv.ssa_ty,
                elem_ssa,
                self.ml.c_is_signed(rv.c_ty),
                true,
                sp,
            );
            let zero = self.emit(
                elem_ssa,
                Inst::ConstFloat {
                    ty: elem_ssa,
                    bits: 0,
                },
                Some(sp),
            );
            return self.make_complex(dst_ssa, re, zero, sp);
        }
        if self.ml.c_is_complex(rv.c_ty) {
            let (re, _, src_et) = self.extract_complex(rv.val, rv.ssa_ty, sp);
            return self.cast_float_or_int(
                re,
                src_et,
                dst_ssa,
                self.ml.c_is_signed(rv.c_ty),
                self.ml.c_is_signed(dst_c_ty),
                sp,
            );
        }

        let src_is_int = self.ml.type_cache.is_int(rv.ssa_ty);
        let dst_is_int = self.ml.type_cache.is_int(dst_ssa);
        let src_is_float = self.ml.type_cache.is_float(rv.ssa_ty);
        let dst_is_float = self.ml.type_cache.is_float(dst_ssa);
        let src_is_ptr = rv.ssa_ty == SsaTypeTable::PTR;
        let dst_is_ptr = dst_ssa == SsaTypeTable::PTR;

        if src_is_int && dst_is_int {
            return self.cast_int(
                rv.val,
                rv.ssa_ty,
                dst_ssa,
                self.ml.c_is_signed(rv.c_ty),
                span,
            );
        }
        if src_is_float && dst_is_float {
            let src_w = self.ml.type_cache.float_bits(rv.ssa_ty).unwrap_or(64);
            let dst_w = self.ml.type_cache.float_bits(dst_ssa).unwrap_or(64);
            if src_w == dst_w {
                return rv.val;
            }
            let op = if dst_w > src_w {
                FpCastOp::FpExt
            } else {
                FpCastOp::FpTrunc
            };
            return self.emit(
                dst_ssa,
                Inst::FpCast {
                    op,
                    val: rv.val,
                    to: dst_ssa,
                },
                span,
            );
        }
        if src_is_int && dst_is_float {
            let op = if self.ml.c_is_signed(rv.c_ty) {
                FpCastOp::SIToFp
            } else {
                FpCastOp::UIToFp
            };
            return self.emit(
                dst_ssa,
                Inst::FpCast {
                    op,
                    val: rv.val,
                    to: dst_ssa,
                },
                span,
            );
        }
        if src_is_float && dst_is_int {
            let op = if self.ml.c_is_signed(dst_c_ty) {
                FpCastOp::FpToSI
            } else {
                FpCastOp::FpToUI
            };
            return self.emit(
                dst_ssa,
                Inst::FpCast {
                    op,
                    val: rv.val,
                    to: dst_ssa,
                },
                span,
            );
        }
        if src_is_ptr && dst_is_int {
            return self.emit(
                dst_ssa,
                Inst::PtrToInt {
                    val: rv.val,
                    to: dst_ssa,
                },
                span,
            );
        }
        if src_is_int && dst_is_ptr {
            return self.emit(
                dst_ssa,
                Inst::IntToPtr {
                    val: rv.val,
                    to: dst_ssa,
                },
                span,
            );
        }
        if dst_is_ptr && src_is_float {
            let iv = self.emit(
                self.ml.ptr_int_ty,
                Inst::FpCast {
                    op: FpCastOp::FpToUI,
                    val: rv.val,
                    to: self.ml.ptr_int_ty,
                },
                span,
            );
            return self.emit(
                dst_ssa,
                Inst::IntToPtr {
                    val: iv,
                    to: dst_ssa,
                },
                span,
            );
        }

        // Aggregate size-mismatched fallback: store to entry alloca and reload as `dst_ssa`
        // (or zero if void).
        if dst_ssa == SsaTypeTable::VOID {
            return self.emit_const_int(SsaTypeTable::I8, 0, span);
        }
        let s_sz = self
            .ml
            .type_cache
            .size_of(&self.ml.config.target, rv.ssa_ty)
            .unwrap_or(0);
        let d_sz = self
            .ml
            .type_cache
            .size_of(&self.ml.config.target, dst_ssa)
            .unwrap_or(0);
        if s_sz > 0 && d_sz > 0 {
            let slot = self.emit_entry_alloca(if d_sz >= s_sz { dst_ssa } else { rv.ssa_ty }, 8);
            self.emit(
                SsaTypeTable::VOID,
                Inst::Store {
                    ptr: slot,
                    val: rv.val,
                    align: 1,
                    volatile: false,
                    atomic: None,
                },
                span,
            );
            return self.emit(
                dst_ssa,
                Inst::Load {
                    ptr: slot,
                    ty: dst_ssa,
                    align: 1,
                    volatile: false,
                    atomic: None,
                },
                span,
            );
        }
        self.emit_zero_val(dst_ssa, span)
    }

    fn cast_float_or_int(
        &mut self,
        val: ValueId,
        src_ssa: SsaTypeId,
        dst_ssa: SsaTypeId,
        src_signed: bool,
        dst_signed: bool,
        span: &SourceSpan,
    ) -> ValueId {
        if src_ssa == dst_ssa {
            return val;
        }
        let src_f = self.ml.type_cache.is_float(src_ssa);
        let dst_f = self.ml.type_cache.is_float(dst_ssa);
        if src_f && dst_f {
            let src_w = self.ml.type_cache.float_bits(src_ssa).unwrap_or(64);
            let dst_w = self.ml.type_cache.float_bits(dst_ssa).unwrap_or(64);
            if src_w == dst_w {
                return val;
            }
            let op = if dst_w > src_w {
                FpCastOp::FpExt
            } else {
                FpCastOp::FpTrunc
            };
            self.emit(
                dst_ssa,
                Inst::FpCast {
                    op,
                    val,
                    to: dst_ssa,
                },
                Some(span),
            )
        } else if !src_f && dst_f {
            let op = if src_signed {
                FpCastOp::SIToFp
            } else {
                FpCastOp::UIToFp
            };
            self.emit(
                dst_ssa,
                Inst::FpCast {
                    op,
                    val,
                    to: dst_ssa,
                },
                Some(span),
            )
        } else if src_f && !dst_f {
            let op = if dst_signed {
                FpCastOp::FpToSI
            } else {
                FpCastOp::FpToUI
            };
            self.emit(
                dst_ssa,
                Inst::FpCast {
                    op,
                    val,
                    to: dst_ssa,
                },
                Some(span),
            )
        } else {
            self.cast_int(val, src_ssa, dst_ssa, src_signed, Some(span))
        }
    }

    pub(in crate::c_v2::lower) fn cast_int(
        &mut self,
        val: ValueId,
        src_ssa: SsaTypeId,
        dst_ssa: SsaTypeId,
        src_signed: bool,
        span: Option<&SourceSpan>,
    ) -> ValueId {
        if src_ssa == dst_ssa {
            return val;
        }
        let Some(src_bits) = self.ml.type_cache.int_bits(src_ssa) else {
            if src_ssa == SsaTypeTable::PTR && self.ml.type_cache.is_int(dst_ssa) {
                return self.emit(dst_ssa, Inst::PtrToInt { val, to: dst_ssa }, span);
            }
            return self.emit_zero_val(dst_ssa, span);
        };
        let Some(dst_bits) = self.ml.type_cache.int_bits(dst_ssa) else {
            if dst_ssa == SsaTypeTable::PTR {
                return self.emit(dst_ssa, Inst::IntToPtr { val, to: dst_ssa }, span);
            }
            return self.emit_zero_val(dst_ssa, span);
        };
        if dst_bits < src_bits {
            self.emit(dst_ssa, Inst::Trunc { val, to: dst_ssa }, span)
        } else if src_signed {
            self.emit(dst_ssa, Inst::SExt { val, to: dst_ssa }, span)
        } else {
            self.emit(dst_ssa, Inst::ZExt { val, to: dst_ssa }, span)
        }
    }
}

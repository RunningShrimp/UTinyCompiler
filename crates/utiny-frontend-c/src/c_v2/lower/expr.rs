//! Expression lowering (lvalue/rvalue), bitfields, calls, builtins, atomics, and scalar casts.

use utiny_base::diagnostic::SourceSpan;
use utiny_ir::ssa::{
    AtomicOrdering, AtomicRmwOp, BinOp, FCmpPred, FpCastOp, GepIndex, ICmpPred, Inst, SsaType,
    SsaTypeTable, SymbolRef, Term, TrapCode, TypeId as SsaTypeId, UnaryOp as SsaUnaryOp, VaOp,
    ValueId,
};

use crate::c_v2::sema::SymbolKind;
use crate::c_v2::types::{CTypeArena, CTypeKind, FieldLookup, TypeId as CTypeId};
use crate::c_v2::{
    AssignOp, BinaryOp, BlockItem, Expr, ExprKind, FloatSuffix, OffsetofStep, StringPrefix, UnaryOp,
};

use super::stmt::expr_has_target_label;
use super::{
    BitfieldAccess, CleanupScope, FuncLower, LValue, RValue, bf_wide_bits, concat_string_lits,
    is_imaginary_raw, mask_to_bits, unwrap_paren,
};

impl<'a, 'b> FuncLower<'a, 'b> {
    pub(super) fn load_from_lvalue(&mut self, lv: &LValue, span: &SourceSpan) -> RValue {
        if let Some(bf) = lv.bitfield {
            if self.ml.config.ubsan {
                self.ubsan_check_lvalue_bases(&lv.member_bases, span);
                self.ubsan_check_type_mismatch(lv.ptr, lv.c_ty, lv.align, false, span);
            }
            return self.load_bitfield(lv.ptr, bf, lv.c_ty, lv.is_volatile, span);
        }
        let kind = self.ml.checked.types.get(lv.c_ty).kind.clone();
        if matches!(kind, CTypeKind::Array { .. } | CTypeKind::Func { .. }) {
            return RValue {
                val: lv.ptr,
                c_ty: lv.c_ty,
                ssa_ty: SsaTypeTable::PTR,
            };
        }
        if self.ml.config.ubsan {
            self.ubsan_check_lvalue_bases(&lv.member_bases, span);
            self.ubsan_check_type_mismatch(lv.ptr, lv.c_ty, lv.align, false, span);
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
        if ssa_ty == SsaTypeTable::PTR {
            if let CTypeKind::Ptr(pointee) = self.ml.checked.types.get(lv.c_ty).kind {
                if matches!(
                    self.ml.checked.types.get(pointee).kind,
                    CTypeKind::Array { .. }
                ) {
                    if let Some(dims) = self
                        .val_vla_pointee_dims
                        .get(&lv.ptr)
                        .or_else(|| self.val_vla_dims.get(&lv.ptr))
                        .cloned()
                    {
                        self.val_vla_dims.insert(val, dims);
                    }
                } else if let Some(pdims) = self.val_vla_pointee_dims.get(&lv.ptr).cloned() {
                    self.val_vla_pointee_dims.insert(val, pdims);
                }
            } else if let Some(dims) = self.val_vla_dims.get(&lv.ptr).cloned() {
                self.val_vla_dims.insert(val, dims);
            }
        }
        RValue {
            val,
            c_ty: lv.c_ty,
            ssa_ty,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn store_to_ptr(
        &mut self,
        ptr: ValueId,
        dst_c_ty: CTypeId,
        align: u32,
        volatile: bool,
        is_atomic: bool,
        rv: RValue,
        span: &SourceSpan,
    ) -> RValue {
        let dst_ssa_ty = self.ml.lower_value_type(dst_c_ty);
        let coerced = self.cast_to_ssa(rv, dst_c_ty, dst_ssa_ty, Some(span));
        if self.ml.config.ubsan {
            self.ubsan_check_type_mismatch(ptr, dst_c_ty, align, true, span);
        }
        let atomic = if is_atomic {
            Some(AtomicOrdering::SeqCst)
        } else {
            None
        };
        self.emit(
            SsaTypeTable::VOID,
            Inst::Store {
                ptr,
                val: coerced,
                align,
                volatile,
                atomic,
            },
            Some(span),
        );
        RValue {
            val: coerced,
            c_ty: dst_c_ty,
            ssa_ty: dst_ssa_ty,
        }
    }

    fn load_bitfield(
        &mut self,
        unit_ptr: ValueId,
        bf: BitfieldAccess,
        field_c_ty: CTypeId,
        volatile: bool,
        span: &SourceSpan,
    ) -> RValue {
        let wide_bits = bf_wide_bits(bf.storage_unit_bytes);
        let wide_ty = self.ml.int_ssa_ty(wide_bits);
        let raw = self.load_bf_unit(unit_ptr, bf.storage_unit_bytes, wide_ty, volatile, span);
        let shifted = if bf.bit_offset > 0 {
            let sh = self.emit_const_int(wide_ty, u128::from(bf.bit_offset), Some(span));
            self.emit(
                wide_ty,
                Inst::BinOp {
                    op: BinOp::LShr,
                    lhs: raw,
                    rhs: sh,
                },
                Some(span),
            )
        } else {
            raw
        };
        let bw = bf.bit_width.min(u32::from(wide_bits));
        let extracted = if bf.signed && bw > 0 && bw < u32::from(wide_bits) {
            let amt = u128::from(wide_bits) - u128::from(bw);
            let amt_v = self.emit_const_int(wide_ty, amt, Some(span));
            let up = self.emit(
                wide_ty,
                Inst::BinOp {
                    op: BinOp::Shl,
                    lhs: shifted,
                    rhs: amt_v,
                },
                Some(span),
            );
            self.emit(
                wide_ty,
                Inst::BinOp {
                    op: BinOp::AShr,
                    lhs: up,
                    rhs: amt_v,
                },
                Some(span),
            )
        } else if !bf.signed && bw < u32::from(wide_bits) {
            let mask = if bw >= 128 {
                u128::MAX
            } else {
                (1u128 << bw) - 1
            };
            let mask_v = self.emit_const_int(wide_ty, mask, Some(span));
            self.emit(
                wide_ty,
                Inst::BinOp {
                    op: BinOp::And,
                    lhs: shifted,
                    rhs: mask_v,
                },
                Some(span),
            )
        } else {
            shifted
        };
        let dst_ssa = self.ml.lower_value_type(field_c_ty);
        let res = self.cast_int(extracted, wide_ty, dst_ssa, bf.signed, Some(span));
        RValue {
            val: res,
            c_ty: field_c_ty,
            ssa_ty: dst_ssa,
        }
    }

    pub(super) fn store_bitfield(
        &mut self,
        unit_ptr: ValueId,
        bf: BitfieldAccess,
        field_c_ty: CTypeId,
        volatile: bool,
        rv: RValue,
        span: &SourceSpan,
    ) -> RValue {
        let wide_bits = bf_wide_bits(bf.storage_unit_bytes);
        let wide_ty = self.ml.int_ssa_ty(wide_bits);
        let old = self.load_bf_unit(unit_ptr, bf.storage_unit_bytes, wide_ty, volatile, span);
        let bw = bf.bit_width.min(u32::from(wide_bits));
        let val_wide = self.cast_to_ssa(rv, field_c_ty, wide_ty, Some(span));
        let field_mask = if bw >= 128 {
            u128::MAX
        } else {
            (1u128 << bw) - 1
        };
        let fmask_v = self.emit_const_int(wide_ty, field_mask, Some(span));
        let masked_new = self.emit(
            wide_ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: val_wide,
                rhs: fmask_v,
            },
            Some(span),
        );
        let shifted_new = if bf.bit_offset > 0 {
            let sh = self.emit_const_int(wide_ty, u128::from(bf.bit_offset), Some(span));
            self.emit(
                wide_ty,
                Inst::BinOp {
                    op: BinOp::Shl,
                    lhs: masked_new,
                    rhs: sh,
                },
                Some(span),
            )
        } else {
            masked_new
        };
        let shifted_mask = if bw >= 128 {
            u128::MAX
        } else {
            mask_to_bits(wide_bits, field_mask.wrapping_shl(bf.bit_offset))
        };
        let clear_mask = mask_to_bits(wide_bits, !shifted_mask);
        let cm_v = self.emit_const_int(wide_ty, clear_mask, Some(span));
        let cleared = self.emit(
            wide_ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: old,
                rhs: cm_v,
            },
            Some(span),
        );
        let combined = self.emit(
            wide_ty,
            Inst::BinOp {
                op: BinOp::Or,
                lhs: cleared,
                rhs: shifted_new,
            },
            Some(span),
        );
        self.store_bf_unit(
            unit_ptr,
            bf.storage_unit_bytes,
            wide_ty,
            combined,
            volatile,
            span,
        );
        // P0 #6: sign-extend signed bitfield store result (`s.x = -1` evaluates to `-1`, not `7`).
        let returned_wide = if bf.signed && bw > 0 && bw < u32::from(wide_bits) {
            let amt = u128::from(wide_bits) - u128::from(bw);
            let amt_v = self.emit_const_int(wide_ty, amt, Some(span));
            let up = self.emit(
                wide_ty,
                Inst::BinOp {
                    op: BinOp::Shl,
                    lhs: masked_new,
                    rhs: amt_v,
                },
                Some(span),
            );
            self.emit(
                wide_ty,
                Inst::BinOp {
                    op: BinOp::AShr,
                    lhs: up,
                    rhs: amt_v,
                },
                Some(span),
            )
        } else {
            masked_new
        };
        let dst_ssa = self.ml.lower_value_type(field_c_ty);
        let out = self.cast_int(returned_wide, wide_ty, dst_ssa, bf.signed, Some(span));
        RValue {
            val: out,
            c_ty: field_c_ty,
            ssa_ty: dst_ssa,
        }
    }

    fn load_bf_unit(
        &mut self,
        unit_ptr: ValueId,
        storage_unit_bytes: u64,
        wide_ty: SsaTypeId,
        volatile: bool,
        span: &SourceSpan,
    ) -> ValueId {
        if matches!(storage_unit_bytes, 1 | 2 | 4 | 8) {
            return self.emit(
                wide_ty,
                Inst::Load {
                    ptr: unit_ptr,
                    ty: wide_ty,
                    align: 1,
                    volatile,
                    atomic: None,
                },
                Some(span),
            );
        }
        // Multi-byte load honoring target endianness for non-power-of-two or >8-byte straddling bitfields.
        let big_endian = self.ml.config.target.endianness == "big";
        let n = storage_unit_bytes.clamp(1, 16);
        let mut acc = self.emit_const_int(wide_ty, 0, Some(span));
        for k in 0..n {
            let bp = self.emit_byte_gep(unit_ptr, k, Some(span));
            let b = self.emit(
                SsaTypeTable::I8,
                Inst::Load {
                    ptr: bp,
                    ty: SsaTypeTable::I8,
                    align: 1,
                    volatile,
                    atomic: None,
                },
                Some(span),
            );
            let z = self.cast_int(b, SsaTypeTable::I8, wide_ty, false, Some(span));
            let shift_bytes = if big_endian { n - 1 - k } else { k };
            let part = if shift_bytes > 0 {
                let sh = self.emit_const_int(wide_ty, u128::from(shift_bytes * 8), Some(span));
                self.emit(
                    wide_ty,
                    Inst::BinOp {
                        op: BinOp::Shl,
                        lhs: z,
                        rhs: sh,
                    },
                    Some(span),
                )
            } else {
                z
            };
            acc = self.emit(
                wide_ty,
                Inst::BinOp {
                    op: BinOp::Or,
                    lhs: acc,
                    rhs: part,
                },
                Some(span),
            );
        }
        acc
    }

    fn store_bf_unit(
        &mut self,
        unit_ptr: ValueId,
        storage_unit_bytes: u64,
        wide_ty: SsaTypeId,
        val: ValueId,
        volatile: bool,
        span: &SourceSpan,
    ) {
        if matches!(storage_unit_bytes, 1 | 2 | 4 | 8) {
            self.emit(
                SsaTypeTable::VOID,
                Inst::Store {
                    ptr: unit_ptr,
                    val,
                    align: 1,
                    volatile,
                    atomic: None,
                },
                Some(span),
            );
            return;
        }
        let big_endian = self.ml.config.target.endianness == "big";
        let n = storage_unit_bytes.clamp(1, 16);
        for k in 0..n {
            let shift_bytes = if big_endian { n - 1 - k } else { k };
            let shifted = if shift_bytes > 0 {
                let sh = self.emit_const_int(wide_ty, u128::from(shift_bytes * 8), Some(span));
                self.emit(
                    wide_ty,
                    Inst::BinOp {
                        op: BinOp::LShr,
                        lhs: val,
                        rhs: sh,
                    },
                    Some(span),
                )
            } else {
                val
            };
            let b = self.cast_int(shifted, wide_ty, SsaTypeTable::I8, false, Some(span));
            let bp = self.emit_byte_gep(unit_ptr, k, Some(span));
            self.emit(
                SsaTypeTable::VOID,
                Inst::Store {
                    ptr: bp,
                    val: b,
                    align: 1,
                    volatile,
                    atomic: None,
                },
                Some(span),
            );
        }
    }

    pub(super) fn try_lower_lvalue(&mut self, expr: &Expr) -> Option<LValue> {
        match &expr.kind {
            ExprKind::Paren(inner) => self.try_lower_lvalue(inner),
            ExprKind::Ident(name) => {
                if let Some(sid) = self.ml.checked.expr_symbol(expr.expr_id) {
                    if let Some(lv) = self.locals.get(&sid).cloned() {
                        return Some(LValue {
                            ptr: lv.ptr,
                            c_ty: lv.c_ty,
                            align: lv.align,
                            is_volatile: lv.is_volatile,
                            is_atomic: lv.is_atomic,
                            bitfield: None,
                            member_bases: Vec::new(),
                        });
                    }
                    if let Some(&gid) = self.ml.sym_globals.get(&sid) {
                        let sym = &self.ml.checked.symbols[sid.0 as usize];
                        let ptr = self.emit(
                            SsaTypeTable::PTR,
                            Inst::ConstAddr {
                                sym: SymbolRef::Global(gid),
                            },
                            Some(&expr.span),
                        );
                        return Some(LValue {
                            ptr,
                            c_ty: sym.ty,
                            align: self.ml.c_alignof(sym.ty),
                            is_volatile: self.ml.checked.types.get(sym.ty).is_volatile,
                            is_atomic: self.ml.checked.types.get(sym.ty).is_atomic,
                            bitfield: None,
                            member_bases: Vec::new(),
                        });
                    }
                    if let Some(fid) = self.ml.ensure_func_id_by_sym(sid) {
                        let sym = &self.ml.checked.symbols[sid.0 as usize];
                        let ptr = self.emit(
                            SsaTypeTable::PTR,
                            Inst::ConstAddr {
                                sym: SymbolRef::Func(fid),
                            },
                            Some(&expr.span),
                        );
                        return Some(LValue {
                            ptr,
                            c_ty: sym.ty,
                            align: 1,
                            is_volatile: false,
                            is_atomic: false,
                            bitfield: None,
                            member_bases: Vec::new(),
                        });
                    }
                }
                if let Some(&gid) = self.ml.file_globals.get(name) {
                    let c_ty = self.ml.checked.expr_type(expr.expr_id);
                    let ptr = self.emit(
                        SsaTypeTable::PTR,
                        Inst::ConstAddr {
                            sym: SymbolRef::Global(gid),
                        },
                        Some(&expr.span),
                    );
                    return Some(LValue {
                        ptr,
                        c_ty,
                        align: self.ml.c_alignof(c_ty),
                        is_volatile: self.ml.checked.types.get(c_ty).is_volatile,
                        is_atomic: self.ml.checked.types.get(c_ty).is_atomic,
                        bitfield: None,
                        member_bases: Vec::new(),
                    });
                }
                if let Some(fid) = self.ml.ensure_func_id_by_name(name) {
                    let c_ty = self.ml.checked.expr_type(expr.expr_id);
                    let ptr = self.emit(
                        SsaTypeTable::PTR,
                        Inst::ConstAddr {
                            sym: SymbolRef::Func(fid),
                        },
                        Some(&expr.span),
                    );
                    return Some(LValue {
                        ptr,
                        c_ty,
                        align: 1,
                        is_volatile: false,
                        is_atomic: false,
                        bitfield: None,
                        member_bases: Vec::new(),
                    });
                }
                None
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
                Some(LValue {
                    ptr,
                    c_ty: self.ml.checked.expr_type(expr.expr_id),
                    align: 1,
                    is_volatile: false,
                    is_atomic: false,
                    bitfield: None,
                    member_bases: Vec::new(),
                })
            }
            ExprKind::Unary(UnaryOp::Deref, inner) => {
                let rv = self.lower_expr_rvalue(inner);
                let ptr = self.ensure_ptr(rv, &inner.span);
                let pointee = match self.ml.checked.types.get(rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    CTypeKind::Array { elem, .. } => elem,
                    _ => self.ml.checked.expr_type(expr.expr_id),
                };
                Some(LValue {
                    ptr,
                    c_ty: pointee,
                    align: self.ml.c_alignof(pointee),
                    is_volatile: self.ml.checked.types.get(pointee).is_volatile,
                    is_atomic: self.ml.checked.types.get(pointee).is_atomic,
                    bitfield: None,
                    member_bases: Vec::new(),
                })
            }
            ExprKind::Index(base, idx) => {
                let bty = self.ml.checked.expr_type(base.expr_id);
                let base_is_ptr_or_arr = matches!(
                    self.ml.checked.types.get(bty).kind,
                    CTypeKind::Ptr(_) | CTypeKind::Array { .. }
                );
                let (base_rv, idx_rv, base_span, idx_span, member_bases, arr_align) =
                    if base_is_ptr_or_arr {
                        let (brv, mb, al) = self.lower_index_base(base, bty);
                        let irv = self.lower_expr_rvalue(idx);
                        (brv, irv, &base.span, &idx.span, mb, al)
                    } else {
                        let irv = self.lower_expr_rvalue(base);
                        let ity = self.ml.checked.expr_type(idx.expr_id);
                        let (brv, mb, al) = self.lower_index_base(idx, ity);
                        (brv, irv, &idx.span, &base.span, mb, al)
                    };
                let elem_c_ty = match self.ml.checked.types.get(base_rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    CTypeKind::Array { elem, .. } => elem,
                    _ => self.ml.checked.expr_type(expr.expr_id),
                };
                let base_ptr = self.ensure_ptr(base_rv, base_span);
                let idx_i64 = self.cast_int(
                    idx_rv.val,
                    idx_rv.ssa_ty,
                    SsaTypeTable::I64,
                    self.ml.c_is_signed(idx_rv.c_ty),
                    Some(idx_span),
                );
                let elem_ptr = if let Some((stride_v, rem_dims)) =
                    self.emit_vla_elem_stride(base_rv.c_ty, base_rv.val, Some(&expr.span))
                {
                    let byte_off = self.emit(
                        SsaTypeTable::I64,
                        Inst::BinOp {
                            op: BinOp::Mul,
                            lhs: idx_i64,
                            rhs: stride_v,
                        },
                        Some(&expr.span),
                    );
                    let p = self.emit(
                        SsaTypeTable::PTR,
                        Inst::Gep {
                            base: base_ptr,
                            base_ty: SsaTypeTable::I8,
                            indices: vec![GepIndex::Elem(byte_off)],
                        },
                        Some(&expr.span),
                    );
                    if !rem_dims.is_empty() {
                        self.val_vla_dims.insert(p, rem_dims);
                    }
                    if matches!(
                        self.ml.checked.types.get(elem_c_ty).kind,
                        CTypeKind::Ptr(_) | CTypeKind::Array { .. }
                    ) {
                        if let Some(pdims) = self.val_vla_pointee_dims.get(&base_ptr).cloned() {
                            self.val_vla_pointee_dims.insert(p, pdims);
                        }
                    }
                    p
                } else {
                    let elem_ssa = self.ml.lower_value_type(elem_c_ty);
                    let p = self.emit(
                        SsaTypeTable::PTR,
                        Inst::Gep {
                            base: base_ptr,
                            base_ty: elem_ssa,
                            indices: vec![GepIndex::Elem(idx_i64)],
                        },
                        Some(&expr.span),
                    );
                    if matches!(
                        self.ml.checked.types.get(elem_c_ty).kind,
                        CTypeKind::Ptr(_) | CTypeKind::Array { .. }
                    ) {
                        if let Some(pdims) = self.val_vla_pointee_dims.get(&base_ptr).cloned() {
                            self.val_vla_pointee_dims.insert(p, pdims);
                        }
                    }
                    p
                };
                let elem_align = match arr_align {
                    Some(a) => self.ml.c_alignof(elem_c_ty).min(a).max(1),
                    None => self.ml.c_alignof(elem_c_ty),
                };
                Some(LValue {
                    ptr: elem_ptr,
                    c_ty: elem_c_ty,
                    align: elem_align,
                    is_volatile: self.ml.checked.types.get(elem_c_ty).is_volatile,
                    is_atomic: self.ml.checked.types.get(elem_c_ty).is_atomic,
                    bitfield: None,
                    member_bases,
                })
            }
            ExprKind::Member(base, field) => {
                let base_lv = if let Some(lv) = self.try_lower_lvalue(base) {
                    lv
                } else {
                    let rv = self.lower_expr_rvalue(base);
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
                        Some(&base.span),
                    );
                    LValue {
                        ptr: slot,
                        c_ty: rv.c_ty,
                        align: self.ml.c_alignof(rv.c_ty),
                        is_volatile: false,
                        is_atomic: false,
                        bitfield: None,
                        member_bases: Vec::new(),
                    }
                };
                self.lower_member_from_ptr(&base_lv, base_lv.c_ty, field, &expr.span)
            }
            ExprKind::PtrMember(base, field) => {
                let base_rv = self.lower_expr_rvalue(base);
                let ptr = self.ensure_ptr(base_rv, &base.span);
                let pointee = match self.ml.checked.types.get(base_rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    CTypeKind::Array { elem, .. } => elem,
                    _ => base_rv.c_ty,
                };
                let fake_lv = LValue {
                    ptr,
                    c_ty: pointee,
                    align: self.ml.c_alignof(pointee),
                    is_volatile: self.ml.checked.types.get(pointee).is_volatile,
                    is_atomic: self.ml.checked.types.get(pointee).is_atomic,
                    bitfield: None,
                    member_bases: Vec::new(),
                };
                self.lower_member_from_ptr(&fake_lv, pointee, field, &expr.span)
            }
            ExprKind::CompoundLiteral(_tn, init) => {
                let c_ty = self.ml.checked.expr_type(expr.expr_id);
                let ssa_ty = self.ml.lower_value_type(c_ty);
                let align = self.ml.c_alignof(c_ty);
                let slot = self.emit_entry_alloca(ssa_ty, align);
                self.lower_local_init(slot, c_ty, align, init);
                Some(LValue {
                    ptr: slot,
                    c_ty,
                    align,
                    is_volatile: false,
                    is_atomic: false,
                    bitfield: None,
                    member_bases: Vec::new(),
                })
            }
            ExprKind::Generic { assocs, .. } => {
                let idx = self
                    .ml
                    .checked
                    .generic_selected
                    .get(&(expr.expr_id as u32))
                    .copied()?;
                self.try_lower_lvalue(&assocs.get(idx)?.expr)
            }
            ExprKind::ChooseExpr(cond, a, b) => {
                let use_a = self
                    .ml
                    .eval_const_expr(cond)
                    .is_some_and(|v| v.is_nonzero());
                if use_a {
                    self.try_lower_lvalue(a)
                } else {
                    self.try_lower_lvalue(b)
                }
            }
            _ => None,
        }
    }

    fn lower_index_base(
        &mut self,
        expr: &Expr,
        ty: CTypeId,
    ) -> (RValue, Vec<(ValueId, CTypeId, u32)>, Option<u32>) {
        if matches!(self.ml.checked.types.get(ty).kind, CTypeKind::Array { .. }) {
            if let Some(lv) = self.try_lower_lvalue(expr) {
                return (
                    RValue {
                        val: lv.ptr,
                        c_ty: lv.c_ty,
                        ssa_ty: SsaTypeTable::PTR,
                    },
                    lv.member_bases,
                    Some(lv.align),
                );
            }
        }
        (self.lower_expr_rvalue(expr), Vec::new(), None)
    }

    pub(super) fn effective_member_align(
        &self,
        rid: crate::c_v2::types::RecordId,
        base_align: u32,
        field_ty: CTypeId,
        byte_offset: u64,
    ) -> u32 {
        if self.ml.checked.types.record(rid).packed {
            1
        } else {
            let mut a = self.ml.c_alignof(field_ty).min(base_align);
            if byte_offset != 0 {
                let off_align = 1u64 << byte_offset.trailing_zeros();
                a = a.min(off_align.min(u32::MAX as u64) as u32);
            }
            a.max(1)
        }
    }

    fn lower_member_from_ptr(
        &mut self,
        base_lv: &LValue,
        rec_c_ty: CTypeId,
        field_name: &str,
        span: &SourceSpan,
    ) -> Option<LValue> {
        let rid = self.ml.c_is_record(rec_c_ty)?;
        let found: FieldLookup = self.ml.checked.types.lookup_field(rid, field_name)?;
        let fptr = self.emit_byte_gep(base_lv.ptr, found.byte_offset, Some(span));
        let bitfield = found.bit_width.map(|bw| BitfieldAccess {
            bit_offset: found.bit_offset.unwrap_or(0),
            bit_width: bw,
            storage_unit_bytes: found.storage_unit_bytes.unwrap_or(4),
            signed: self.ml.c_is_signed(found.ty),
        });
        let mut member_bases = base_lv.member_bases.clone();
        if self.ml.config.ubsan && !self.entry_allocas.contains(&base_lv.ptr) {
            member_bases.push((base_lv.ptr, rec_c_ty, base_lv.align));
        }
        let align = if bitfield.is_some() {
            1
        } else {
            self.effective_member_align(rid, base_lv.align, found.ty, found.byte_offset)
        };
        Some(LValue {
            ptr: fptr,
            c_ty: found.ty,
            align,
            is_volatile: base_lv.is_volatile || self.ml.checked.types.get(found.ty).is_volatile,
            is_atomic: self.ml.checked.types.get(found.ty).is_atomic,
            bitfield,
            member_bases,
        })
    }

    pub(super) fn lower_expr_rvalue(&mut self, expr: &Expr) -> RValue {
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
                let is_imag = is_imaginary_raw(&f.raw);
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
        span: &SourceSpan,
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

    fn lower_inc_dec(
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

    fn lower_assign(&mut self, op: AssignOp, lhs: &Expr, rhs: &Expr, span: &SourceSpan) -> RValue {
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

    fn lower_binary(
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

    fn lower_short_circuit(
        &mut self,
        is_and: bool,
        lhs: &Expr,
        rhs: &Expr,
        span: &SourceSpan,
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
        span: &SourceSpan,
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

    fn promote_variadic_arg(&mut self, rv: RValue, span: &SourceSpan) -> ValueId {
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

    fn lower_va_list_ptr(&mut self, expr: &Expr) -> ValueId {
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
        span: &SourceSpan,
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

    #[allow(clippy::too_many_arguments)]
    fn lower_cmpxchg_common(
        &mut self,
        ptr_expr: &Expr,
        exp_expr: &Expr,
        desired_expr: &Expr,
        desired_is_ptr: bool,
        succ_expr: Option<&Expr>,
        fail_expr: Option<&Expr>,
        span: &SourceSpan,
    ) -> RValue {
        let ptr_rv = self.lower_expr_rvalue(ptr_expr);
        let ptr = self.ensure_ptr(ptr_rv, &ptr_expr.span);
        let exp_ptr_rv = self.lower_expr_rvalue(exp_expr);
        let exp_ptr = self.ensure_ptr(exp_ptr_rv, &exp_expr.span);
        let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
            CTypeKind::Ptr(p) => p,
            _ => CTypeArena::INT,
        };
        let val_ssa = self.ml.lower_value_type(val_c_ty);
        let align = self.ml.c_alignof(val_c_ty);
        let desired = if desired_is_ptr {
            let des_ptr_rv = self.lower_expr_rvalue(desired_expr);
            let des_ptr = self.ensure_ptr(des_ptr_rv, &desired_expr.span);
            self.emit(
                val_ssa,
                Inst::Load {
                    ptr: des_ptr,
                    ty: val_ssa,
                    align,
                    volatile: false,
                    atomic: None,
                },
                Some(&desired_expr.span),
            )
        } else {
            let desired_rv = self.lower_expr_rvalue(desired_expr);
            self.cast_to_ssa(desired_rv, val_c_ty, val_ssa, Some(&desired_expr.span))
        };
        let expected = self.emit(
            val_ssa,
            Inst::Load {
                ptr: exp_ptr,
                ty: val_ssa,
                align,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        let succ = self.eval_ordering(succ_expr);
        let fail = clamp_cmpxchg_failure(succ, self.eval_ordering(fail_expr));
        let pair_ty = self.ml.intern_type(SsaType::Struct {
            name: None,
            fields: vec![val_ssa, SsaTypeTable::I1],
            packed: false,
        });
        let pair = self.emit(
            pair_ty,
            Inst::CmpXchg {
                ptr,
                expected,
                new_val: desired,
                success: succ,
                failure: fail,
            },
            Some(span),
        );
        let old_val = self.emit(
            val_ssa,
            Inst::ExtractValue {
                agg: pair,
                agg_ty: pair_ty,
                indices: vec![0],
            },
            Some(span),
        );
        let ok_i1 = self.emit(
            SsaTypeTable::I1,
            Inst::ExtractValue {
                agg: pair,
                agg_ty: pair_ty,
                indices: vec![1],
            },
            Some(span),
        );
        // C11/GCC semantics (P0 #7): update *expected ONLY on failure.
        let fail_bb = self.new_block("cmpxchg.fail");
        let done_bb = self.new_block("cmpxchg.done");
        self.terminate(Term::CondBr {
            cond: ok_i1,
            then_bb: done_bb,
            else_bb: fail_bb,
        });
        self.switch_to_block(fail_bb);
        self.emit(
            SsaTypeTable::VOID,
            Inst::Store {
                ptr: exp_ptr,
                val: old_val,
                align,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        self.terminate(Term::Br(done_bb));
        self.switch_to_block(done_bb);
        let out = self.emit(
            SsaTypeTable::I8,
            Inst::ZExt {
                val: ok_i1,
                to: SsaTypeTable::I8,
            },
            Some(span),
        );
        RValue {
            val: out,
            c_ty: CTypeArena::BOOL,
            ssa_ty: SsaTypeTable::I8,
        }
    }

    fn lower_overflow_builtin(
        &mut self,
        bop: BinOp,
        a_expr: &Expr,
        b_expr: &Expr,
        out_c: CTypeId,
        out_ptr_expr: Option<&Expr>,
        span: &SourceSpan,
    ) -> RValue {
        let a = self.lower_expr_rvalue(a_expr);
        let b = self.lower_expr_rvalue(b_expr);
        let out_ptr = out_ptr_expr.map(|ep| {
            let rp = self.lower_expr_rvalue(ep);
            self.ensure_ptr(rp, &ep.span)
        });
        let eff_out_c = if let Some(ep) = out_ptr_expr {
            match self
                .ml
                .checked
                .types
                .get(self.ml.checked.expr_type(ep.expr_id))
                .kind
            {
                CTypeKind::Ptr(p) => p,
                _ => out_c,
            }
        } else {
            out_c
        };
        let out_ssa = self.ml.lower_value_type(eff_out_c);
        let out_bits = self.ml.type_cache.int_bits(out_ssa).unwrap_or(32);
        let r_signed = self.ml.c_is_signed(eff_out_c);
        let a_bits = self.ml.type_cache.int_bits(a.ssa_ty).unwrap_or(32);
        let b_bits = self.ml.type_cache.int_bits(b.ssa_ty).unwrap_or(32);
        let a_signed = self.ml.c_is_signed(a.c_ty);
        let b_signed = self.ml.c_is_signed(b.c_ty);

        let same_domain = a_bits == out_bits
            && b_bits == out_bits
            && a_signed == r_signed
            && b_signed == r_signed;

        let (res, ovf_i1) = if same_domain {
            let av = self.cast_to_ssa(a, eff_out_c, out_ssa, Some(&a_expr.span));
            let bv = self.cast_to_ssa(b, eff_out_c, out_ssa, Some(&b_expr.span));
            let res = self.emit(
                out_ssa,
                Inst::BinOp {
                    op: bop,
                    lhs: av,
                    rhs: bv,
                },
                Some(span),
            );
            let zero = self.emit_const_int(out_ssa, 0, Some(span));
            let ovf = if bop == BinOp::Add && r_signed {
                // P0 #1: b_neg ^ r_lt_a directly (NO trailing xor 1!).
                let b_neg = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Slt,
                        lhs: bv,
                        rhs: zero,
                    },
                    Some(span),
                );
                let r_lt_a = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Slt,
                        lhs: res,
                        rhs: av,
                    },
                    Some(span),
                );
                self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::Xor,
                        lhs: b_neg,
                        rhs: r_lt_a,
                    },
                    Some(span),
                )
            } else if bop == BinOp::Add {
                self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ult,
                        lhs: res,
                        rhs: av,
                    },
                    Some(span),
                )
            } else if bop == BinOp::Sub && r_signed {
                let b_neg = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Slt,
                        lhs: bv,
                        rhs: zero,
                    },
                    Some(span),
                );
                let r_gt_a = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Sgt,
                        lhs: res,
                        rhs: av,
                    },
                    Some(span),
                );
                self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::Xor,
                        lhs: b_neg,
                        rhs: r_gt_a,
                    },
                    Some(span),
                )
            } else if bop == BinOp::Sub {
                self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ult,
                        lhs: av,
                        rhs: bv,
                    },
                    Some(span),
                )
            } else if r_signed {
                // P0 #2: explicitly guard `a == -1 && b == INT_MIN` so SDiv(INT_MIN, -1) never traps!
                let a_nz = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ne,
                        lhs: av,
                        rhs: zero,
                    },
                    Some(span),
                );
                let neg1_bits = mask_to_bits(out_bits, u128::MAX);
                let int_min_bits = if out_bits >= 128 {
                    1u128 << 127
                } else {
                    1u128 << (out_bits - 1)
                };
                let neg1_v = self.emit_const_int(out_ssa, neg1_bits, Some(span));
                let min_v = self.emit_const_int(out_ssa, int_min_bits, Some(span));
                let a_is_neg1 = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Eq,
                        lhs: av,
                        rhs: neg1_v,
                    },
                    Some(span),
                );
                let b_is_min = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Eq,
                        lhs: bv,
                        rhs: min_v,
                    },
                    Some(span),
                );
                let is_neg1_min = self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: a_is_neg1,
                        rhs: b_is_min,
                    },
                    Some(span),
                );
                let one_i1 = self.emit_const_int(SsaTypeTable::I1, 1, Some(span));
                let not_neg1_min = self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::Xor,
                        lhs: is_neg1_min,
                        rhs: one_i1,
                    },
                    Some(span),
                );
                let safe_cond = self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: a_nz,
                        rhs: not_neg1_min,
                    },
                    Some(span),
                );
                let one_val = self.emit_const_int(out_ssa, 1, Some(span));
                let safe_a = self.emit(
                    out_ssa,
                    Inst::Select {
                        cond: safe_cond,
                        then_val: av,
                        else_val: one_val,
                    },
                    Some(span),
                );
                let q = self.emit(
                    out_ssa,
                    Inst::BinOp {
                        op: BinOp::SDiv,
                        lhs: res,
                        rhs: safe_a,
                    },
                    Some(span),
                );
                let mismatch = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ne,
                        lhs: q,
                        rhs: bv,
                    },
                    Some(span),
                );
                let div_ovf = self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: a_nz,
                        rhs: mismatch,
                    },
                    Some(span),
                );
                self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::Or,
                        lhs: is_neg1_min,
                        rhs: div_ovf,
                    },
                    Some(span),
                )
            } else {
                let a_nz = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ne,
                        lhs: av,
                        rhs: zero,
                    },
                    Some(span),
                );
                let one_val = self.emit_const_int(out_ssa, 1, Some(span));
                let safe_a = self.emit(
                    out_ssa,
                    Inst::Select {
                        cond: a_nz,
                        then_val: av,
                        else_val: one_val,
                    },
                    Some(span),
                );
                let q = self.emit(
                    out_ssa,
                    Inst::BinOp {
                        op: BinOp::UDiv,
                        lhs: res,
                        rhs: safe_a,
                    },
                    Some(span),
                );
                let mismatch = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ne,
                        lhs: q,
                        rhs: bv,
                    },
                    Some(span),
                );
                self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: a_nz,
                        rhs: mismatch,
                    },
                    Some(span),
                )
            };
            (res, ovf)
        } else {
            // P1 #2: mixed-width or mixed-signedness — compute on wider common domain
            // without prematurely truncating operands to the result type.
            let need_bits = if bop == BinOp::Mul {
                a_bits
                    .saturating_add(b_bits)
                    .saturating_add(2)
                    .max(out_bits + 1)
            } else {
                a_bits.max(b_bits).max(out_bits).saturating_add(2)
            };
            let work_bits = need_bits.clamp(32, 128);
            let work_ty = self.ml.int_ssa_ty(work_bits);
            let av_w = self.cast_int(a.val, a.ssa_ty, work_ty, a_signed, Some(&a_expr.span));
            let bv_w = self.cast_int(b.val, b.ssa_ty, work_ty, b_signed, Some(&b_expr.span));
            let res_w = self.emit(
                work_ty,
                Inst::BinOp {
                    op: bop,
                    lhs: av_w,
                    rhs: bv_w,
                },
                Some(span),
            );
            let res = self.cast_int(res_w, work_ty, out_ssa, r_signed, Some(span));
            let roundtrip = self.cast_int(res, out_ssa, work_ty, r_signed, Some(span));
            let ovf = self.emit(
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred: ICmpPred::Ne,
                    lhs: res_w,
                    rhs: roundtrip,
                },
                Some(span),
            );
            (res, ovf)
        };

        if let Some(ptr) = out_ptr {
            self.emit(
                SsaTypeTable::VOID,
                Inst::Store {
                    ptr,
                    val: res,
                    align: self.ml.c_alignof(eff_out_c),
                    volatile: false,
                    atomic: None,
                },
                Some(span),
            );
        }
        let out = self.emit(
            SsaTypeTable::I8,
            Inst::ZExt {
                val: ovf_i1,
                to: SsaTypeTable::I8,
            },
            Some(span),
        );
        RValue {
            val: out,
            c_ty: CTypeArena::BOOL,
            ssa_ty: SsaTypeTable::I8,
        }
    }

    fn try_lower_builtin(
        &mut self,
        name: &str,
        args: &[Expr],
        res_c_ty: CTypeId,
        span: &SourceSpan,
    ) -> Option<RValue> {
        let void_rv = |fl: &mut Self| {
            let z = fl.emit_const_int(SsaTypeTable::I8, 0, Some(span));
            RValue {
                val: z,
                c_ty: CTypeArena::VOID,
                ssa_ty: SsaTypeTable::I8,
            }
        };

        match name {
            "__atomic_load_n" | "__c11_atomic_load" if !args.is_empty() => {
                let ptr_rv = self.lower_expr_rvalue(&args[0]);
                let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
                let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    _ => res_c_ty,
                };
                let val_ssa = self.ml.lower_value_type(val_c_ty);
                let ord = clamp_load_ordering(self.eval_ordering(args.get(1)));
                let v = self.emit(
                    val_ssa,
                    Inst::Load {
                        ptr,
                        ty: val_ssa,
                        align: self.ml.c_alignof(val_c_ty),
                        volatile: false,
                        atomic: Some(ord),
                    },
                    Some(span),
                );
                Some(RValue {
                    val: v,
                    c_ty: val_c_ty,
                    ssa_ty: val_ssa,
                })
            }
            "__atomic_load" if args.len() >= 2 => {
                let ptr_rv = self.lower_expr_rvalue(&args[0]);
                let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
                let ret_rv = self.lower_expr_rvalue(&args[1]);
                let ret_ptr = self.ensure_ptr(ret_rv, &args[1].span);
                let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    _ => CTypeArena::INT,
                };
                let val_ssa = self.ml.lower_value_type(val_c_ty);
                let align = self.ml.c_alignof(val_c_ty);
                let ord = clamp_load_ordering(self.eval_ordering(args.get(2)));
                let v = self.emit(
                    val_ssa,
                    Inst::Load {
                        ptr,
                        ty: val_ssa,
                        align,
                        volatile: false,
                        atomic: Some(ord),
                    },
                    Some(span),
                );
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Store {
                        ptr: ret_ptr,
                        val: v,
                        align,
                        volatile: false,
                        atomic: None,
                    },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__c11_atomic_init" if args.len() >= 2 => {
                let ptr_rv = self.lower_expr_rvalue(&args[0]);
                let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
                let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    _ => CTypeArena::INT,
                };
                let val_ssa = self.ml.lower_value_type(val_c_ty);
                let v_rv = self.lower_expr_rvalue(&args[1]);
                let v = self.cast_to_ssa(v_rv, val_c_ty, val_ssa, Some(&args[1].span));
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Store {
                        ptr,
                        val: v,
                        align: self.ml.c_alignof(val_c_ty),
                        volatile: false,
                        atomic: None,
                    },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__atomic_store_n" | "__c11_atomic_store" if args.len() >= 2 => {
                let ptr_rv = self.lower_expr_rvalue(&args[0]);
                let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
                let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    _ => CTypeArena::INT,
                };
                let val_ssa = self.ml.lower_value_type(val_c_ty);
                let v_rv = self.lower_expr_rvalue(&args[1]);
                let v = self.cast_to_ssa(v_rv, val_c_ty, val_ssa, Some(&args[1].span));
                let ord = clamp_store_ordering(self.eval_ordering(args.get(2)));
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Store {
                        ptr,
                        val: v,
                        align: self.ml.c_alignof(val_c_ty),
                        volatile: false,
                        atomic: Some(ord),
                    },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__atomic_store" if args.len() >= 2 => {
                let ptr_rv = self.lower_expr_rvalue(&args[0]);
                let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
                let val_ptr_rv = self.lower_expr_rvalue(&args[1]);
                let val_ptr = self.ensure_ptr(val_ptr_rv, &args[1].span);
                let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    _ => CTypeArena::INT,
                };
                let val_ssa = self.ml.lower_value_type(val_c_ty);
                let align = self.ml.c_alignof(val_c_ty);
                let v = self.emit(
                    val_ssa,
                    Inst::Load {
                        ptr: val_ptr,
                        ty: val_ssa,
                        align,
                        volatile: false,
                        atomic: None,
                    },
                    Some(span),
                );
                let ord = clamp_store_ordering(self.eval_ordering(args.get(2)));
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Store {
                        ptr,
                        val: v,
                        align,
                        volatile: false,
                        atomic: Some(ord),
                    },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__sync_lock_release" if !args.is_empty() => {
                let ptr_rv = self.lower_expr_rvalue(&args[0]);
                let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
                let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    _ => CTypeArena::INT,
                };
                let val_ssa = self.ml.lower_value_type(val_c_ty);
                let z = self.emit_zero_val(val_ssa, Some(span));
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Store {
                        ptr,
                        val: z,
                        align: self.ml.c_alignof(val_c_ty),
                        volatile: false,
                        atomic: Some(AtomicOrdering::Release),
                    },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__atomic_exchange_n" | "__c11_atomic_exchange" | "__sync_lock_test_and_set"
                if args.len() >= 2 =>
            {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Xchg, args, res_c_ty, false, false, span))
            }
            "__atomic_fetch_add" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Add, args, res_c_ty, false, false, span))
            }
            "__atomic_fetch_sub" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Sub, args, res_c_ty, false, false, span))
            }
            "__c11_atomic_fetch_add" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Add, args, res_c_ty, false, true, span))
            }
            "__c11_atomic_fetch_sub" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Sub, args, res_c_ty, false, true, span))
            }
            "__atomic_fetch_and" | "__c11_atomic_fetch_and" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::And, args, res_c_ty, false, false, span))
            }
            "__atomic_fetch_or" | "__c11_atomic_fetch_or" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Or, args, res_c_ty, false, false, span))
            }
            "__atomic_fetch_xor" | "__c11_atomic_fetch_xor" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Xor, args, res_c_ty, false, false, span))
            }
            "__atomic_fetch_nand" | "__sync_fetch_and_nand" => {
                Some(self.lower_atomic_nand(args, res_c_ty, false, span))
            }
            "__atomic_add_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Add, args, res_c_ty, true, false, span))
            }
            "__atomic_sub_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Sub, args, res_c_ty, true, false, span))
            }
            "__atomic_and_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::And, args, res_c_ty, true, false, span))
            }
            "__atomic_or_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Or, args, res_c_ty, true, false, span))
            }
            "__atomic_xor_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Xor, args, res_c_ty, true, false, span))
            }
            "__atomic_nand_fetch" | "__sync_nand_and_fetch" => {
                Some(self.lower_atomic_nand(args, res_c_ty, true, span))
            }
            "__sync_fetch_and_add" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Add, args, res_c_ty, false, false, span))
            }
            "__sync_fetch_and_sub" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Sub, args, res_c_ty, false, false, span))
            }
            "__sync_fetch_and_and" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::And, args, res_c_ty, false, false, span))
            }
            "__sync_fetch_and_or" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Or, args, res_c_ty, false, false, span))
            }
            "__sync_fetch_and_xor" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Xor, args, res_c_ty, false, false, span))
            }
            "__sync_add_and_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Add, args, res_c_ty, true, false, span))
            }
            "__sync_sub_and_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Sub, args, res_c_ty, true, false, span))
            }
            "__sync_and_and_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::And, args, res_c_ty, true, false, span))
            }
            "__sync_or_and_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Or, args, res_c_ty, true, false, span))
            }
            "__sync_xor_and_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Xor, args, res_c_ty, true, false, span))
            }
            "__atomic_compare_exchange_n" if args.len() >= 3 => Some(self.lower_cmpxchg_common(
                &args[0],
                &args[1],
                &args[2],
                false,
                args.get(4),
                args.get(5),
                span,
            )),
            "__c11_atomic_compare_exchange_strong" | "__c11_atomic_compare_exchange_weak"
                if args.len() >= 3 =>
            {
                Some(self.lower_cmpxchg_common(
                    &args[0],
                    &args[1],
                    &args[2],
                    false,
                    args.get(3),
                    args.get(4),
                    span,
                ))
            }
            "__atomic_compare_exchange" if args.len() >= 3 => Some(self.lower_cmpxchg_common(
                &args[0],
                &args[1],
                &args[2],
                true,
                args.get(4),
                args.get(5),
                span,
            )),
            "__sync_bool_compare_and_swap" | "__sync_val_compare_and_swap" if args.len() >= 3 => {
                let is_bool = name == "__sync_bool_compare_and_swap";
                let ptr_rv = self.lower_expr_rvalue(&args[0]);
                let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
                let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    _ => CTypeArena::INT,
                };
                let val_ssa = self.ml.lower_value_type(val_c_ty);
                let old_rv = self.lower_expr_rvalue(&args[1]);
                let new_rv = self.lower_expr_rvalue(&args[2]);
                let expected = self.cast_to_ssa(old_rv, val_c_ty, val_ssa, Some(&args[1].span));
                let new_val = self.cast_to_ssa(new_rv, val_c_ty, val_ssa, Some(&args[2].span));
                let pair_ty = self.ml.intern_type(SsaType::Struct {
                    name: None,
                    fields: vec![val_ssa, SsaTypeTable::I1],
                    packed: false,
                });
                let pair = self.emit(
                    pair_ty,
                    Inst::CmpXchg {
                        ptr,
                        expected,
                        new_val,
                        success: AtomicOrdering::SeqCst,
                        failure: AtomicOrdering::SeqCst,
                    },
                    Some(span),
                );
                if is_bool {
                    let ok_i1 = self.emit(
                        SsaTypeTable::I1,
                        Inst::ExtractValue {
                            agg: pair,
                            agg_ty: pair_ty,
                            indices: vec![1],
                        },
                        Some(span),
                    );
                    let out = self.emit(
                        SsaTypeTable::I8,
                        Inst::ZExt {
                            val: ok_i1,
                            to: SsaTypeTable::I8,
                        },
                        Some(span),
                    );
                    Some(RValue {
                        val: out,
                        c_ty: CTypeArena::BOOL,
                        ssa_ty: SsaTypeTable::I8,
                    })
                } else {
                    let old_val = self.emit(
                        val_ssa,
                        Inst::ExtractValue {
                            agg: pair,
                            agg_ty: pair_ty,
                            indices: vec![0],
                        },
                        Some(span),
                    );
                    Some(RValue {
                        val: old_val,
                        c_ty: val_c_ty,
                        ssa_ty: val_ssa,
                    })
                }
            }
            "__atomic_thread_fence"
            | "__atomic_signal_fence"
            | "__c11_atomic_thread_fence"
            | "__c11_atomic_signal_fence"
            | "__sync_synchronize" => {
                let ord = if name == "__sync_synchronize" {
                    AtomicOrdering::SeqCst
                } else {
                    clamp_fence_ordering(self.eval_ordering(args.first()))
                };
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Fence { ordering: ord },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__c11_atomic_is_lock_free" if !args.is_empty() => {
                let max_w = if self.ml.config.target.arch == "wasm32" {
                    8
                } else {
                    u64::from(self.ml.config.target.pointer_width)
                };
                let out = if let Some(cv) = self.ml.eval_const_expr(&args[0]) {
                    let sz = cv.as_u128().unwrap_or(0);
                    let ok = sz >= 1 && sz <= u128::from(max_w) && sz.is_power_of_two();
                    self.emit_const_int(SsaTypeTable::I8, u128::from(ok), Some(span))
                } else {
                    let rv = self.lower_expr_rvalue(&args[0]);
                    let cmp_ty = match self.ml.type_cache.get(rv.ssa_ty) {
                        Some(SsaType::Int { bits }) if *bits > 64 => {
                            self.ml.intern_type(SsaType::Int { bits: *bits })
                        }
                        _ => SsaTypeTable::I64,
                    };
                    let sz = self.cast_int(rv.val, rv.ssa_ty, cmp_ty, false, Some(&args[0].span));
                    let zero = self.emit_const_int(cmp_ty, 0, Some(span));
                    let one = self.emit_const_int(cmp_ty, 1, Some(span));
                    let max_val = self.emit_const_int(cmp_ty, u128::from(max_w), Some(span));
                    let ge_one = self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Uge,
                            lhs: sz,
                            rhs: one,
                        },
                        Some(span),
                    );
                    let le_max = self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Ule,
                            lhs: sz,
                            rhs: max_val,
                        },
                        Some(span),
                    );
                    let sz_m1 = self.emit(
                        cmp_ty,
                        Inst::BinOp {
                            op: BinOp::Sub,
                            lhs: sz,
                            rhs: one,
                        },
                        Some(span),
                    );
                    let masked = self.emit(
                        cmp_ty,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: sz,
                            rhs: sz_m1,
                        },
                        Some(span),
                    );
                    let is_pow2 = self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Eq,
                            lhs: masked,
                            rhs: zero,
                        },
                        Some(span),
                    );
                    let ok1 = self.emit(
                        SsaTypeTable::I1,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: ge_one,
                            rhs: le_max,
                        },
                        Some(span),
                    );
                    let ok = self.emit(
                        SsaTypeTable::I1,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: ok1,
                            rhs: is_pow2,
                        },
                        Some(span),
                    );
                    self.emit(
                        SsaTypeTable::I8,
                        Inst::ZExt {
                            val: ok,
                            to: SsaTypeTable::I8,
                        },
                        Some(span),
                    )
                };
                Some(RValue {
                    val: out,
                    c_ty: CTypeArena::BOOL,
                    ssa_ty: SsaTypeTable::I8,
                })
            }
            "__builtin_expect" if !args.is_empty() => {
                let v = self.lower_expr_rvalue(&args[0]);
                if let Some(exp) = args.get(1) {
                    let _ = self.lower_expr_rvalue(exp);
                }
                Some(v)
            }
            "__builtin_isnan" if !args.is_empty() => {
                let v = self.lower_expr_rvalue(&args[0]);
                let cmp = self.emit(
                    SsaTypeTable::I1,
                    Inst::FCmp {
                        pred: FCmpPred::Uno,
                        lhs: v.val,
                        rhs: v.val,
                    },
                    Some(span),
                );
                let out = self.emit(
                    SsaTypeTable::I32,
                    Inst::ZExt {
                        val: cmp,
                        to: SsaTypeTable::I32,
                    },
                    Some(span),
                );
                Some(RValue {
                    val: out,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                })
            }
            "__builtin_isinf"
            | "__builtin_isinf_sign"
            | "__builtin_isfinite"
            | "__builtin_signbit"
                if !args.is_empty() =>
            {
                let v = self.lower_expr_rvalue(&args[0]);
                if self.ml.type_cache.float_bits(v.ssa_ty) == Some(80) {
                    let slot = self.emit_entry_alloca(v.ssa_ty, 16);
                    self.emit(
                        SsaTypeTable::VOID,
                        Inst::Store {
                            ptr: slot,
                            val: v.val,
                            align: 16,
                            volatile: false,
                            atomic: None,
                        },
                        Some(span),
                    );
                    let off8 = self.emit_const_int(SsaTypeTable::I64, 8, Some(span));
                    let se_ptr = self.emit(
                        SsaTypeTable::PTR,
                        Inst::Gep {
                            base: slot,
                            base_ty: SsaTypeTable::I8,
                            indices: vec![GepIndex::Elem(off8)],
                        },
                        Some(span),
                    );
                    let se = self.emit(
                        SsaTypeTable::I16,
                        Inst::Load {
                            ptr: se_ptr,
                            ty: SsaTypeTable::I16,
                            align: 8,
                            volatile: false,
                            atomic: None,
                        },
                        Some(span),
                    );
                    let out = if name == "__builtin_signbit" {
                        let sh15 = self.emit_const_int(SsaTypeTable::I16, 15, Some(span));
                        let sb = self.emit(
                            SsaTypeTable::I16,
                            Inst::BinOp {
                                op: BinOp::LShr,
                                lhs: se,
                                rhs: sh15,
                            },
                            Some(span),
                        );
                        self.cast_int(sb, SsaTypeTable::I16, SsaTypeTable::I32, false, Some(span))
                    } else {
                        let exp_mask = self.emit_const_int(SsaTypeTable::I16, 0x7fff, Some(span));
                        let exp = self.emit(
                            SsaTypeTable::I16,
                            Inst::BinOp {
                                op: BinOp::And,
                                lhs: se,
                                rhs: exp_mask,
                            },
                            Some(span),
                        );
                        if name == "__builtin_isfinite" {
                            let fin = self.emit(
                                SsaTypeTable::I1,
                                Inst::ICmp {
                                    pred: ICmpPred::Ult,
                                    lhs: exp,
                                    rhs: exp_mask,
                                },
                                Some(span),
                            );
                            self.emit(
                                SsaTypeTable::I32,
                                Inst::ZExt {
                                    val: fin,
                                    to: SsaTypeTable::I32,
                                },
                                Some(span),
                            )
                        } else {
                            let exp_eq = self.emit(
                                SsaTypeTable::I1,
                                Inst::ICmp {
                                    pred: ICmpPred::Eq,
                                    lhs: exp,
                                    rhs: exp_mask,
                                },
                                Some(span),
                            );
                            let m = self.emit(
                                SsaTypeTable::I64,
                                Inst::Load {
                                    ptr: slot,
                                    ty: SsaTypeTable::I64,
                                    align: 16,
                                    volatile: false,
                                    atomic: None,
                                },
                                Some(span),
                            );
                            let frac_mask = self.emit_const_int(
                                SsaTypeTable::I64,
                                0x7fff_ffff_ffff_ffff,
                                Some(span),
                            );
                            let frac = self.emit(
                                SsaTypeTable::I64,
                                Inst::BinOp {
                                    op: BinOp::And,
                                    lhs: m,
                                    rhs: frac_mask,
                                },
                                Some(span),
                            );
                            let zero64 = self.emit_const_int(SsaTypeTable::I64, 0, Some(span));
                            let frac_z = self.emit(
                                SsaTypeTable::I1,
                                Inst::ICmp {
                                    pred: ICmpPred::Eq,
                                    lhs: frac,
                                    rhs: zero64,
                                },
                                Some(span),
                            );
                            let is_inf = self.emit(
                                SsaTypeTable::I1,
                                Inst::BinOp {
                                    op: BinOp::And,
                                    lhs: exp_eq,
                                    rhs: frac_z,
                                },
                                Some(span),
                            );
                            if name == "__builtin_isinf" {
                                self.emit(
                                    SsaTypeTable::I32,
                                    Inst::ZExt {
                                        val: is_inf,
                                        to: SsaTypeTable::I32,
                                    },
                                    Some(span),
                                )
                            } else {
                                let sbit =
                                    self.emit_const_int(SsaTypeTable::I16, 0x8000, Some(span));
                                let masked_s = self.emit(
                                    SsaTypeTable::I16,
                                    Inst::BinOp {
                                        op: BinOp::And,
                                        lhs: se,
                                        rhs: sbit,
                                    },
                                    Some(span),
                                );
                                let z16 = self.emit_const_int(SsaTypeTable::I16, 0, Some(span));
                                let is_neg = self.emit(
                                    SsaTypeTable::I1,
                                    Inst::ICmp {
                                        pred: ICmpPred::Ne,
                                        lhs: masked_s,
                                        rhs: z16,
                                    },
                                    Some(span),
                                );
                                let neg1 = self.emit_const_int(
                                    SsaTypeTable::I32,
                                    (-1i32) as u128,
                                    Some(span),
                                );
                                let pos1 = self.emit_const_int(SsaTypeTable::I32, 1, Some(span));
                                let zero32 = self.emit_const_int(SsaTypeTable::I32, 0, Some(span));
                                let signed_inf = self.emit(
                                    SsaTypeTable::I32,
                                    Inst::Select {
                                        cond: is_neg,
                                        then_val: neg1,
                                        else_val: pos1,
                                    },
                                    Some(span),
                                );
                                self.emit(
                                    SsaTypeTable::I32,
                                    Inst::Select {
                                        cond: is_inf,
                                        then_val: signed_inf,
                                        else_val: zero32,
                                    },
                                    Some(span),
                                )
                            }
                        }
                    };
                    return Some(RValue {
                        val: out,
                        c_ty: CTypeArena::INT,
                        ssa_ty: SsaTypeTable::I32,
                    });
                }
                let (fp_val, int_ty, abs_mask, exp_mask, sign_shift) =
                    if v.ssa_ty == SsaTypeTable::F32 {
                        (
                            v.val,
                            SsaTypeTable::I32,
                            0x7fff_ffffu128,
                            0x7f80_0000u128,
                            31u128,
                        )
                    } else if v.ssa_ty == SsaTypeTable::F64 {
                        (
                            v.val,
                            SsaTypeTable::I64,
                            0x7fff_ffff_ffff_ffffu128,
                            0x7ff0_0000_0000_0000u128,
                            63u128,
                        )
                    } else {
                        let f64_v = self.emit(
                            SsaTypeTable::F64,
                            Inst::FpCast {
                                op: FpCastOp::FpTrunc,
                                val: v.val,
                                to: SsaTypeTable::F64,
                            },
                            Some(span),
                        );
                        (
                            f64_v,
                            SsaTypeTable::I64,
                            0x7fff_ffff_ffff_ffffu128,
                            0x7ff0_0000_0000_0000u128,
                            63u128,
                        )
                    };
                let bits = self.emit(
                    int_ty,
                    Inst::BitCast {
                        val: fp_val,
                        to: int_ty,
                    },
                    Some(span),
                );
                let out = if name == "__builtin_signbit" {
                    let sh = self.emit_const_int(int_ty, sign_shift, Some(span));
                    let s = self.emit(
                        int_ty,
                        Inst::BinOp {
                            op: BinOp::LShr,
                            lhs: bits,
                            rhs: sh,
                        },
                        Some(span),
                    );
                    self.cast_int(s, int_ty, SsaTypeTable::I32, false, Some(span))
                } else {
                    let mask_v = self.emit_const_int(int_ty, abs_mask, Some(span));
                    let abs_v = self.emit(
                        int_ty,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: bits,
                            rhs: mask_v,
                        },
                        Some(span),
                    );
                    let exp_v = self.emit_const_int(int_ty, exp_mask, Some(span));
                    if name == "__builtin_isfinite" {
                        let fin = self.emit(
                            SsaTypeTable::I1,
                            Inst::ICmp {
                                pred: ICmpPred::Ult,
                                lhs: abs_v,
                                rhs: exp_v,
                            },
                            Some(span),
                        );
                        self.emit(
                            SsaTypeTable::I32,
                            Inst::ZExt {
                                val: fin,
                                to: SsaTypeTable::I32,
                            },
                            Some(span),
                        )
                    } else {
                        let is_inf = self.emit(
                            SsaTypeTable::I1,
                            Inst::ICmp {
                                pred: ICmpPred::Eq,
                                lhs: abs_v,
                                rhs: exp_v,
                            },
                            Some(span),
                        );
                        if name == "__builtin_isinf" {
                            self.emit(
                                SsaTypeTable::I32,
                                Inst::ZExt {
                                    val: is_inf,
                                    to: SsaTypeTable::I32,
                                },
                                Some(span),
                            )
                        } else {
                            let sh = self.emit_const_int(int_ty, sign_shift, Some(span));
                            let s = self.emit(
                                int_ty,
                                Inst::BinOp {
                                    op: BinOp::LShr,
                                    lhs: bits,
                                    rhs: sh,
                                },
                                Some(span),
                            );
                            let zero_i = self.emit_const_int(int_ty, 0, Some(span));
                            let is_neg = self.emit(
                                SsaTypeTable::I1,
                                Inst::ICmp {
                                    pred: ICmpPred::Ne,
                                    lhs: s,
                                    rhs: zero_i,
                                },
                                Some(span),
                            );
                            let neg1 =
                                self.emit_const_int(SsaTypeTable::I32, (-1i32) as u128, Some(span));
                            let pos1 = self.emit_const_int(SsaTypeTable::I32, 1, Some(span));
                            let zero32 = self.emit_const_int(SsaTypeTable::I32, 0, Some(span));
                            let signed_inf = self.emit(
                                SsaTypeTable::I32,
                                Inst::Select {
                                    cond: is_neg,
                                    then_val: neg1,
                                    else_val: pos1,
                                },
                                Some(span),
                            );
                            self.emit(
                                SsaTypeTable::I32,
                                Inst::Select {
                                    cond: is_inf,
                                    then_val: signed_inf,
                                    else_val: zero32,
                                },
                                Some(span),
                            )
                        }
                    }
                };
                Some(RValue {
                    val: out,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                })
            }
            "__builtin_constant_p" if !args.is_empty() => {
                let is_const = self
                    .ml
                    .checked
                    .const_values
                    .contains_key(&(args[0].expr_id as u32))
                    || self.ml.eval_const_expr(&args[0]).is_some();
                let v = self.emit_const_int(SsaTypeTable::I32, u128::from(is_const), Some(span));
                Some(RValue {
                    val: v,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                })
            }
            "__builtin_unreachable" => {
                self.terminate(Term::Trap(TrapCode::Unreachable));
                Some(void_rv(self))
            }
            "__builtin_trap" | "__builtin_abort" => {
                self.terminate(Term::Trap(TrapCode::ExplicitTrap));
                Some(void_rv(self))
            }
            "__builtin_alloca" | "__builtin_alloca_uninitialized" => {
                let count = if let Some(a) = args.first() {
                    let rv = self.lower_expr_rvalue(a);
                    self.cast_int(rv.val, rv.ssa_ty, SsaTypeTable::I64, false, Some(&a.span))
                } else {
                    self.emit_const_int(SsaTypeTable::I64, 0, Some(span))
                };
                let ptr = self.emit(
                    SsaTypeTable::PTR,
                    Inst::Alloca {
                        ty: SsaTypeTable::I8,
                        align: 16,
                        count: Some(count),
                    },
                    Some(span),
                );
                Some(RValue {
                    val: ptr,
                    c_ty: CTypeArena::VOID_PTR,
                    ssa_ty: SsaTypeTable::PTR,
                })
            }
            "__builtin_memcpy" | "__builtin_memmove" if args.len() >= 3 => {
                let allow_overlap = name == "__builtin_memmove";
                let dst_rv = self.lower_expr_rvalue(&args[0]);
                let src_rv = self.lower_expr_rvalue(&args[1]);
                let len_rv = self.lower_expr_rvalue(&args[2]);
                let dst = self.ensure_ptr(dst_rv, &args[0].span);
                let src = self.ensure_ptr(src_rv, &args[1].span);
                let len = self.cast_int(
                    len_rv.val,
                    len_rv.ssa_ty,
                    SsaTypeTable::I64,
                    false,
                    Some(&args[2].span),
                );
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Memcpy {
                        dst,
                        src,
                        len,
                        volatile: false,
                        allow_overlap,
                    },
                    Some(span),
                );
                Some(RValue {
                    val: dst,
                    c_ty: CTypeArena::VOID_PTR,
                    ssa_ty: SsaTypeTable::PTR,
                })
            }
            "__builtin_memset" if args.len() >= 3 => {
                let dst_rv = self.lower_expr_rvalue(&args[0]);
                let val_rv = self.lower_expr_rvalue(&args[1]);
                let len_rv = self.lower_expr_rvalue(&args[2]);
                let dst = self.ensure_ptr(dst_rv, &args[0].span);
                let val = self.cast_int(
                    val_rv.val,
                    val_rv.ssa_ty,
                    SsaTypeTable::I8,
                    false,
                    Some(&args[1].span),
                );
                let len = self.cast_int(
                    len_rv.val,
                    len_rv.ssa_ty,
                    SsaTypeTable::I64,
                    false,
                    Some(&args[2].span),
                );
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Memset {
                        dst,
                        val,
                        len,
                        volatile: false,
                    },
                    Some(span),
                );
                Some(RValue {
                    val: dst,
                    c_ty: CTypeArena::VOID_PTR,
                    ssa_ty: SsaTypeTable::PTR,
                })
            }
            "__builtin_strlen" if !args.is_empty() => {
                let s_rv = self.lower_expr_rvalue(&args[0]);
                let s_ptr = self.ensure_ptr(s_rv, &args[0].span);
                let ret_ty = self.ml.ptr_int_ty;
                let fid =
                    self.ml
                        .get_or_declare_func("strlen", vec![SsaTypeTable::PTR], ret_ty, false);
                let v = self.emit(
                    ret_ty,
                    Inst::Call {
                        callee: fid,
                        args: vec![s_ptr],
                    },
                    Some(span),
                );
                Some(RValue {
                    val: v,
                    c_ty: res_c_ty,
                    ssa_ty: ret_ty,
                })
            }
            "__builtin_strcmp" if args.len() >= 2 => {
                let a_rv = self.lower_expr_rvalue(&args[0]);
                let b_rv = self.lower_expr_rvalue(&args[1]);
                let a_ptr = self.ensure_ptr(a_rv, &args[0].span);
                let b_ptr = self.ensure_ptr(b_rv, &args[1].span);
                let fid = self.ml.get_or_declare_func(
                    "strcmp",
                    vec![SsaTypeTable::PTR, SsaTypeTable::PTR],
                    SsaTypeTable::I32,
                    false,
                );
                let v = self.emit(
                    SsaTypeTable::I32,
                    Inst::Call {
                        callee: fid,
                        args: vec![a_ptr, b_ptr],
                    },
                    Some(span),
                );
                Some(RValue {
                    val: v,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                })
            }
            "__builtin_strncmp" | "__builtin_memcmp" if args.len() >= 3 => {
                let lib_name = if name == "__builtin_strncmp" {
                    "strncmp"
                } else {
                    "memcmp"
                };
                let a_rv = self.lower_expr_rvalue(&args[0]);
                let b_rv = self.lower_expr_rvalue(&args[1]);
                let n_rv = self.lower_expr_rvalue(&args[2]);
                let a_ptr = self.ensure_ptr(a_rv, &args[0].span);
                let b_ptr = self.ensure_ptr(b_rv, &args[1].span);
                let size_ty = self.ml.ptr_int_ty;
                let n_val =
                    self.cast_int(n_rv.val, n_rv.ssa_ty, size_ty, false, Some(&args[2].span));
                let fid = self.ml.get_or_declare_func(
                    lib_name,
                    vec![SsaTypeTable::PTR, SsaTypeTable::PTR, size_ty],
                    SsaTypeTable::I32,
                    false,
                );
                let v = self.emit(
                    SsaTypeTable::I32,
                    Inst::Call {
                        callee: fid,
                        args: vec![a_ptr, b_ptr, n_val],
                    },
                    Some(span),
                );
                Some(RValue {
                    val: v,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                })
            }
            "__builtin_return_address" | "__builtin_frame_address" => {
                let level = args
                    .first()
                    .and_then(|e| self.ml.eval_const_expr(e))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as u32;
                let intr_name = if name == "__builtin_return_address" {
                    "llvm.returnaddress"
                } else {
                    "llvm.frameaddress.p0"
                };
                let fid = self.ml.get_or_declare_func(
                    intr_name,
                    vec![SsaTypeTable::I32],
                    SsaTypeTable::PTR,
                    false,
                );
                let lvl = self.emit_const_int(SsaTypeTable::I32, u128::from(level), Some(span));
                let v = self.emit(
                    SsaTypeTable::PTR,
                    Inst::Call {
                        callee: fid,
                        args: vec![lvl],
                    },
                    Some(span),
                );
                Some(RValue {
                    val: v,
                    c_ty: CTypeArena::VOID_PTR,
                    ssa_ty: SsaTypeTable::PTR,
                })
            }
            "__builtin_extract_return_addr" if !args.is_empty() => {
                let rv = self.lower_expr_rvalue(&args[0]);
                let val = self.ensure_ptr(rv, &args[0].span);
                Some(RValue {
                    val,
                    c_ty: CTypeArena::VOID_PTR,
                    ssa_ty: SsaTypeTable::PTR,
                })
            }
            "__builtin_memchr" if args.len() >= 3 => {
                let s_rv = self.lower_expr_rvalue(&args[0]);
                let c_rv = self.lower_expr_rvalue(&args[1]);
                let n_rv = self.lower_expr_rvalue(&args[2]);
                let s_ptr = self.ensure_ptr(s_rv, &args[0].span);
                let c_val = self.cast_int(
                    c_rv.val,
                    c_rv.ssa_ty,
                    SsaTypeTable::I32,
                    true,
                    Some(&args[1].span),
                );
                let size_ty = self.ml.ptr_int_ty;
                let n_val =
                    self.cast_int(n_rv.val, n_rv.ssa_ty, size_ty, false, Some(&args[2].span));
                let fid = self.ml.get_or_declare_func(
                    "memchr",
                    vec![SsaTypeTable::PTR, SsaTypeTable::I32, size_ty],
                    SsaTypeTable::PTR,
                    false,
                );
                let v = self.emit(
                    SsaTypeTable::PTR,
                    Inst::Call {
                        callee: fid,
                        args: vec![s_ptr, c_val, n_val],
                    },
                    Some(span),
                );
                Some(RValue {
                    val: v,
                    c_ty: CTypeArena::VOID_PTR,
                    ssa_ty: SsaTypeTable::PTR,
                })
            }
            "__builtin_strcpy" | "__builtin_strcat" if args.len() >= 2 => {
                let lib_name = if name == "__builtin_strcpy" {
                    "strcpy"
                } else {
                    "strcat"
                };
                let dst_rv = self.lower_expr_rvalue(&args[0]);
                let src_rv = self.lower_expr_rvalue(&args[1]);
                let dst_ptr = self.ensure_ptr(dst_rv, &args[0].span);
                let src_ptr = self.ensure_ptr(src_rv, &args[1].span);
                let fid = self.ml.get_or_declare_func(
                    lib_name,
                    vec![SsaTypeTable::PTR, SsaTypeTable::PTR],
                    SsaTypeTable::PTR,
                    false,
                );
                let v = self.emit(
                    SsaTypeTable::PTR,
                    Inst::Call {
                        callee: fid,
                        args: vec![dst_ptr, src_ptr],
                    },
                    Some(span),
                );
                Some(RValue {
                    val: v,
                    c_ty: res_c_ty,
                    ssa_ty: SsaTypeTable::PTR,
                })
            }
            "__builtin_strncpy" | "__builtin_strncat" if args.len() >= 3 => {
                let lib_name = if name == "__builtin_strncpy" {
                    "strncpy"
                } else {
                    "strncat"
                };
                let dst_rv = self.lower_expr_rvalue(&args[0]);
                let src_rv = self.lower_expr_rvalue(&args[1]);
                let n_rv = self.lower_expr_rvalue(&args[2]);
                let dst_ptr = self.ensure_ptr(dst_rv, &args[0].span);
                let src_ptr = self.ensure_ptr(src_rv, &args[1].span);
                let size_ty = self.ml.ptr_int_ty;
                let n_val =
                    self.cast_int(n_rv.val, n_rv.ssa_ty, size_ty, false, Some(&args[2].span));
                let fid = self.ml.get_or_declare_func(
                    lib_name,
                    vec![SsaTypeTable::PTR, SsaTypeTable::PTR, size_ty],
                    SsaTypeTable::PTR,
                    false,
                );
                let v = self.emit(
                    SsaTypeTable::PTR,
                    Inst::Call {
                        callee: fid,
                        args: vec![dst_ptr, src_ptr, n_val],
                    },
                    Some(span),
                );
                Some(RValue {
                    val: v,
                    c_ty: res_c_ty,
                    ssa_ty: SsaTypeTable::PTR,
                })
            }
            "__builtin_object_size" | "__builtin_dynamic_object_size" if !args.is_empty() => {
                let kind = args
                    .get(1)
                    .and_then(|e| self.ml.eval_const_expr(e))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let size_ty = self.ml.ptr_int_ty;
                let bits = self.ml.type_cache.int_bits(size_ty).unwrap_or(64);
                let unknown = if (kind & 2) != 0 {
                    0u128
                } else {
                    mask_to_bits(bits, u128::MAX)
                };
                let v = self.emit_const_int(size_ty, unknown, Some(span));
                Some(RValue {
                    val: v,
                    c_ty: res_c_ty,
                    ssa_ty: size_ty,
                })
            }
            "__builtin_va_start" if !args.is_empty() => {
                let ap = self.lower_va_list_ptr(&args[0]);
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::VaCtl {
                        op: VaOp::Start,
                        ap,
                        src: None,
                    },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__builtin_va_end" if !args.is_empty() => {
                let ap = self.lower_va_list_ptr(&args[0]);
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::VaCtl {
                        op: VaOp::End,
                        ap,
                        src: None,
                    },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__builtin_va_copy" if args.len() >= 2 => {
                let ap = self.lower_va_list_ptr(&args[0]);
                let src = self.lower_va_list_ptr(&args[1]);
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::VaCtl {
                        op: VaOp::Copy,
                        ap,
                        src: Some(src),
                    },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__builtin_prefetch" | "__builtin_assume" => {
                for a in args {
                    let _ = self.lower_expr_rvalue(a);
                }
                Some(void_rv(self))
            }
            "__builtin_add_overflow" | "__builtin_sub_overflow" | "__builtin_mul_overflow"
                if args.len() >= 3 =>
            {
                let bop = match name {
                    "__builtin_add_overflow" => BinOp::Add,
                    "__builtin_sub_overflow" => BinOp::Sub,
                    _ => BinOp::Mul,
                };
                Some(self.lower_overflow_builtin(
                    bop,
                    &args[0],
                    &args[1],
                    CTypeArena::INT,
                    Some(&args[2]),
                    span,
                ))
            }
            "__builtin_add_overflow_p"
            | "__builtin_sub_overflow_p"
            | "__builtin_mul_overflow_p"
                if args.len() >= 3 =>
            {
                let bop = match name {
                    "__builtin_add_overflow_p" => BinOp::Add,
                    "__builtin_sub_overflow_p" => BinOp::Sub,
                    _ => BinOp::Mul,
                };
                let out_c = self.ml.checked.expr_type(args[2].expr_id);
                Some(self.lower_overflow_builtin(bop, &args[0], &args[1], out_c, None, span))
            }
            "__builtin_bswap16" if !args.is_empty() => {
                let rv = self.lower_expr_rvalue(&args[0]);
                let v = self.cast_int(rv.val, rv.ssa_ty, SsaTypeTable::I16, false, Some(span));
                let sh8 = self.emit_const_int(SsaTypeTable::I16, 8, Some(span));
                let hi = self.emit(
                    SsaTypeTable::I16,
                    Inst::BinOp {
                        op: BinOp::Shl,
                        lhs: v,
                        rhs: sh8,
                    },
                    Some(span),
                );
                let lo = self.emit(
                    SsaTypeTable::I16,
                    Inst::BinOp {
                        op: BinOp::LShr,
                        lhs: v,
                        rhs: sh8,
                    },
                    Some(span),
                );
                let out = self.emit(
                    SsaTypeTable::I16,
                    Inst::BinOp {
                        op: BinOp::Or,
                        lhs: hi,
                        rhs: lo,
                    },
                    Some(span),
                );
                Some(RValue {
                    val: out,
                    c_ty: CTypeArena::USHORT,
                    ssa_ty: SsaTypeTable::I16,
                })
            }
            "__builtin_bswap32" if !args.is_empty() => {
                let rv = self.lower_expr_rvalue(&args[0]);
                let v = self.cast_int(rv.val, rv.ssa_ty, SsaTypeTable::I32, false, Some(span));
                let out = self.emit_bswap32(v, span);
                Some(RValue {
                    val: out,
                    c_ty: CTypeArena::UINT,
                    ssa_ty: SsaTypeTable::I32,
                })
            }
            "__builtin_bswap64" if !args.is_empty() => {
                let rv = self.lower_expr_rvalue(&args[0]);
                let v = self.cast_int(rv.val, rv.ssa_ty, SsaTypeTable::I64, false, Some(span));
                let out = self.emit_bswap64(v, span);
                Some(RValue {
                    val: out,
                    c_ty: CTypeArena::ULLONG,
                    ssa_ty: SsaTypeTable::I64,
                })
            }
            "__builtin_popcount"
            | "__builtin_popcountl"
            | "__builtin_popcountll"
            | "__builtin_parity"
            | "__builtin_parityl"
            | "__builtin_parityll"
            | "__builtin_clz"
            | "__builtin_clzl"
            | "__builtin_clzll"
            | "__builtin_ctz"
            | "__builtin_ctzl"
            | "__builtin_ctzll"
            | "__builtin_ffs"
            | "__builtin_ffsl"
            | "__builtin_ffsll"
                if !args.is_empty() =>
            {
                let rv = self.lower_expr_rvalue(&args[0]);
                let is_64 = name.ends_with("ll")
                    || (name.ends_with('l') && self.ml.config.target.pointer_width >= 8);
                let ty = if is_64 {
                    SsaTypeTable::I64
                } else {
                    SsaTypeTable::I32
                };
                let bits = if is_64 { 64u16 } else { 32u16 };
                let v = self.cast_int(
                    rv.val,
                    rv.ssa_ty,
                    ty,
                    self.ml.c_is_signed(rv.c_ty),
                    Some(span),
                );
                let out = if name.starts_with("__builtin_popcount") {
                    self.emit_popcount(v, ty, bits, span)
                } else if name.starts_with("__builtin_parity") {
                    let pc = self.emit_popcount(v, ty, bits, span);
                    let one = self.emit_const_int(SsaTypeTable::I32, 1, Some(span));
                    self.emit(
                        SsaTypeTable::I32,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: pc,
                            rhs: one,
                        },
                        Some(span),
                    )
                } else if name.starts_with("__builtin_clz") {
                    self.emit_clz(v, ty, bits, span)
                } else if name.starts_with("__builtin_ctz") {
                    self.emit_ctz(v, ty, bits, span)
                } else {
                    // ffs(x): 0 if x == 0 else ctz(x) + 1
                    let zero = self.emit_const_int(ty, 0, Some(span));
                    let is_z = self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Eq,
                            lhs: v,
                            rhs: zero,
                        },
                        Some(span),
                    );
                    let ctz = self.emit_ctz(v, ty, bits, span);
                    let one = self.emit_const_int(SsaTypeTable::I32, 1, Some(span));
                    let plus1 = self.emit(
                        SsaTypeTable::I32,
                        Inst::BinOp {
                            op: BinOp::Add,
                            lhs: ctz,
                            rhs: one,
                        },
                        Some(span),
                    );
                    let z32 = self.emit_const_int(SsaTypeTable::I32, 0, Some(span));
                    self.emit(
                        SsaTypeTable::I32,
                        Inst::Select {
                            cond: is_z,
                            then_val: z32,
                            else_val: plus1,
                        },
                        Some(span),
                    )
                };
                Some(RValue {
                    val: out,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                })
            }
            _ => None,
        }
    }

    fn lower_atomic_rmw(
        &mut self,
        op: AtomicRmwOp,
        args: &[Expr],
        res_c_ty: CTypeId,
        return_new: bool,
        scale_ptr: bool,
        span: &SourceSpan,
    ) -> RValue {
        if args.len() < 2 {
            let z = self.emit_const_int(SsaTypeTable::I32, 0, Some(span));
            return RValue {
                val: z,
                c_ty: CTypeArena::INT,
                ssa_ty: SsaTypeTable::I32,
            };
        }
        let ptr_rv = self.lower_expr_rvalue(&args[0]);
        let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
        let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
            CTypeKind::Ptr(p) => p,
            _ => res_c_ty,
        };
        let val_ssa = self.ml.lower_value_type(val_c_ty);
        let is_ptr_val = val_ssa == SsaTypeTable::PTR;
        let rmw_ssa = if is_ptr_val {
            self.ml.ptr_int_ty
        } else {
            val_ssa
        };
        let rhs_rv = self.lower_expr_rvalue(&args[1]);
        let mut rhs = if is_ptr_val {
            if rhs_rv.ssa_ty == SsaTypeTable::PTR {
                self.emit(
                    rmw_ssa,
                    Inst::PtrToInt {
                        val: rhs_rv.val,
                        to: rmw_ssa,
                    },
                    Some(&args[1].span),
                )
            } else {
                self.cast_int(
                    rhs_rv.val,
                    rhs_rv.ssa_ty,
                    rmw_ssa,
                    self.ml.c_is_signed(rhs_rv.c_ty),
                    Some(&args[1].span),
                )
            }
        } else {
            self.cast_to_ssa(rhs_rv, val_c_ty, rmw_ssa, Some(&args[1].span))
        };
        if scale_ptr
            && matches!(op, AtomicRmwOp::Add | AtomicRmwOp::Sub)
            && rhs_rv.ssa_ty != SsaTypeTable::PTR
        {
            if let CTypeKind::Ptr(elem) = self.ml.checked.types.get(val_c_ty).kind {
                let sz = self.ml.c_sizeof(elem);
                if sz > 1 {
                    let sz_val = self.emit_const_int(rmw_ssa, u128::from(sz), Some(span));
                    rhs = self.emit(
                        rmw_ssa,
                        Inst::BinOp {
                            op: BinOp::Mul,
                            lhs: rhs,
                            rhs: sz_val,
                        },
                        Some(span),
                    );
                }
            }
        }
        let ord = self.eval_ordering(args.get(2));
        let old = self.emit(
            rmw_ssa,
            Inst::AtomicRmw {
                op,
                ptr,
                val: rhs,
                ordering: ord,
            },
            Some(span),
        );
        let out_int = if return_new {
            let bop = match op {
                AtomicRmwOp::Add => Some(BinOp::Add),
                AtomicRmwOp::Sub => Some(BinOp::Sub),
                AtomicRmwOp::And => Some(BinOp::And),
                AtomicRmwOp::Or => Some(BinOp::Or),
                AtomicRmwOp::Xor => Some(BinOp::Xor),
                _ => None,
            };
            if let Some(op_bin) = bop {
                self.emit(
                    rmw_ssa,
                    Inst::BinOp {
                        op: op_bin,
                        lhs: old,
                        rhs,
                    },
                    Some(span),
                )
            } else {
                rhs
            }
        } else {
            old
        };
        let out = if is_ptr_val {
            self.emit(
                SsaTypeTable::PTR,
                Inst::IntToPtr {
                    val: out_int,
                    to: SsaTypeTable::PTR,
                },
                Some(span),
            )
        } else {
            out_int
        };
        RValue {
            val: out,
            c_ty: val_c_ty,
            ssa_ty: val_ssa,
        }
    }

    fn lower_atomic_nand(
        &mut self,
        args: &[Expr],
        res_c_ty: CTypeId,
        return_new: bool,
        span: &SourceSpan,
    ) -> RValue {
        if args.len() < 2 {
            let z = self.emit_const_int(SsaTypeTable::I32, 0, Some(span));
            return RValue {
                val: z,
                c_ty: CTypeArena::INT,
                ssa_ty: SsaTypeTable::I32,
            };
        }
        let ptr_rv = self.lower_expr_rvalue(&args[0]);
        let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
        let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
            CTypeKind::Ptr(p) => p,
            _ => res_c_ty,
        };
        let val_ssa = self.ml.lower_value_type(val_c_ty);
        let rmw_ssa = if self.ml.type_cache.is_int(val_ssa) {
            val_ssa
        } else {
            self.ml.ptr_int_ty
        };
        let rhs_rv = self.lower_expr_rvalue(&args[1]);
        let rhs = self.cast_to_ssa(rhs_rv, val_c_ty, rmw_ssa, Some(&args[1].span));
        let succ = self.eval_ordering(args.get(2));
        let fail = clamp_cmpxchg_failure(succ, succ);
        let align = self.ml.c_alignof(val_c_ty);

        let cur_slot = self.emit_entry_alloca(rmw_ssa, align);
        let new_slot = self.emit_entry_alloca(rmw_ssa, align);
        let init_val = self.emit(
            rmw_ssa,
            Inst::Load {
                ptr,
                ty: rmw_ssa,
                align,
                volatile: false,
                atomic: Some(AtomicOrdering::Relaxed),
            },
            Some(span),
        );
        self.emit(
            SsaTypeTable::VOID,
            Inst::Store {
                ptr: cur_slot,
                val: init_val,
                align,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        let loop_bb = self.new_block("atomic.nand.loop");
        let done_bb = self.new_block("atomic.nand.done");
        self.terminate(Term::Br(loop_bb));
        self.switch_to_block(loop_bb);
        let exp = self.emit(
            rmw_ssa,
            Inst::Load {
                ptr: cur_slot,
                ty: rmw_ssa,
                align,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        let and_v = self.emit(
            rmw_ssa,
            Inst::BinOp {
                op: BinOp::And,
                lhs: exp,
                rhs,
            },
            Some(span),
        );
        let nand_v = self.emit(
            rmw_ssa,
            Inst::UnaryOp {
                op: SsaUnaryOp::BitNot,
                operand: and_v,
            },
            Some(span),
        );
        self.emit(
            SsaTypeTable::VOID,
            Inst::Store {
                ptr: new_slot,
                val: nand_v,
                align,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        let pair_ty = self.ml.intern_type(SsaType::Struct {
            name: None,
            fields: vec![rmw_ssa, SsaTypeTable::I1],
            packed: false,
        });
        let pair = self.emit(
            pair_ty,
            Inst::CmpXchg {
                ptr,
                expected: exp,
                new_val: nand_v,
                success: succ,
                failure: fail,
            },
            Some(span),
        );
        let old_val = self.emit(
            rmw_ssa,
            Inst::ExtractValue {
                agg: pair,
                agg_ty: pair_ty,
                indices: vec![0],
            },
            Some(span),
        );
        let ok_i1 = self.emit(
            SsaTypeTable::I1,
            Inst::ExtractValue {
                agg: pair,
                agg_ty: pair_ty,
                indices: vec![1],
            },
            Some(span),
        );
        self.emit(
            SsaTypeTable::VOID,
            Inst::Store {
                ptr: cur_slot,
                val: old_val,
                align,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        self.terminate(Term::CondBr {
            cond: ok_i1,
            then_bb: done_bb,
            else_bb: loop_bb,
        });
        self.switch_to_block(done_bb);
        let out_slot = if return_new { new_slot } else { cur_slot };
        let res = self.emit(
            rmw_ssa,
            Inst::Load {
                ptr: out_slot,
                ty: rmw_ssa,
                align,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        RValue {
            val: res,
            c_ty: val_c_ty,
            ssa_ty: rmw_ssa,
        }
    }

    fn emit_bswap32(&mut self, v: ValueId, span: &SourceSpan) -> ValueId {
        let m1 = self.emit_const_int(SsaTypeTable::I32, 0x00FF_00FF, Some(span));
        let s8 = self.emit_const_int(SsaTypeTable::I32, 8, Some(span));
        let s16 = self.emit_const_int(SsaTypeTable::I32, 16, Some(span));
        let a = self.emit(
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::LShr,
                lhs: v,
                rhs: s8,
            },
            Some(span),
        );
        let a = self.emit(
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::And,
                lhs: a,
                rhs: m1,
            },
            Some(span),
        );
        let b = self.emit(
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::And,
                lhs: v,
                rhs: m1,
            },
            Some(span),
        );
        let b = self.emit(
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::Shl,
                lhs: b,
                rhs: s8,
            },
            Some(span),
        );
        let sw = self.emit(
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::Or,
                lhs: a,
                rhs: b,
            },
            Some(span),
        );
        let hi = self.emit(
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::Shl,
                lhs: sw,
                rhs: s16,
            },
            Some(span),
        );
        let lo = self.emit(
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::LShr,
                lhs: sw,
                rhs: s16,
            },
            Some(span),
        );
        self.emit(
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::Or,
                lhs: hi,
                rhs: lo,
            },
            Some(span),
        )
    }

    fn emit_bswap64(&mut self, v: ValueId, span: &SourceSpan) -> ValueId {
        let s32 = self.emit_const_int(SsaTypeTable::I64, 32, Some(span));
        let lo32 = self.emit(
            SsaTypeTable::I32,
            Inst::Trunc {
                val: v,
                to: SsaTypeTable::I32,
            },
            Some(span),
        );
        let hi_sh = self.emit(
            SsaTypeTable::I64,
            Inst::BinOp {
                op: BinOp::LShr,
                lhs: v,
                rhs: s32,
            },
            Some(span),
        );
        let hi32 = self.emit(
            SsaTypeTable::I32,
            Inst::Trunc {
                val: hi_sh,
                to: SsaTypeTable::I32,
            },
            Some(span),
        );
        let r_lo = self.emit_bswap32(lo32, span);
        let r_hi = self.emit_bswap32(hi32, span);
        let z_lo = self.emit(
            SsaTypeTable::I64,
            Inst::ZExt {
                val: r_lo,
                to: SsaTypeTable::I64,
            },
            Some(span),
        );
        let z_hi = self.emit(
            SsaTypeTable::I64,
            Inst::ZExt {
                val: r_hi,
                to: SsaTypeTable::I64,
            },
            Some(span),
        );
        let placed = self.emit(
            SsaTypeTable::I64,
            Inst::BinOp {
                op: BinOp::Shl,
                lhs: z_lo,
                rhs: s32,
            },
            Some(span),
        );
        self.emit(
            SsaTypeTable::I64,
            Inst::BinOp {
                op: BinOp::Or,
                lhs: placed,
                rhs: z_hi,
            },
            Some(span),
        )
    }

    fn emit_popcount(
        &mut self,
        mut x: ValueId,
        ty: SsaTypeId,
        bits: u16,
        span: &SourceSpan,
    ) -> ValueId {
        let (m1, m2, m4) = if bits == 64 {
            (
                0x5555_5555_5555_5555u128,
                0x3333_3333_3333_3333u128,
                0x0F0F_0F0F_0F0F_0F0Fu128,
            )
        } else {
            (0x5555_5555u128, 0x3333_3333u128, 0x0F0F_0F0Fu128)
        };
        let s1 = self.emit_const_int(ty, 1, Some(span));
        let s2 = self.emit_const_int(ty, 2, Some(span));
        let s4 = self.emit_const_int(ty, 4, Some(span));
        let s8 = self.emit_const_int(ty, 8, Some(span));
        let s16 = self.emit_const_int(ty, 16, Some(span));
        let c1 = self.emit_const_int(ty, m1, Some(span));
        let c2 = self.emit_const_int(ty, m2, Some(span));
        let c4 = self.emit_const_int(ty, m4, Some(span));
        let t = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::LShr,
                lhs: x,
                rhs: s1,
            },
            Some(span),
        );
        let t = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: t,
                rhs: c1,
            },
            Some(span),
        );
        x = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::Sub,
                lhs: x,
                rhs: t,
            },
            Some(span),
        );
        let a = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: x,
                rhs: c2,
            },
            Some(span),
        );
        let b = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::LShr,
                lhs: x,
                rhs: s2,
            },
            Some(span),
        );
        let b = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: b,
                rhs: c2,
            },
            Some(span),
        );
        x = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: a,
                rhs: b,
            },
            Some(span),
        );
        let t = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::LShr,
                lhs: x,
                rhs: s4,
            },
            Some(span),
        );
        x = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: x,
                rhs: t,
            },
            Some(span),
        );
        x = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: x,
                rhs: c4,
            },
            Some(span),
        );
        let t = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::LShr,
                lhs: x,
                rhs: s8,
            },
            Some(span),
        );
        x = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: x,
                rhs: t,
            },
            Some(span),
        );
        let t = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::LShr,
                lhs: x,
                rhs: s16,
            },
            Some(span),
        );
        x = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: x,
                rhs: t,
            },
            Some(span),
        );
        if bits == 64 {
            let s32 = self.emit_const_int(ty, 32, Some(span));
            let t = self.emit(
                ty,
                Inst::BinOp {
                    op: BinOp::LShr,
                    lhs: x,
                    rhs: s32,
                },
                Some(span),
            );
            x = self.emit(
                ty,
                Inst::BinOp {
                    op: BinOp::Add,
                    lhs: x,
                    rhs: t,
                },
                Some(span),
            );
        }
        let mask = self.emit_const_int(ty, 0x7f, Some(span));
        x = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: x,
                rhs: mask,
            },
            Some(span),
        );
        self.cast_int(x, ty, SsaTypeTable::I32, false, Some(span))
    }

    fn emit_clz(&mut self, mut x: ValueId, ty: SsaTypeId, bits: u16, span: &SourceSpan) -> ValueId {
        let mut s = 1u128;
        while s < u128::from(bits) {
            let sv = self.emit_const_int(ty, s, Some(span));
            let sh = self.emit(
                ty,
                Inst::BinOp {
                    op: BinOp::LShr,
                    lhs: x,
                    rhs: sv,
                },
                Some(span),
            );
            x = self.emit(
                ty,
                Inst::BinOp {
                    op: BinOp::Or,
                    lhs: x,
                    rhs: sh,
                },
                Some(span),
            );
            s *= 2;
        }
        let pc = self.emit_popcount(x, ty, bits, span);
        let bw = self.emit_const_int(SsaTypeTable::I32, u128::from(bits), Some(span));
        self.emit(
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::Sub,
                lhs: bw,
                rhs: pc,
            },
            Some(span),
        )
    }

    fn emit_ctz(&mut self, x: ValueId, ty: SsaTypeId, bits: u16, span: &SourceSpan) -> ValueId {
        let one = self.emit_const_int(ty, 1, Some(span));
        let neg_x = {
            let z = self.emit_const_int(ty, 0, Some(span));
            self.emit(
                ty,
                Inst::BinOp {
                    op: BinOp::Sub,
                    lhs: z,
                    rhs: x,
                },
                Some(span),
            )
        };
        let lsb = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: x,
                rhs: neg_x,
            },
            Some(span),
        );
        let below = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::Sub,
                lhs: lsb,
                rhs: one,
            },
            Some(span),
        );
        self.emit_popcount(below, ty, bits, span)
    }

    fn eval_ordering(&self, expr: Option<&Expr>) -> AtomicOrdering {
        let code = expr
            .and_then(|e| self.ml.eval_const_expr(e))
            .and_then(|v| v.as_i128())
            .unwrap_or(5);
        match code {
            0 => AtomicOrdering::Relaxed,
            1 | 2 => AtomicOrdering::Acquire,
            3 => AtomicOrdering::Release,
            4 => AtomicOrdering::AcqRel,
            _ => AtomicOrdering::SeqCst,
        }
    }

    fn make_complex(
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

    fn extract_complex(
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

    fn ensure_ptr(&mut self, rv: RValue, span: &SourceSpan) -> ValueId {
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

    pub(super) fn lower_cond_i1(&mut self, expr: &Expr) -> ValueId {
        let rv = self.lower_expr_rvalue(expr);
        self.value_to_i1(rv, &expr.span)
    }

    fn value_to_i1(&mut self, rv: RValue, span: &SourceSpan) -> ValueId {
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

    fn cast_value(&mut self, rv: RValue, dst_c_ty: CTypeId, span: &SourceSpan) -> RValue {
        let dst_ssa = self.ml.lower_value_type(dst_c_ty);
        let val = self.cast_to_ssa(rv, dst_c_ty, dst_ssa, Some(span));
        RValue {
            val,
            c_ty: dst_c_ty,
            ssa_ty: dst_ssa,
        }
    }

    pub(super) fn cast_to_ssa(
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

    pub(super) fn cast_int(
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

fn clamp_load_ordering(ord: AtomicOrdering) -> AtomicOrdering {
    match ord {
        AtomicOrdering::Release => AtomicOrdering::Acquire,
        AtomicOrdering::AcqRel => AtomicOrdering::Acquire,
        other => other,
    }
}

fn clamp_store_ordering(ord: AtomicOrdering) -> AtomicOrdering {
    match ord {
        AtomicOrdering::Acquire => AtomicOrdering::Release,
        AtomicOrdering::AcqRel => AtomicOrdering::Release,
        other => other,
    }
}

fn clamp_fence_ordering(ord: AtomicOrdering) -> AtomicOrdering {
    match ord {
        AtomicOrdering::Relaxed => AtomicOrdering::Acquire,
        other => other,
    }
}

fn clamp_cmpxchg_failure(succ: AtomicOrdering, fail: AtomicOrdering) -> AtomicOrdering {
    let base = match fail {
        AtomicOrdering::Release | AtomicOrdering::AcqRel => AtomicOrdering::Acquire,
        other => other,
    };
    match (succ, base) {
        (
            AtomicOrdering::Relaxed | AtomicOrdering::Release,
            AtomicOrdering::Acquire | AtomicOrdering::SeqCst,
        ) => AtomicOrdering::Relaxed,
        (AtomicOrdering::Acquire | AtomicOrdering::AcqRel, AtomicOrdering::SeqCst) => {
            AtomicOrdering::Acquire
        }
        _ => base,
    }
}

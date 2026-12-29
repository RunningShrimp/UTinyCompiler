//! Lvalue address computation, member/index lowering, loads, stores, and bitfields.

use crate::c_v2::lower::{
    BitfieldAccess, FuncLower, LValue, RValue, bf_wide_bits, concat_string_lits, mask_to_bits,
};
use crate::c_v2::types::{CTypeKind, FieldLookup, TypeId as CTypeId};
use crate::c_v2::{Expr, ExprKind, UnaryOp};
use utiny_base::diagnostic::SourceSpan;
use utiny_ir::ssa::{
    AtomicOrdering, BinOp, GepIndex, Inst, SsaTypeTable, SymbolRef, TypeId as SsaTypeId, ValueId,
};

impl<'a, 'b> FuncLower<'a, 'b> {
    pub(in crate::c_v2::lower) fn load_from_lvalue(
        &mut self,
        lv: &LValue,
        span: &SourceSpan,
    ) -> RValue {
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
    pub(in crate::c_v2::lower) fn store_to_ptr(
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

    pub(in crate::c_v2::lower) fn store_bitfield(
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

    pub(in crate::c_v2::lower) fn try_lower_lvalue(&mut self, expr: &Expr) -> Option<LValue> {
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

    pub(in crate::c_v2::lower) fn effective_member_align(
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
}

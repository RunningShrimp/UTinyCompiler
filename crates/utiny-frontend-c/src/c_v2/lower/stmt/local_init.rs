//! Local variable initialization, string literal fills, designated initializers, and byte GEPs.

use crate::c_v2::span::CSpan;
use utiny_ir::ssa::{GepIndex, Inst, SsaTypeTable, SymbolRef, ValueId};

use crate::c_v2::types::{CTypeKind, TypeId as CTypeId};
use crate::c_v2::{Designator, Expr, ExprKind, InitItem, Initializer, RecordKind};

use super::super::{
    BitfieldAccess, FuncLower, concat_string_lits, encode_c_string_bytes, unwrap_paren,
};

impl<'a, 'b> FuncLower<'a, 'b> {
    pub(in crate::c_v2::lower) fn lower_local_init(
        &mut self,
        slot: ValueId,
        c_ty: CTypeId,
        align: u32,
        init: &Initializer,
    ) {
        let kind = self.ml.checked.types.get(c_ty).kind.clone();
        // Zero-fill top-level aggregates ONCE so nested designated initializers never wipe siblings.
        if let Initializer::List(_, span) = init {
            if matches!(kind, CTypeKind::Array { .. } | CTypeKind::Record(_)) {
                let total_sz = self.ml.c_sizeof(c_ty);
                if total_sz > 0 {
                    let z8 = self.emit_const_int(SsaTypeTable::I8, 0, Some(span));
                    let len_v =
                        self.emit_const_int(SsaTypeTable::I64, u128::from(total_sz), Some(span));
                    self.emit(
                        SsaTypeTable::VOID,
                        Inst::Memset {
                            dst: slot,
                            val: z8,
                            len: len_v,
                            volatile: false,
                        },
                        Some(span),
                    );
                }
            }
        }
        self.lower_local_init_inner(slot, c_ty, align, init);
    }

    fn try_unwrap_str_init(init: &Initializer) -> Option<&Expr> {
        match init {
            Initializer::Expr(e) => {
                let inner = unwrap_paren(e);
                matches!(inner.kind, ExprKind::Str(_)).then_some(inner)
            }
            Initializer::List(items, _) if items.len() == 1 && items[0].designators.is_empty() => {
                Self::try_unwrap_str_init(&items[0].init)
            }
            _ => None,
        }
    }

    fn is_whole_agg_expr_init(&self, target_ty: CTypeId, init: &Initializer) -> bool {
        let Initializer::Expr(e) = init else {
            return false;
        };
        if let CTypeKind::Record(target_rid) = self.ml.checked.types.get(target_ty).kind {
            let inner = unwrap_paren(e);
            if let CTypeKind::Record(expr_rid) = self
                .ml
                .checked
                .types
                .get(self.ml.checked.expr_type(inner.expr_id))
                .kind
            {
                return expr_rid == target_rid;
            }
        }
        false
    }

    fn emit_local_string_init(
        &mut self,
        slot: ValueId,
        c_ty: CTypeId,
        elem: CTypeId,
        len: Option<u64>,
        str_expr: &Expr,
    ) -> bool {
        let ExprKind::Str(parts) = &str_expr.kind else {
            return false;
        };
        let (bytes, prefix) = concat_string_lits(parts);
        let big_endian = self.ml.config.target.endianness == "big";
        let encoded = encode_c_string_bytes(&bytes, prefix, &self.ml.checked.types, big_endian);
        let elem_sz = self.ml.c_sizeof(elem).max(1);
        let unit_count = encoded.len() as u64 / elem_sz.max(1);
        let arr_len = len.unwrap_or(unit_count);
        let total_sz = self.ml.c_sizeof(c_ty).max(arr_len.saturating_mul(elem_sz));
        // Caller may have already zero-filled list inits, but for bare Expr string init zero tail.
        let gid = self.ml.intern_string_literal(&bytes, prefix);
        let src = self.emit(
            SsaTypeTable::PTR,
            Inst::ConstAddr {
                sym: SymbolRef::Global(gid),
            },
            Some(&str_expr.span),
        );
        let copy_n = (encoded.len() as u64).min(total_sz);
        if total_sz > copy_n {
            let z8 = self.emit_const_int(SsaTypeTable::I8, 0, Some(&str_expr.span));
            let len_v = self.emit_const_int(
                SsaTypeTable::I64,
                u128::from(total_sz),
                Some(&str_expr.span),
            );
            self.emit(
                SsaTypeTable::VOID,
                Inst::Memset {
                    dst: slot,
                    val: z8,
                    len: len_v,
                    volatile: false,
                },
                Some(&str_expr.span),
            );
        }
        let cn_v = self.emit_const_int(SsaTypeTable::I64, u128::from(copy_n), Some(&str_expr.span));
        self.emit(
            SsaTypeTable::VOID,
            Inst::Memcpy {
                dst: slot,
                src,
                len: cn_v,
                volatile: false,
                allow_overlap: false,
            },
            Some(&str_expr.span),
        );
        true
    }

    fn lower_local_init_inner(
        &mut self,
        slot: ValueId,
        c_ty: CTypeId,
        align: u32,
        init: &Initializer,
    ) {
        let kind = self.ml.checked.types.get(c_ty).kind.clone();
        // P0 #12 + P1 #13: string literal (bare or braced `{"hi"}`) initializing char/wide array.
        if let CTypeKind::Array { elem, len } = kind {
            let elem_kind = self.ml.checked.types.get(elem).kind.clone();
            if matches!(
                elem_kind,
                CTypeKind::Char
                    | CTypeKind::SChar
                    | CTypeKind::UChar
                    | CTypeKind::Short
                    | CTypeKind::UShort
                    | CTypeKind::Int
                    | CTypeKind::UInt
            ) {
                if let Some(str_e) = Self::try_unwrap_str_init(init) {
                    let _ = self.emit_local_string_init(slot, c_ty, elem, len, str_e);
                    return;
                }
            }
        }
        match (kind, init) {
            (CTypeKind::Array { elem, len }, Initializer::List(items, _)) => {
                let n = len.unwrap_or(items.len() as u64) as usize;
                let elem_sz = self.ml.c_sizeof(elem);
                let elem_align = self.ml.c_alignof(elem).min(align).max(1);
                let mut cursor = 0usize;
                let mut i = 0usize;
                while i < items.len() {
                    let item = &items[i];
                    if !item.designators.is_empty() {
                        let (start, end) = self.ml.eval_array_designator_range(item, cursor, n);
                        for idx in start..=end {
                            let off = (idx as u64).saturating_mul(elem_sz);
                            let elem_ptr = self.emit_byte_gep(slot, off, Some(&item.span));
                            self.apply_local_designators(
                                elem_ptr,
                                elem,
                                elem_align,
                                &item.designators[1..],
                                &item.init,
                                &item.span,
                            );
                        }
                        cursor = end.saturating_add(1);
                        i += 1;
                    } else if cursor < n {
                        let off = (cursor as u64).saturating_mul(elem_sz);
                        let elem_ptr = self.emit_byte_gep(slot, off, Some(&item.span));
                        let elem_is_agg = matches!(
                            self.ml.checked.types.get(elem).kind,
                            CTypeKind::Array { .. } | CTypeKind::Record(_)
                        );
                        if elem_is_agg
                            && matches!(&item.init, Initializer::Expr(_))
                            && !self.is_whole_agg_expr_init(elem, &item.init)
                        {
                            self.lower_local_init_from_slice(
                                elem_ptr, elem, elem_align, items, &mut i,
                            );
                        } else {
                            self.lower_local_init_inner(elem_ptr, elem, elem_align, &item.init);
                            i += 1;
                        }
                        cursor += 1;
                    } else {
                        i += 1;
                    }
                }
            }
            (CTypeKind::Record(rid), Initializer::List(items, _)) => {
                let rec = self.ml.checked.types.record(rid).clone();
                let mut cursor = 0usize;
                let mut i = 0usize;
                while i < items.len() {
                    let item = &items[i];
                    if let Some(Designator::Field(fname, _)) = item.designators.first() {
                        if let Some(found) = self.ml.checked.types.lookup_field(rid, fname) {
                            let fptr =
                                self.emit_byte_gep(slot, found.byte_offset, Some(&item.span));
                            if let Some(bw) = found.bit_width {
                                if item.designators.len() == 1 {
                                    if let Initializer::Expr(e) = &item.init {
                                        let rv = self.lower_expr_rvalue(e);
                                        let bf = BitfieldAccess {
                                            bit_offset: found.bit_offset.unwrap_or(0),
                                            bit_width: bw,
                                            storage_unit_bytes: found
                                                .storage_unit_bytes
                                                .unwrap_or(4),
                                            signed: self.ml.c_is_signed(found.ty),
                                        };
                                        self.store_bitfield(
                                            fptr, bf, found.ty, false, rv, &item.span,
                                        );
                                    }
                                }
                            } else {
                                let fa = self.effective_member_align(
                                    rid,
                                    align,
                                    found.ty,
                                    found.byte_offset,
                                );
                                self.apply_local_designators(
                                    fptr,
                                    found.ty,
                                    fa,
                                    &item.designators[1..],
                                    &item.init,
                                    &item.span,
                                );
                            }
                            if rec.kind == RecordKind::Union {
                                cursor = rec.fields.len();
                            } else if let Some(p) = rec
                                .fields
                                .iter()
                                .position(|f| f.name.as_deref() == Some(fname.as_str()))
                            {
                                cursor = p + 1;
                            }
                            i += 1;
                            continue;
                        }
                    }
                    if let Some(f) = rec.fields.get(cursor) {
                        let fptr = self.emit_byte_gep(slot, f.byte_offset, Some(&item.span));
                        if let Some(bw) = f.bit_width {
                            if let Initializer::Expr(e) = &item.init {
                                let rv = self.lower_expr_rvalue(e);
                                let bf = BitfieldAccess {
                                    bit_offset: f.bit_offset.unwrap_or(0),
                                    bit_width: bw,
                                    storage_unit_bytes: f.storage_unit_bytes.unwrap_or(4),
                                    signed: self.ml.c_is_signed(f.ty),
                                };
                                self.store_bitfield(fptr, bf, f.ty, false, rv, &item.span);
                            }
                            i += 1;
                        } else {
                            let fa = self.effective_member_align(rid, align, f.ty, f.byte_offset);
                            let f_is_agg = matches!(
                                self.ml.checked.types.get(f.ty).kind,
                                CTypeKind::Array { .. } | CTypeKind::Record(_)
                            );
                            if f_is_agg
                                && matches!(&item.init, Initializer::Expr(_))
                                && !self.is_whole_agg_expr_init(f.ty, &item.init)
                            {
                                self.lower_local_init_from_slice(fptr, f.ty, fa, items, &mut i);
                            } else {
                                self.lower_local_init_inner(fptr, f.ty, fa, &item.init);
                                i += 1;
                            }
                        }
                    } else {
                        i += 1;
                    }
                    cursor = if rec.kind == RecordKind::Union {
                        rec.fields.len()
                    } else {
                        cursor + 1
                    };
                }
            }
            (_, Initializer::Expr(e)) => {
                if self.ml.c_is_record(c_ty).is_some() {
                    if let Some(src_lv) = self.try_lower_lvalue(e) {
                        if self.ml.config.ubsan {
                            self.ubsan_check_lvalue_bases(&src_lv.member_bases, &e.span);
                            self.ubsan_check_type_mismatch(
                                src_lv.ptr,
                                src_lv.c_ty,
                                src_lv.align,
                                false,
                                &e.span,
                            );
                        }
                        let sz = self.ml.c_sizeof(c_ty);
                        if sz > 0 {
                            let len_v = self.emit_const_int(
                                SsaTypeTable::I64,
                                u128::from(sz),
                                Some(&e.span),
                            );
                            self.emit(
                                SsaTypeTable::VOID,
                                Inst::Memcpy {
                                    dst: slot,
                                    src: src_lv.ptr,
                                    len: len_v,
                                    volatile: src_lv.is_volatile,
                                    allow_overlap: false,
                                },
                                Some(&e.span),
                            );
                        }
                        return;
                    }
                }
                let rv = self.lower_expr_rvalue(e);
                self.store_to_ptr(slot, c_ty, align, false, false, rv, &e.span);
            }
            (_, Initializer::List(items, span)) => {
                if let Some(first) = items.first() {
                    self.lower_local_init_inner(slot, c_ty, align, &first.init);
                } else {
                    // C23 empty initializer on scalar: `int x = {};`.
                    let ssa_ty = self.ml.lower_value_type(c_ty);
                    let z = self.emit_zero_val(ssa_ty, Some(span));
                    self.emit(
                        SsaTypeTable::VOID,
                        Inst::Store {
                            ptr: slot,
                            val: z,
                            align,
                            volatile: false,
                            atomic: None,
                        },
                        Some(span),
                    );
                }
            }
        }
    }

    fn apply_local_designators(
        &mut self,
        slot: ValueId,
        c_ty: CTypeId,
        align: u32,
        desigs: &[Designator],
        init: &Initializer,
        span: &CSpan,
    ) {
        let Some((first, rest)) = desigs.split_first() else {
            self.lower_local_init_inner(slot, c_ty, align, init);
            return;
        };
        match (self.ml.checked.types.get(c_ty).kind.clone(), first) {
            (CTypeKind::Array { elem, len }, Designator::Index(idx_e, _)) => {
                let idx = self
                    .ml
                    .eval_const_expr(idx_e)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as usize;
                let n = len.unwrap_or(idx as u64 + 1) as usize;
                if idx < n {
                    let off = (idx as u64).saturating_mul(self.ml.c_sizeof(elem));
                    let ep = self.emit_byte_gep(slot, off, Some(span));
                    self.apply_local_designators(
                        ep,
                        elem,
                        self.ml.c_alignof(elem).min(align).max(1),
                        rest,
                        init,
                        span,
                    );
                }
            }
            (CTypeKind::Array { elem, len }, Designator::IndexRange(lo_e, hi_e, _)) => {
                let lo = self
                    .ml
                    .eval_const_expr(lo_e)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as usize;
                let hi = self
                    .ml
                    .eval_const_expr(hi_e)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(lo as u64) as usize;
                let n = len.unwrap_or(hi as u64 + 1) as usize;
                if lo <= hi {
                    let esz = self.ml.c_sizeof(elem);
                    let ea = self.ml.c_alignof(elem).min(align).max(1);
                    for idx in lo..=hi.min(n.saturating_sub(1)) {
                        let ep =
                            self.emit_byte_gep(slot, (idx as u64).saturating_mul(esz), Some(span));
                        self.apply_local_designators(ep, elem, ea, rest, init, span);
                    }
                }
            }
            (CTypeKind::Record(rid), Designator::Field(fname, _)) => {
                if let Some(found) = self.ml.checked.types.lookup_field(rid, fname) {
                    let fptr = self.emit_byte_gep(slot, found.byte_offset, Some(span));
                    if let Some(bw) = found.bit_width {
                        if rest.is_empty() {
                            if let Initializer::Expr(e) = init {
                                let rv = self.lower_expr_rvalue(e);
                                let bf = BitfieldAccess {
                                    bit_offset: found.bit_offset.unwrap_or(0),
                                    bit_width: bw,
                                    storage_unit_bytes: found.storage_unit_bytes.unwrap_or(4),
                                    signed: self.ml.c_is_signed(found.ty),
                                };
                                self.store_bitfield(fptr, bf, found.ty, false, rv, span);
                            }
                        }
                    } else {
                        self.apply_local_designators(
                            fptr,
                            found.ty,
                            self.effective_member_align(rid, align, found.ty, found.byte_offset),
                            rest,
                            init,
                            span,
                        );
                    }
                }
            }
            _ => self.lower_local_init_inner(slot, c_ty, align, init),
        }
    }

    fn lower_local_init_from_slice(
        &mut self,
        slot: ValueId,
        c_ty: CTypeId,
        align: u32,
        items: &[InitItem],
        idx: &mut usize,
    ) {
        if *idx >= items.len() {
            return;
        }
        let kind = self.ml.checked.types.get(c_ty).kind.clone();
        match kind {
            CTypeKind::Array { elem, len } => {
                if let Some(str_e) = Self::try_unwrap_str_init(&items[*idx].init) {
                    let elem_kind = self.ml.checked.types.get(elem).kind.clone();
                    if matches!(
                        elem_kind,
                        CTypeKind::Char
                            | CTypeKind::SChar
                            | CTypeKind::UChar
                            | CTypeKind::Short
                            | CTypeKind::UShort
                            | CTypeKind::Int
                            | CTypeKind::UInt
                    ) {
                        let _ = self.emit_local_string_init(slot, c_ty, elem, len, str_e);
                        *idx += 1;
                        return;
                    }
                }
                let n = len.unwrap_or(0) as usize;
                let esz = self.ml.c_sizeof(elem);
                let ea = self.ml.c_alignof(elem).min(align).max(1);
                let elem_is_agg = matches!(
                    self.ml.checked.types.get(elem).kind,
                    CTypeKind::Array { .. } | CTypeKind::Record(_)
                );
                for k in 0..n {
                    if *idx >= items.len() || !items[*idx].designators.is_empty() {
                        break;
                    }
                    let ep = self.emit_byte_gep(
                        slot,
                        (k as u64).saturating_mul(esz),
                        Some(&items[*idx].span),
                    );
                    if elem_is_agg
                        && matches!(&items[*idx].init, Initializer::Expr(_))
                        && !self.is_whole_agg_expr_init(elem, &items[*idx].init)
                    {
                        self.lower_local_init_from_slice(ep, elem, ea, items, idx);
                    } else {
                        self.lower_local_init_inner(ep, elem, ea, &items[*idx].init);
                        *idx += 1;
                    }
                }
            }
            CTypeKind::Record(rid) => {
                let rec = self.ml.checked.types.record(rid).clone();
                for f in &rec.fields {
                    if *idx >= items.len() || !items[*idx].designators.is_empty() {
                        break;
                    }
                    let fp = self.emit_byte_gep(slot, f.byte_offset, Some(&items[*idx].span));
                    if let Some(bw) = f.bit_width {
                        if let Initializer::Expr(e) = &items[*idx].init {
                            let rv = self.lower_expr_rvalue(e);
                            let bf = BitfieldAccess {
                                bit_offset: f.bit_offset.unwrap_or(0),
                                bit_width: bw,
                                storage_unit_bytes: f.storage_unit_bytes.unwrap_or(4),
                                signed: self.ml.c_is_signed(f.ty),
                            };
                            self.store_bitfield(fp, bf, f.ty, false, rv, &items[*idx].span);
                        }
                        *idx += 1;
                    } else {
                        let fa = self.effective_member_align(rid, align, f.ty, f.byte_offset);
                        let f_is_agg = matches!(
                            self.ml.checked.types.get(f.ty).kind,
                            CTypeKind::Array { .. } | CTypeKind::Record(_)
                        );
                        if f_is_agg
                            && matches!(&items[*idx].init, Initializer::Expr(_))
                            && !self.is_whole_agg_expr_init(f.ty, &items[*idx].init)
                        {
                            self.lower_local_init_from_slice(fp, f.ty, fa, items, idx);
                        } else {
                            self.lower_local_init_inner(fp, f.ty, fa, &items[*idx].init);
                            *idx += 1;
                        }
                    }
                    if rec.kind == RecordKind::Union {
                        break;
                    }
                }
            }
            _ => {
                self.lower_local_init_inner(slot, c_ty, align, &items[*idx].init);
                *idx += 1;
            }
        }
    }

    pub(in crate::c_v2::lower) fn emit_byte_gep(
        &mut self,
        base: ValueId,
        byte_offset: u64,
        span: Option<&CSpan>,
    ) -> ValueId {
        if byte_offset == 0 {
            return base;
        }
        let off = self.emit_const_int(SsaTypeTable::I64, u128::from(byte_offset), span);
        self.emit(
            SsaTypeTable::PTR,
            Inst::Gep {
                base,
                base_ty: SsaTypeTable::I8,
                indices: vec![GepIndex::Elem(off)],
            },
            span,
        )
    }
}

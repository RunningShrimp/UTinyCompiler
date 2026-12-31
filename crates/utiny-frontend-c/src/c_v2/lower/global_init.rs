//! Global constant, designator, string, address, byte-buffer, and relocation initializers.

use std::collections::BTreeMap;

use crate::c_v2::span::CSpan;
use utiny_frontend_kit::diag::type_error;
use utiny_ir::ssa::{
    GlobalData, GlobalId, GlobalInit, Linkage, SsaType, SsaTypeTable, SymbolRef,
    TypeId as SsaTypeId,
};

use crate::c_v2::sema::ConstVal;
use crate::c_v2::types::{CTypeArena, CTypeKind, RecordId, TypeId as CTypeId};
use crate::c_v2::{
    BinaryOp, Designator, Expr, ExprKind, InitItem, Initializer, RecordKind, UnaryOp,
};

use super::{ModuleLowerer, concat_string_lits, encode_c_string_bytes, mask_to_bits, unwrap_paren};

impl<'a> ModuleLowerer<'a> {
    fn try_unwrap_global_str_init(init: &Initializer) -> Option<&Expr> {
        match init {
            Initializer::Expr(e) => {
                let inner = unwrap_paren(e);
                matches!(inner.kind, ExprKind::Str(_)).then_some(inner)
            }
            Initializer::List(items, _) if items.len() == 1 && items[0].designators.is_empty() => {
                Self::try_unwrap_global_str_init(&items[0].init)
            }
            _ => None,
        }
    }

    fn compute_global_array_len(&self, items: &[InitItem], elem: CTypeId) -> usize {
        let mut cursor = 0usize;
        let mut max_len = 0usize;
        let mut i = 0usize;
        while i < items.len() {
            let item = &items[i];
            if !item.designators.is_empty() {
                let (_start, end) = match item.designators.first() {
                    Some(Designator::Index(e, _)) => {
                        let idx = self
                            .eval_const_expr(e)
                            .and_then(|v| v.as_u64())
                            .unwrap_or(cursor as u64) as usize;
                        (idx, idx)
                    }
                    Some(Designator::IndexRange(lo, hi, _)) => {
                        let l = self
                            .eval_const_expr(lo)
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0) as usize;
                        let h = self
                            .eval_const_expr(hi)
                            .and_then(|v| v.as_u64())
                            .unwrap_or(l as u64) as usize;
                        (l, h.max(l))
                    }
                    _ => (cursor, cursor),
                };
                max_len = max_len.max(end.saturating_add(1));
                cursor = end.saturating_add(1);
                i += 1;
            } else {
                max_len = max_len.max(cursor.saturating_add(1));
                let elem_is_agg = matches!(
                    self.checked.types.get(elem).kind,
                    CTypeKind::Array { .. } | CTypeKind::Record(_)
                );
                if elem_is_agg
                    && matches!(&item.init, Initializer::Expr(_))
                    && !Self::is_compound_literal_init(&item.init)
                {
                    let consume = self.count_flat_scalars(elem).max(1);
                    i += consume;
                } else {
                    i += 1;
                }
                cursor += 1;
            }
        }
        max_len
    }

    fn is_compound_literal_init(init: &Initializer) -> bool {
        matches!(
            init,
            Initializer::Expr(e) if matches!(unwrap_paren(e).kind, ExprKind::CompoundLiteral(..))
        )
    }

    fn count_flat_scalars(&self, c_ty: CTypeId) -> usize {
        match self.checked.types.get(c_ty).kind.clone() {
            CTypeKind::Array { elem, len } => {
                len.unwrap_or(1) as usize * self.count_flat_scalars(elem)
            }
            CTypeKind::Record(rid) => {
                let rec = self.checked.types.record(rid);
                if rec.kind == RecordKind::Union {
                    rec.fields
                        .first()
                        .map(|f| self.count_flat_scalars(f.ty))
                        .unwrap_or(1)
                } else {
                    rec.fields
                        .iter()
                        .map(|f| self.count_flat_scalars(f.ty))
                        .sum()
                }
            }
            _ => 1,
        }
    }

    fn lower_global_string_init(
        &mut self,
        elem: CTypeId,
        len: Option<u64>,
        str_expr: &Expr,
    ) -> (SsaTypeId, GlobalInit) {
        let ExprKind::Str(parts) = &str_expr.kind else {
            return (SsaTypeTable::I8, GlobalInit::ZeroInit);
        };
        let (bytes, prefix) = concat_string_lits(parts);
        let big_endian = self.config.target.endianness == "big";
        let encoded = encode_c_string_bytes(&bytes, prefix, &self.checked.types, big_endian);
        let elem_sz = self.c_sizeof(elem).max(1) as usize;
        if elem_sz == 1 {
            let target_len = len.unwrap_or(encoded.len() as u64) as usize;
            let mut buf = encoded;
            buf.resize(target_len, 0);
            let arr_ty = self.intern_type(SsaType::Array {
                elem: SsaTypeTable::I8,
                len: buf.len() as u64,
            });
            return (arr_ty, GlobalInit::Bytes(buf));
        }
        // P1 #13: wide string array global uses exact code-unit element type (I16/I32).
        let unit_count = encoded.len() / elem_sz;
        let target_len = len.unwrap_or(unit_count as u64) as usize;
        let elem_ssa = self.int_ssa_ty((elem_sz * 8).clamp(8, 64) as u16);
        let mut units = Vec::with_capacity(target_len);
        for k in 0..target_len {
            let val = if k < unit_count {
                let start = k * elem_sz;
                let slice = &encoded[start..start + elem_sz];
                let mut v = 0u128;
                if big_endian {
                    for &b in slice {
                        v = (v << 8) | u128::from(b);
                    }
                } else {
                    for (idx, &b) in slice.iter().enumerate() {
                        v |= u128::from(b) << (idx * 8);
                    }
                }
                v
            } else {
                0
            };
            units.push(GlobalInit::Int {
                ty: elem_ssa,
                value: val,
            });
        }
        let arr_ty = self.intern_type(SsaType::Array {
            elem: elem_ssa,
            len: target_len as u64,
        });
        (arr_ty, GlobalInit::Aggregate(units))
    }

    fn zero_global_init_for(&mut self, c_ty: CTypeId, ssa_ty: SsaTypeId) -> GlobalInit {
        match self.checked.types.get(c_ty).kind.clone() {
            CTypeKind::Int128
            | CTypeKind::UInt128
            | CTypeKind::BitInt { .. }
            | CTypeKind::Char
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
            | CTypeKind::Bool
            | CTypeKind::Enum(_) => GlobalInit::Int {
                ty: ssa_ty,
                value: 0,
            },
            CTypeKind::Float | CTypeKind::Double | CTypeKind::LongDouble | CTypeKind::Float128 => {
                GlobalInit::Float {
                    ty: ssa_ty,
                    bits: 0,
                }
            }
            _ => GlobalInit::ZeroInit,
        }
    }

    pub(super) fn lower_global_init(
        &mut self,
        c_ty: CTypeId,
        ssa_ty: SsaTypeId,
        init: &Initializer,
    ) -> (SsaTypeId, GlobalInit) {
        let kind = self.checked.types.get(c_ty).kind.clone();
        if matches!(kind, CTypeKind::Record(_) | CTypeKind::Array { .. })
            && let Initializer::Expr(e) = init
            && let ExprKind::CompoundLiteral(_, inner_init) = &unwrap_paren(e).kind
        {
            return self.lower_global_init(c_ty, ssa_ty, inner_init);
        }
        // P0 #12 + P1 #13: bare or braced string literal initializing char/wide array.
        if let CTypeKind::Array { elem, len } = kind {
            let elem_kind = self.checked.types.get(elem).kind.clone();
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
                if let Some(str_e) = Self::try_unwrap_global_str_init(init) {
                    return self.lower_global_string_init(elem, len, str_e);
                }
            }
        }
        match (kind, init) {
            (CTypeKind::Array { elem, len }, Initializer::List(items, _)) => {
                let n = match len {
                    Some(l) if l > 0 => l as usize,
                    _ => self.compute_global_array_len(items, elem),
                };
                let elem_ssa = self.lower_value_type(elem);
                let mut slots: Vec<GlobalInit> = vec![GlobalInit::ZeroInit; n];
                let mut slot_tys: Vec<SsaTypeId> = vec![elem_ssa; n];
                let mut cursor = 0usize;
                let mut i = 0usize;
                let mut structured_ok = true;
                while i < items.len() {
                    let item = &items[i];
                    if !item.designators.is_empty() {
                        let (start, end) = self.eval_array_designator_range(item, cursor, n);
                        let end_excl = end.saturating_add(1).min(n);
                        if !item.designators[1..].is_empty()
                            && (start..end_excl).any(|k| slot_tys[k] != elem_ssa)
                        {
                            structured_ok = false;
                            break;
                        }
                        for k in start..end_excl {
                            match self.apply_global_designators(
                                &mut slots[k],
                                elem,
                                elem_ssa,
                                &item.designators[1..],
                                &item.init,
                            ) {
                                Ok(Some(updated_ty)) => slot_tys[k] = updated_ty,
                                Ok(None) => {}
                                Err(()) => {
                                    structured_ok = false;
                                    break;
                                }
                            }
                        }
                        if !structured_ok {
                            break;
                        }
                        cursor = end.saturating_add(1);
                        i += 1;
                    } else if cursor < n {
                        let elem_is_agg = matches!(
                            self.checked.types.get(elem).kind,
                            CTypeKind::Array { .. } | CTypeKind::Record(_)
                        );
                        let (st, si) = if elem_is_agg
                            && matches!(&item.init, Initializer::Expr(_))
                            && !Self::is_compound_literal_init(&item.init)
                        {
                            self.lower_global_init_from_slice(elem, elem_ssa, items, &mut i)
                        } else {
                            let res = self.lower_global_init(elem, elem_ssa, &item.init);
                            i += 1;
                            res
                        };
                        slot_tys[cursor] = st;
                        slots[cursor] = si;
                        cursor += 1;
                    } else {
                        i += 1;
                    }
                }
                let structured = if structured_ok {
                    self.finalize_global_array_slots(elem, elem_ssa, slot_tys, slots)
                } else {
                    None
                };
                match structured {
                    Some(res) => res,
                    None => {
                        let total = n.saturating_mul(self.c_sizeof(elem) as usize);
                        let mut buf = vec![0u8; total];
                        let mut relocs: BTreeMap<usize, GlobalInit> = BTreeMap::new();
                        self.fill_global_array_bytes(
                            elem,
                            Some(n as u64),
                            0,
                            init,
                            &mut buf,
                            &mut relocs,
                        );
                        self.finalize_global_bytes_with_relocs(buf, relocs)
                    }
                }
            }
            (CTypeKind::Record(rid), Initializer::List(items, _)) => {
                let rec = self.checked.types.record(rid).clone();
                if let Some(SsaType::Struct { fields, .. }) = self.type_cache.get(ssa_ty).cloned() {
                    if fields.len() == rec.fields.len()
                        && rec.kind != RecordKind::Union
                        && !rec.fields.iter().any(|f| f.bit_width.is_some())
                    {
                        let mut slot_inits: Vec<GlobalInit> =
                            vec![GlobalInit::ZeroInit; fields.len()];
                        let mut slot_tys: Vec<SsaTypeId> = fields.clone();
                        let mut cursor = 0usize;
                        let mut i = 0usize;
                        let mut structured_ok = true;
                        while i < items.len() {
                            let item = &items[i];
                            if let Some(Designator::Field(fname, _)) = item.designators.first() {
                                if let Some(pos) = rec
                                    .fields
                                    .iter()
                                    .position(|f| f.name.as_deref() == Some(fname.as_str()))
                                {
                                    let fc_ty = rec.fields[pos].ty;
                                    let fs_ty = fields[pos];
                                    if !item.designators[1..].is_empty() && slot_tys[pos] != fs_ty {
                                        structured_ok = false;
                                        break;
                                    }
                                    match self.apply_global_designators(
                                        &mut slot_inits[pos],
                                        fc_ty,
                                        fs_ty,
                                        &item.designators[1..],
                                        &item.init,
                                    ) {
                                        Ok(Some(updated_ty)) => slot_tys[pos] = updated_ty,
                                        Ok(None) => {}
                                        Err(()) => {
                                            structured_ok = false;
                                            break;
                                        }
                                    }
                                    cursor = pos + 1;
                                    i += 1;
                                    continue;
                                } else {
                                    structured_ok = false;
                                    break;
                                }
                            }
                            if cursor < fields.len() {
                                let fc_ty = rec.fields[cursor].ty;
                                let fs_ty = fields[cursor];
                                let f_is_agg = matches!(
                                    self.checked.types.get(fc_ty).kind,
                                    CTypeKind::Array { .. } | CTypeKind::Record(_)
                                );
                                let (ft, fi) = if f_is_agg
                                    && matches!(&item.init, Initializer::Expr(_))
                                    && !Self::is_compound_literal_init(&item.init)
                                {
                                    self.lower_global_init_from_slice(fc_ty, fs_ty, items, &mut i)
                                } else {
                                    let res = self.lower_global_init(fc_ty, fs_ty, &item.init);
                                    i += 1;
                                    res
                                };
                                slot_tys[cursor] = ft;
                                slot_inits[cursor] = fi;
                            } else {
                                i += 1;
                            }
                            cursor += 1;
                        }
                        if structured_ok {
                            if let Some(res) = self.finalize_global_record_slots(
                                &rec, ssa_ty, &fields, slot_tys, slot_inits,
                            ) {
                                return res;
                            }
                        }
                    }
                }
                // Fallback byte buffer for unions/bitfields/packed/overlapping records WITH pointer reloc tracking.
                let mut buf = vec![0u8; rec.size as usize];
                let mut relocs: BTreeMap<usize, GlobalInit> = BTreeMap::new();
                self.fill_global_record_bytes(rid, 0, items, &mut buf, &mut relocs);
                self.finalize_global_bytes_with_relocs(buf, relocs)
            }
            (CTypeKind::Ptr(_), Initializer::Expr(e)) => (ssa_ty, self.lower_global_ptr_init(e)),
            (_, Initializer::Expr(e)) => {
                if matches!(self.checked.types.get(c_ty).kind, CTypeKind::Bool)
                    && ssa_ty == SsaTypeTable::I8
                {
                    // P1 #9: normalize global _Bool initializer (e.g. `_Bool g = 5;` -> 1).
                    let val = match self.eval_global_const_for_type(e, c_ty) {
                        Some(cv) => u128::from(cv.is_nonzero()),
                        None => {
                            self.emit_global_init_error(
                                "non-constant _Bool value in global initializer",
                                &e.span,
                            );
                            return (ssa_ty, GlobalInit::ZeroInit);
                        }
                    };
                    return (
                        ssa_ty,
                        GlobalInit::Int {
                            ty: ssa_ty,
                            value: val,
                        },
                    );
                }
                if self.type_cache.is_int(ssa_ty) {
                    if let Some(bits) = self.type_cache.int_bits(ssa_ty) {
                        if let Some(cv) = self.eval_global_const_for_type(e, c_ty) {
                            let val = mask_to_bits(bits, cv.as_u128().unwrap_or(0));
                            return (
                                ssa_ty,
                                GlobalInit::Int {
                                    ty: ssa_ty,
                                    value: val,
                                },
                            );
                        }
                        if let Some(diff) = self.try_eval_const_ptr_diff(e) {
                            let val = mask_to_bits(bits, diff as u128);
                            return (
                                ssa_ty,
                                GlobalInit::Int {
                                    ty: ssa_ty,
                                    value: val,
                                },
                            );
                        }
                        if bits == u16::from(self.config.target.pointer_width) * 8
                            && let Some((sym, off)) = self.try_resolve_global_sym_offset(e)
                        {
                            return (ssa_ty, Self::symbol_addr_or_offset(sym, off));
                        }
                    }
                    self.emit_global_init_error(
                        "non-constant integer value in global initializer",
                        &e.span,
                    );
                    (ssa_ty, GlobalInit::ZeroInit)
                } else if self.type_cache.is_float(ssa_ty) {
                    if self.type_cache.float_bits(ssa_ty) == Some(80) {
                        if let Some(bits) = self.eval_f80_bits(e) {
                            return (ssa_ty, GlobalInit::Float { ty: ssa_ty, bits });
                        }
                    } else if let Some(cv) = self.eval_global_const_for_type(e, c_ty) {
                        let f = cv.as_f64();
                        let bits = if ssa_ty == SsaTypeTable::F32 {
                            u128::from((f as f32).to_bits())
                        } else {
                            u128::from(f.to_bits())
                        };
                        return (ssa_ty, GlobalInit::Float { ty: ssa_ty, bits });
                    }
                    self.emit_global_init_error(
                        "non-constant floating-point value in global initializer",
                        &e.span,
                    );
                    (ssa_ty, GlobalInit::ZeroInit)
                } else {
                    self.emit_global_init_error(
                        "non-constant scalar value in global initializer",
                        &e.span,
                    );
                    (ssa_ty, GlobalInit::ZeroInit)
                }
            }
            (_, Initializer::List(items, _)) => {
                if let Some(first) = items.first() {
                    self.lower_global_init(c_ty, ssa_ty, &first.init)
                } else {
                    (ssa_ty, GlobalInit::ZeroInit)
                }
            }
        }
    }

    fn finalize_global_array_slots(
        &mut self,
        elem: CTypeId,
        elem_ssa: SsaTypeId,
        mut slot_tys: Vec<SsaTypeId>,
        mut slots: Vec<GlobalInit>,
    ) -> Option<(SsaTypeId, GlobalInit)> {
        if elem_ssa == SsaTypeTable::I8
            && slot_tys.iter().all(|&t| t == elem_ssa)
            && slots.iter().all(|s| {
                matches!(s, GlobalInit::ZeroInit)
                    || matches!(s, GlobalInit::Int { ty, .. } if *ty == SsaTypeTable::I8)
            })
        {
            let bytes: Vec<u8> = slots
                .into_iter()
                .map(|s| match s {
                    GlobalInit::Int { value, .. } => (value & 0xff) as u8,
                    _ => 0,
                })
                .collect();
            let ty = self.intern_type(SsaType::Array {
                elem: SsaTypeTable::I8,
                len: bytes.len() as u64,
            });
            return Some((ty, GlobalInit::Bytes(bytes)));
        }
        if slot_tys.iter().all(|&t| t == elem_ssa) {
            let ty = self.intern_type(SsaType::Array {
                elem: elem_ssa,
                len: slots.len() as u64,
            });
            return Some((ty, GlobalInit::Aggregate(slots)));
        }
        let elem_sz = self.c_sizeof(elem);
        let mut non_zero_ty: Option<SsaTypeId> = None;
        let mut uniform_non_zero = true;
        for (&st, si) in slot_tys.iter().zip(slots.iter()) {
            if !matches!(si, GlobalInit::ZeroInit) {
                if let Some(sz) = self.type_cache.size_of(&self.config.target, st)
                    && sz > elem_sz
                {
                    return None;
                }
                match non_zero_ty {
                    None => non_zero_ty = Some(st),
                    Some(prev) if prev != st => {
                        uniform_non_zero = false;
                        break;
                    }
                    Some(_) => {}
                }
            }
        }
        if uniform_non_zero {
            if let Some(eff_ty) = non_zero_ty {
                if self.type_cache.size_of(&self.config.target, eff_ty) == Some(elem_sz) {
                    let ty = self.intern_type(SsaType::Array {
                        elem: eff_ty,
                        len: slots.len() as u64,
                    });
                    return Some((ty, GlobalInit::Aggregate(slots)));
                }
            }
        }
        for (st, si) in slot_tys.iter_mut().zip(slots.iter_mut()) {
            if matches!(si, GlobalInit::ZeroInit) {
                *st = self.intern_type(SsaType::Array {
                    elem: SsaTypeTable::I8,
                    len: elem_sz,
                });
            } else if let Some(sz) = self.type_cache.size_of(&self.config.target, *st) {
                if sz > elem_sz {
                    return None;
                }
                if sz < elem_sz {
                    let pad_ty = self.intern_type(SsaType::Array {
                        elem: SsaTypeTable::I8,
                        len: elem_sz - sz,
                    });
                    let orig_ty = *st;
                    let orig_init = std::mem::replace(si, GlobalInit::ZeroInit);
                    *st = self.intern_type(SsaType::Struct {
                        name: None,
                        fields: vec![orig_ty, pad_ty],
                        packed: true,
                    });
                    *si = GlobalInit::Aggregate(vec![orig_init, GlobalInit::ZeroInit]);
                }
            }
        }
        let ty = self.intern_type(SsaType::Struct {
            name: None,
            fields: slot_tys,
            packed: true,
        });
        Some((ty, GlobalInit::Aggregate(slots)))
    }

    fn finalize_global_record_slots(
        &mut self,
        rec: &crate::c_v2::types::RecordInfo,
        ssa_ty: SsaTypeId,
        orig_fields: &[SsaTypeId],
        slot_tys: Vec<SsaTypeId>,
        slot_inits: Vec<GlobalInit>,
    ) -> Option<(SsaTypeId, GlobalInit)> {
        if slot_tys == orig_fields {
            return Some((ssa_ty, GlobalInit::Aggregate(slot_inits)));
        }
        let total_sz = rec.size as usize;
        let mut packed_fields = Vec::new();
        let mut packed_inits = Vec::new();
        let mut cur_off = 0usize;
        for (pos, (ft, fi)) in slot_tys.into_iter().zip(slot_inits).enumerate() {
            let foff = rec.fields[pos].byte_offset as usize;
            if foff < cur_off {
                return None;
            }
            if foff > cur_off {
                let pad_ty = self.intern_type(SsaType::Array {
                    elem: SsaTypeTable::I8,
                    len: (foff - cur_off) as u64,
                });
                packed_fields.push(pad_ty);
                packed_inits.push(GlobalInit::ZeroInit);
                cur_off = foff;
            }
            let expected_sz = self.c_sizeof(rec.fields[pos].ty);
            let is_fam = pos + 1 == rec.fields.len()
                && matches!(
                    self.checked.types.get(rec.fields[pos].ty).kind,
                    CTypeKind::Array {
                        len: None | Some(0),
                        ..
                    }
                );
            if !is_fam && foff.saturating_add(expected_sz as usize) > total_sz {
                return None;
            }
            let lowered_sz = self.type_cache.size_of(&self.config.target, ft);
            if !is_fam
                && let Some(lsz) = lowered_sz
                && lsz > expected_sz
            {
                return None;
            }
            if matches!(fi, GlobalInit::ZeroInit) {
                let zsz = if is_fam {
                    lowered_sz.unwrap_or(expected_sz)
                } else {
                    expected_sz
                };
                if zsz > 0 {
                    let zero_ty = self.intern_type(SsaType::Array {
                        elem: SsaTypeTable::I8,
                        len: zsz,
                    });
                    packed_fields.push(zero_ty);
                    packed_inits.push(GlobalInit::ZeroInit);
                    cur_off += zsz as usize;
                }
            } else {
                let actual_sz = lowered_sz.unwrap_or(expected_sz);
                packed_fields.push(ft);
                packed_inits.push(fi);
                cur_off += actual_sz as usize;
                if actual_sz < expected_sz {
                    let pad_ty = self.intern_type(SsaType::Array {
                        elem: SsaTypeTable::I8,
                        len: expected_sz - actual_sz,
                    });
                    packed_fields.push(pad_ty);
                    packed_inits.push(GlobalInit::ZeroInit);
                    cur_off += (expected_sz - actual_sz) as usize;
                }
            }
        }
        if cur_off < total_sz {
            let pad_ty = self.intern_type(SsaType::Array {
                elem: SsaTypeTable::I8,
                len: (total_sz - cur_off) as u64,
            });
            packed_fields.push(pad_ty);
            packed_inits.push(GlobalInit::ZeroInit);
        }
        let packed_ty = self.intern_type(SsaType::Struct {
            name: None,
            fields: packed_fields,
            packed: true,
        });
        Some((packed_ty, GlobalInit::Aggregate(packed_inits)))
    }

    fn apply_global_designators(
        &mut self,
        slot: &mut GlobalInit,
        c_ty: CTypeId,
        ssa_ty: SsaTypeId,
        desigs: &[Designator],
        init: &Initializer,
    ) -> Result<Option<SsaTypeId>, ()> {
        let Some((first, rest)) = desigs.split_first() else {
            let (eff_ty, gi) = self.lower_global_init(c_ty, ssa_ty, init);
            *slot = gi;
            return Ok(Some(eff_ty));
        };
        match (self.checked.types.get(c_ty).kind.clone(), first) {
            (CTypeKind::Array { elem, len }, Designator::Index(idx_e, _)) => {
                let idx = self
                    .eval_const_expr(idx_e)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as usize;
                let n = len.unwrap_or(idx as u64 + 1) as usize;
                let elem_ssa = self.lower_value_type(elem);
                if !matches!(slot, GlobalInit::Aggregate(_)) {
                    *slot = GlobalInit::Aggregate(vec![GlobalInit::ZeroInit; n]);
                }
                if let GlobalInit::Aggregate(items) = slot {
                    if idx >= items.len() {
                        items.resize(idx + 1, GlobalInit::ZeroInit);
                    }
                    if let Some(t) =
                        self.apply_global_designators(&mut items[idx], elem, elem_ssa, rest, init)?
                    {
                        if t != elem_ssa {
                            return Err(());
                        }
                    }
                }
                Ok(None)
            }
            (CTypeKind::Array { elem, len }, Designator::IndexRange(lo_e, hi_e, _)) => {
                let lo = self
                    .eval_const_expr(lo_e)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as usize;
                let hi = self
                    .eval_const_expr(hi_e)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(lo as u64) as usize;
                let n = len.unwrap_or(hi as u64 + 1) as usize;
                let elem_ssa = self.lower_value_type(elem);
                if !matches!(slot, GlobalInit::Aggregate(_)) {
                    *slot = GlobalInit::Aggregate(vec![GlobalInit::ZeroInit; n]);
                }
                if let GlobalInit::Aggregate(items) = slot {
                    let end = hi.min(items.len().saturating_sub(1));
                    if lo <= end {
                        for item in &mut items[lo..=end] {
                            if let Some(t) =
                                self.apply_global_designators(item, elem, elem_ssa, rest, init)?
                            {
                                if t != elem_ssa {
                                    return Err(());
                                }
                            }
                        }
                    }
                }
                Ok(None)
            }
            (CTypeKind::Record(rid), Designator::Field(fname, _)) => {
                let rec = self.checked.types.record(rid).clone();
                if let Some(SsaType::Struct { fields, .. }) = self.type_cache.get(ssa_ty).cloned() {
                    if fields.len() == rec.fields.len()
                        && rec.kind != RecordKind::Union
                        && !rec.fields.iter().any(|f| f.bit_width.is_some())
                    {
                        if let Some(pos) = rec
                            .fields
                            .iter()
                            .position(|f| f.name.as_deref() == Some(fname.as_str()))
                        {
                            if !matches!(slot, GlobalInit::Aggregate(_)) {
                                let zeros: Vec<GlobalInit> = fields
                                    .iter()
                                    .zip(rec.fields.iter())
                                    .map(|(&fs, f)| self.zero_global_init_for(f.ty, fs))
                                    .collect();
                                *slot = GlobalInit::Aggregate(zeros);
                            }
                            if let GlobalInit::Aggregate(items) = slot {
                                let fc_ty = rec.fields[pos].ty;
                                let fs_ty = fields[pos];
                                if let Some(t) = self.apply_global_designators(
                                    &mut items[pos],
                                    fc_ty,
                                    fs_ty,
                                    rest,
                                    init,
                                )? {
                                    if t != fs_ty {
                                        return Err(());
                                    }
                                }
                            }
                            return Ok(None);
                        }
                    }
                }
                Err(())
            }
            _ => Err(()),
        }
    }

    fn lower_global_init_from_slice(
        &mut self,
        c_ty: CTypeId,
        ssa_ty: SsaTypeId,
        items: &[InitItem],
        idx: &mut usize,
    ) -> (SsaTypeId, GlobalInit) {
        if *idx >= items.len() {
            return (ssa_ty, GlobalInit::ZeroInit);
        }
        let kind = self.checked.types.get(c_ty).kind.clone();
        match kind {
            CTypeKind::Array { elem, len } => {
                if let Some(str_e) = Self::try_unwrap_global_str_init(&items[*idx].init) {
                    let elem_kind = self.checked.types.get(elem).kind.clone();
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
                        let res = self.lower_global_string_init(elem, len, str_e);
                        *idx += 1;
                        return res;
                    }
                }
                let n = len.unwrap_or(0) as usize;
                let elem_ssa = self.lower_value_type(elem);
                let elem_is_agg = matches!(
                    self.checked.types.get(elem).kind,
                    CTypeKind::Array { .. } | CTypeKind::Record(_)
                );
                let start_idx = *idx;
                let mut slots = vec![GlobalInit::ZeroInit; n];
                let mut slot_tys = vec![elem_ssa; n];
                for k in 0..n {
                    if *idx >= items.len() || !items[*idx].designators.is_empty() {
                        break;
                    }
                    let (st, si) = if elem_is_agg
                        && matches!(&items[*idx].init, Initializer::Expr(_))
                        && !Self::is_compound_literal_init(&items[*idx].init)
                    {
                        self.lower_global_init_from_slice(elem, elem_ssa, items, idx)
                    } else {
                        let res = self.lower_global_init(elem, elem_ssa, &items[*idx].init);
                        *idx += 1;
                        res
                    };
                    slot_tys[k] = st;
                    slots[k] = si;
                }
                match self.finalize_global_array_slots(elem, elem_ssa, slot_tys, slots) {
                    Some(res) => res,
                    None => {
                        let total = n.saturating_mul(self.c_sizeof(elem) as usize);
                        let mut buf = vec![0u8; total];
                        let mut relocs: BTreeMap<usize, GlobalInit> = BTreeMap::new();
                        if start_idx < *idx {
                            let list = Initializer::List(
                                items[start_idx..*idx].to_vec(),
                                items[start_idx].span,
                            );
                            self.fill_global_array_bytes(
                                elem,
                                Some(n as u64),
                                0,
                                &list,
                                &mut buf,
                                &mut relocs,
                            );
                        }
                        self.finalize_global_bytes_with_relocs(buf, relocs)
                    }
                }
            }
            CTypeKind::Record(rid) => {
                let rec = self.checked.types.record(rid).clone();
                if let Some(SsaType::Struct { fields, .. }) = self.type_cache.get(ssa_ty).cloned() {
                    if fields.len() == rec.fields.len()
                        && rec.kind != RecordKind::Union
                        && !rec.fields.iter().any(|f| f.bit_width.is_some())
                    {
                        let start_idx = *idx;
                        let mut slots = vec![GlobalInit::ZeroInit; fields.len()];
                        let mut slot_tys = fields.clone();
                        for (pos, f) in rec.fields.iter().enumerate() {
                            if *idx >= items.len() || !items[*idx].designators.is_empty() {
                                break;
                            }
                            let fs_ty = fields[pos];
                            let f_is_agg = matches!(
                                self.checked.types.get(f.ty).kind,
                                CTypeKind::Array { .. } | CTypeKind::Record(_)
                            );
                            let (ft, fi) = if f_is_agg
                                && matches!(&items[*idx].init, Initializer::Expr(_))
                                && !Self::is_compound_literal_init(&items[*idx].init)
                            {
                                self.lower_global_init_from_slice(f.ty, fs_ty, items, idx)
                            } else {
                                let res = self.lower_global_init(f.ty, fs_ty, &items[*idx].init);
                                *idx += 1;
                                res
                            };
                            slot_tys[pos] = ft;
                            slots[pos] = fi;
                        }
                        if let Some(res) = self
                            .finalize_global_record_slots(&rec, ssa_ty, &fields, slot_tys, slots)
                        {
                            return res;
                        }
                        let mut buf = vec![0u8; rec.size as usize];
                        let mut relocs: BTreeMap<usize, GlobalInit> = BTreeMap::new();
                        self.fill_global_record_bytes(
                            rid,
                            0,
                            &items[start_idx..*idx],
                            &mut buf,
                            &mut relocs,
                        );
                        return self.finalize_global_bytes_with_relocs(buf, relocs);
                    }
                }
                if matches!(&items[*idx].init, Initializer::Expr(_))
                    && !Self::is_compound_literal_init(&items[*idx].init)
                {
                    let mut buf = vec![0u8; rec.size as usize];
                    let mut relocs: BTreeMap<usize, GlobalInit> = BTreeMap::new();
                    self.fill_global_bytes_from_slice(c_ty, 0, items, idx, &mut buf, &mut relocs);
                    return self.finalize_global_bytes_with_relocs(buf, relocs);
                }
                let res = self.lower_global_init(c_ty, ssa_ty, &items[*idx].init);
                *idx += 1;
                res
            }
            _ => {
                let res = self.lower_global_init(c_ty, ssa_ty, &items[*idx].init);
                *idx += 1;
                res
            }
        }
    }

    fn fill_global_designator_bytes(
        &mut self,
        c_ty: CTypeId,
        off: usize,
        desigs: &[Designator],
        init: &Initializer,
        buf: &mut Vec<u8>,
        relocs: &mut BTreeMap<usize, GlobalInit>,
    ) {
        let Some((first, rest)) = desigs.split_first() else {
            self.fill_global_value_bytes(c_ty, off, init, buf, relocs);
            return;
        };
        match (self.checked.types.get(c_ty).kind.clone(), first) {
            (CTypeKind::Record(rid), Designator::Field(fname, _)) => {
                let rec = self.checked.types.record(rid).clone();
                let found = rec
                    .fields
                    .iter()
                    .find(|f| f.name.as_deref() == Some(fname.as_str()))
                    .cloned()
                    .or_else(|| {
                        self.checked.types.lookup_field(rid, fname).map(|fl| {
                            crate::c_v2::types::FieldInfo {
                                name: None,
                                ty: fl.ty,
                                byte_offset: fl.byte_offset,
                                bit_offset: fl.bit_offset,
                                bit_width: fl.bit_width,
                                storage_unit_bytes: fl.storage_unit_bytes,
                            }
                        })
                    });
                if let Some(f) = found {
                    let foff = off + f.byte_offset as usize;
                    if rest.is_empty() {
                        self.fill_global_field_bytes(&f, foff, init, buf, relocs);
                    } else {
                        self.fill_global_designator_bytes(f.ty, foff, rest, init, buf, relocs);
                    }
                }
            }
            (CTypeKind::Array { elem, len }, Designator::Index(idx_e, _)) => {
                let elem_sz = self.c_sizeof(elem) as usize;
                let idx = self
                    .eval_const_expr(idx_e)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as usize;
                let is_fam = len.is_none() || len == Some(0);
                if elem_sz > 0 && (is_fam || len.is_none_or(|l| (idx as u64) < l)) {
                    let eoff = off + idx.saturating_mul(elem_sz);
                    let needed = eoff.saturating_add(elem_sz);
                    if is_fam
                        && needed > buf.len()
                        && !self.try_resize_global_buf(buf, needed, &idx_e.span)
                    {
                        return;
                    }
                    if eoff < buf.len() {
                        self.fill_global_designator_bytes(elem, eoff, rest, init, buf, relocs);
                    }
                }
            }
            (CTypeKind::Array { elem, len }, Designator::IndexRange(lo_e, hi_e, _)) => {
                let elem_sz = self.c_sizeof(elem) as usize;
                let lo = self
                    .eval_const_expr(lo_e)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as usize;
                let hi = self
                    .eval_const_expr(hi_e)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(lo as u64) as usize;
                let is_fam = len.is_none() || len == Some(0);
                let max_k = match len {
                    Some(l) if l > 0 => l as usize,
                    _ => hi.saturating_add(1),
                };
                if elem_sz > 0 {
                    for k in lo..=hi.min(max_k.saturating_sub(1)) {
                        let eoff = off + k.saturating_mul(elem_sz);
                        let needed = eoff.saturating_add(elem_sz);
                        if is_fam
                            && needed > buf.len()
                            && !self.try_resize_global_buf(buf, needed, &hi_e.span)
                        {
                            break;
                        }
                        if eoff >= buf.len() {
                            break;
                        }
                        self.fill_global_designator_bytes(elem, eoff, rest, init, buf, relocs);
                    }
                }
            }
            _ => self.fill_global_value_bytes(c_ty, off, init, buf, relocs),
        }
    }

    fn fill_global_field_bytes(
        &mut self,
        f: &crate::c_v2::types::FieldInfo,
        off: usize,
        init: &Initializer,
        buf: &mut Vec<u8>,
        relocs: &mut BTreeMap<usize, GlobalInit>,
    ) {
        let big_endian = self.config.target.endianness == "big";
        let ptr_w = usize::from(self.config.target.pointer_width).max(4);
        if let Some(bw) = f.bit_width {
            let mut cur = init;
            while let Initializer::List(items, _) = cur {
                match items.as_slice() {
                    [] => return,
                    [only] if only.designators.is_empty() => cur = &only.init,
                    _ => {
                        self.emit_global_init_error(
                            "invalid brace-enclosed bitfield global initializer",
                            &items[0].span,
                        );
                        return;
                    }
                }
            }
            if let Initializer::Expr(e) = cur {
                if let Some(cv) = self.eval_global_const_for_type(e, f.ty) {
                    let raw = if matches!(self.checked.types.get(f.ty).kind, CTypeKind::Bool) {
                        u128::from(cv.is_nonzero())
                    } else {
                        match cv {
                            ConstVal::Int(i) => i as u128,
                            ConstVal::UInt(u) => u,
                            ConstVal::Float(v) => {
                                if !v.is_finite() {
                                    self.emit_global_init_error(
                                        "non-finite floating-point bitfield global initializer",
                                        &e.span,
                                    );
                                    return;
                                }
                                let t = v.trunc();
                                let bits = self.checked.types.int_bit_width(f.ty).clamp(1, 128);
                                let signed = self.c_is_signed(f.ty);
                                let in_range = if signed {
                                    let bound = 2.0_f64.powi(bits as i32 - 1);
                                    t >= -bound && t < bound
                                } else {
                                    let bound = 2.0_f64.powi(bits as i32);
                                    t >= 0.0 && t < bound
                                };
                                if !in_range {
                                    self.emit_global_init_error(
                                        "floating-point bitfield global initializer is out of range of target type",
                                        &e.span,
                                    );
                                    return;
                                }
                                if signed {
                                    (t as i128) as u128
                                } else {
                                    t as u128
                                }
                            }
                        }
                    };
                    let bit_off = f.bit_offset.unwrap_or(0) as usize;
                    let byte_start = off + bit_off / 8;
                    let byte_end = off + (bit_off + bw as usize).div_ceil(8);
                    relocs.retain(|&roff, _| roff + ptr_w <= byte_start || byte_end <= roff);
                    write_bitfield_const(buf, off, f.bit_offset.unwrap_or(0), bw, raw, big_endian);
                } else {
                    self.emit_global_init_error(
                        "non-constant bitfield global initializer",
                        &e.span,
                    );
                }
            }
        } else {
            self.fill_global_value_bytes(f.ty, off, init, buf, relocs);
        }
    }

    fn fill_global_value_bytes(
        &mut self,
        c_ty: CTypeId,
        off: usize,
        init: &Initializer,
        buf: &mut Vec<u8>,
        relocs: &mut BTreeMap<usize, GlobalInit>,
    ) {
        let big_endian = self.config.target.endianness == "big";
        let ptr_w = usize::from(self.config.target.pointer_width).max(4);
        let kind = self.checked.types.get(c_ty).kind.clone();
        if matches!(kind, CTypeKind::Record(_) | CTypeKind::Array { .. })
            && let Initializer::Expr(e) = init
            && let ExprKind::CompoundLiteral(_, inner_init) = &unwrap_paren(e).kind
        {
            return self.fill_global_value_bytes(c_ty, off, inner_init, buf, relocs);
        }
        match (kind, init) {
            (CTypeKind::Ptr(_), Initializer::Expr(e)) => {
                let gi = self.lower_global_ptr_init(e);
                // Clear overlapping relocs (e.g. union overwriting another pointer).
                relocs.retain(|&roff, _| roff + ptr_w <= off || off + ptr_w <= roff);
                if matches!(
                    gi,
                    GlobalInit::SymbolAddr(_) | GlobalInit::SymbolOffset { .. }
                ) {
                    relocs.insert(off, gi);
                } else if let GlobalInit::Int { value, .. } = gi {
                    let mask = if ptr_w >= 16 {
                        u128::MAX
                    } else {
                        (1u128 << (ptr_w * 8)) - 1
                    };
                    let v = value & mask;
                    if off < buf.len() {
                        let n = ptr_w.min(buf.len() - off);
                        let bytes = if big_endian {
                            v.to_be_bytes()
                        } else {
                            v.to_le_bytes()
                        };
                        if big_endian {
                            buf[off..off + n].copy_from_slice(&bytes[16 - n..]);
                        } else {
                            buf[off..off + n].copy_from_slice(&bytes[..n]);
                        }
                    }
                } else if let Some(cv) = self.eval_const_expr(e) {
                    write_scalar_const_bytes(
                        buf,
                        off,
                        ptr_w,
                        c_ty,
                        cv,
                        &self.checked.types,
                        big_endian,
                    );
                }
            }
            (CTypeKind::Record(sub_rid), Initializer::List(sub_items, _)) => {
                self.fill_global_record_bytes(sub_rid, off, sub_items, buf, relocs);
            }
            (CTypeKind::Array { elem, len }, sub_init) => {
                self.fill_global_array_bytes(elem, len, off, sub_init, buf, relocs);
            }
            (CTypeKind::LongDouble, Initializer::Expr(e)) if self.uses_f80() => {
                let sz = self.c_sizeof(c_ty) as usize;
                let end = (off + sz).min(buf.len());
                relocs.retain(|&roff, _| roff + ptr_w <= off || end <= roff);
                if off < end {
                    buf[off..end].fill(0);
                }
                if let Some(bits) = self.eval_f80_bits(e) {
                    let copy = sz.min(10).min(end.saturating_sub(off));
                    if copy > 0 {
                        let le = bits.to_le_bytes();
                        if big_endian {
                            for i in 0..copy {
                                buf[off + i] = le[9 - i];
                            }
                        } else {
                            buf[off..off + copy].copy_from_slice(&le[..copy]);
                        }
                    }
                } else {
                    self.emit_global_init_error(
                        "non-constant long double value in global initializer",
                        &e.span,
                    );
                }
            }
            (_, Initializer::Expr(e)) => {
                if let Some(cv) = self.eval_global_const_for_type(e, c_ty) {
                    let sz = self.c_sizeof(c_ty) as usize;
                    relocs.retain(|&roff, _| roff + ptr_w <= off || off + sz <= roff);
                    write_scalar_const_bytes(
                        buf,
                        off,
                        sz,
                        c_ty,
                        cv,
                        &self.checked.types,
                        big_endian,
                    );
                } else if self.checked.types.is_int(c_ty)
                    && let Some(diff) = self.try_eval_const_ptr_diff(e)
                {
                    let sz = self.c_sizeof(c_ty) as usize;
                    let cv = if self.checked.types.is_signed_int(c_ty) {
                        crate::c_v2::sema::ConstVal::Int(diff)
                    } else {
                        crate::c_v2::sema::ConstVal::UInt(diff as u128)
                    };
                    relocs.retain(|&roff, _| roff + ptr_w <= off || off + sz <= roff);
                    write_scalar_const_bytes(
                        buf,
                        off,
                        sz,
                        c_ty,
                        cv,
                        &self.checked.types,
                        big_endian,
                    );
                } else if self.checked.types.is_int(c_ty)
                    && self.c_sizeof(c_ty) as usize == ptr_w
                    && let Some((sym, sym_off)) = self.try_resolve_global_sym_offset(e)
                {
                    relocs.retain(|&roff, _| roff + ptr_w <= off || off + ptr_w <= roff);
                    relocs.insert(off, Self::symbol_addr_or_offset(sym, sym_off));
                } else {
                    self.emit_global_init_error(
                        "non-constant scalar value in global initializer",
                        &e.span,
                    );
                }
            }
            _ => {}
        }
    }

    fn fill_global_bytes_from_slice(
        &mut self,
        c_ty: CTypeId,
        base_off: usize,
        items: &[InitItem],
        idx: &mut usize,
        buf: &mut Vec<u8>,
        relocs: &mut BTreeMap<usize, GlobalInit>,
    ) {
        if *idx >= items.len() {
            return;
        }
        let kind = self.checked.types.get(c_ty).kind.clone();
        match kind {
            CTypeKind::Array { elem, len } => {
                let elem_kind = self.checked.types.get(elem).kind.clone();
                if matches!(
                    elem_kind,
                    CTypeKind::Char
                        | CTypeKind::SChar
                        | CTypeKind::UChar
                        | CTypeKind::Short
                        | CTypeKind::UShort
                        | CTypeKind::Int
                        | CTypeKind::UInt
                ) && Self::try_unwrap_global_str_init(&items[*idx].init).is_some()
                {
                    self.fill_global_array_bytes(
                        elem,
                        len,
                        base_off,
                        &items[*idx].init,
                        buf,
                        relocs,
                    );
                    *idx += 1;
                    return;
                }
                let elem_sz = self.c_sizeof(elem) as usize;
                let n = len.unwrap_or(0) as usize;
                let elem_is_agg = matches!(
                    self.checked.types.get(elem).kind,
                    CTypeKind::Array { .. } | CTypeKind::Record(_)
                );
                for k in 0..n {
                    if *idx >= items.len() || !items[*idx].designators.is_empty() {
                        break;
                    }
                    let off = base_off + k.saturating_mul(elem_sz);
                    if elem_is_agg
                        && matches!(&items[*idx].init, Initializer::Expr(_))
                        && !Self::is_compound_literal_init(&items[*idx].init)
                    {
                        self.fill_global_bytes_from_slice(elem, off, items, idx, buf, relocs);
                    } else {
                        self.fill_global_value_bytes(elem, off, &items[*idx].init, buf, relocs);
                        *idx += 1;
                    }
                }
            }
            CTypeKind::Record(rid) => {
                let rec = self.checked.types.record(rid).clone();
                for f in &rec.fields {
                    if *idx >= items.len() || !items[*idx].designators.is_empty() {
                        break;
                    }
                    if rec.kind == RecordKind::Union && *idx > 0 && f.byte_offset != 0 {
                        break;
                    }
                    let off = base_off + f.byte_offset as usize;
                    let f_is_agg = matches!(
                        self.checked.types.get(f.ty).kind,
                        CTypeKind::Array { .. } | CTypeKind::Record(_)
                    );
                    if f_is_agg
                        && matches!(&items[*idx].init, Initializer::Expr(_))
                        && !Self::is_compound_literal_init(&items[*idx].init)
                    {
                        self.fill_global_bytes_from_slice(f.ty, off, items, idx, buf, relocs);
                    } else {
                        self.fill_global_field_bytes(f, off, &items[*idx].init, buf, relocs);
                        *idx += 1;
                    }
                    if rec.kind == RecordKind::Union {
                        break;
                    }
                }
            }
            _ => {
                self.fill_global_value_bytes(c_ty, base_off, &items[*idx].init, buf, relocs);
                *idx += 1;
            }
        }
    }

    fn fill_global_record_bytes(
        &mut self,
        rid: RecordId,
        base_off: usize,
        items: &[InitItem],
        buf: &mut Vec<u8>,
        relocs: &mut BTreeMap<usize, GlobalInit>,
    ) {
        let rec = self.checked.types.record(rid).clone();
        let mut cursor = 0usize;
        let mut i = 0usize;
        while i < items.len() {
            let item = &items[i];
            if let Some(Designator::Field(fname, _)) = item.designators.first() {
                if let Some(pos) = rec
                    .fields
                    .iter()
                    .position(|f| f.name.as_deref() == Some(fname.as_str()))
                {
                    cursor = pos;
                } else if let Some(fl) = self.checked.types.lookup_field(rid, fname) {
                    let off = base_off + fl.byte_offset as usize;
                    if item.designators.len() > 1 {
                        self.fill_global_designator_bytes(
                            fl.ty,
                            off,
                            &item.designators[1..],
                            &item.init,
                            buf,
                            relocs,
                        );
                    } else {
                        let fi = crate::c_v2::types::FieldInfo {
                            name: None,
                            ty: fl.ty,
                            byte_offset: fl.byte_offset,
                            bit_offset: fl.bit_offset,
                            bit_width: fl.bit_width,
                            storage_unit_bytes: fl.storage_unit_bytes,
                        };
                        self.fill_global_field_bytes(&fi, off, &item.init, buf, relocs);
                    }
                    if let Some(&first_idx) = fl.path.first() {
                        cursor = first_idx + 1;
                    }
                    i += 1;
                    continue;
                }
            }
            if let Some(f) = rec.fields.get(cursor) {
                let off = base_off + f.byte_offset as usize;
                let f_is_agg = matches!(
                    self.checked.types.get(f.ty).kind,
                    CTypeKind::Array { .. } | CTypeKind::Record(_)
                );
                if item.designators.len() > 1 {
                    self.fill_global_designator_bytes(
                        f.ty,
                        off,
                        &item.designators[1..],
                        &item.init,
                        buf,
                        relocs,
                    );
                    i += 1;
                } else if item.designators.is_empty()
                    && f_is_agg
                    && matches!(&item.init, Initializer::Expr(_))
                    && !Self::is_compound_literal_init(&item.init)
                {
                    self.fill_global_bytes_from_slice(f.ty, off, items, &mut i, buf, relocs);
                } else {
                    self.fill_global_field_bytes(f, off, &item.init, buf, relocs);
                    i += 1;
                }
            } else {
                i += 1;
            }
            cursor += 1;
        }
    }

    fn fill_global_array_bytes(
        &mut self,
        elem: CTypeId,
        len: Option<u64>,
        base_off: usize,
        init: &Initializer,
        buf: &mut Vec<u8>,
        relocs: &mut BTreeMap<usize, GlobalInit>,
    ) {
        let big_endian = self.config.target.endianness == "big";
        let ptr_w = usize::from(self.config.target.pointer_width).max(4);
        let elem_sz = self.c_sizeof(elem) as usize;
        if elem_sz == 0 {
            return;
        }
        let is_fam = len.is_none() || len == Some(0);
        let elem_kind = self.checked.types.get(elem).kind.clone();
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
            if let Some(str_e) = Self::try_unwrap_global_str_init(init) {
                if let ExprKind::Str(parts) = &str_e.kind {
                    let (bytes, prefix) = concat_string_lits(parts);
                    let encoded =
                        encode_c_string_bytes(&bytes, prefix, &self.checked.types, big_endian);
                    if is_fam {
                        let needed = base_off.saturating_add(encoded.len());
                        if needed > buf.len()
                            && !self.try_resize_global_buf(buf, needed, &str_e.span)
                        {
                            return;
                        }
                    }
                    let max_bytes = match len {
                        Some(l) if l > 0 => (l as usize).saturating_mul(elem_sz),
                        _ => buf.len().saturating_sub(base_off),
                    };
                    let end = (base_off + max_bytes).min(buf.len());
                    relocs.retain(|&roff, _| roff + ptr_w <= base_off || end <= roff);
                    let copy_len = encoded.len().min(end.saturating_sub(base_off));
                    buf[base_off..base_off + copy_len].copy_from_slice(&encoded[..copy_len]);
                    return;
                }
            }
        }
        let Initializer::List(items, list_span) = init else {
            return;
        };
        let n = match len {
            Some(l) if l > 0 => l as usize,
            _ => self.compute_global_array_len(items, elem),
        };
        if is_fam {
            let needed = base_off.saturating_add(n.saturating_mul(elem_sz));
            if needed > buf.len() && !self.try_resize_global_buf(buf, needed, list_span) {
                return;
            }
        }
        let elem_is_agg = matches!(
            self.checked.types.get(elem).kind,
            CTypeKind::Array { .. } | CTypeKind::Record(_)
        );
        let mut cursor = 0usize;
        let mut i = 0usize;
        while i < items.len() {
            let item = &items[i];
            let (start, end) = if !item.designators.is_empty() {
                self.eval_array_designator_range(item, cursor, n)
            } else {
                (cursor, cursor)
            };
            let end_excl = end.saturating_add(1).min(n);
            if item.designators.is_empty()
                && elem_is_agg
                && matches!(&item.init, Initializer::Expr(_))
                && !Self::is_compound_literal_init(&item.init)
            {
                if cursor < n {
                    let off = base_off + cursor * elem_sz;
                    if off < buf.len() {
                        self.fill_global_bytes_from_slice(elem, off, items, &mut i, buf, relocs);
                    } else {
                        i += 1;
                    }
                } else {
                    i += 1;
                }
                cursor = cursor.saturating_add(1);
                continue;
            }
            for k in start..end_excl {
                let off = base_off + k * elem_sz;
                if off >= buf.len() {
                    break;
                }
                if item.designators.len() > 1 {
                    self.fill_global_designator_bytes(
                        elem,
                        off,
                        &item.designators[1..],
                        &item.init,
                        buf,
                        relocs,
                    );
                } else {
                    self.fill_global_value_bytes(elem, off, &item.init, buf, relocs);
                }
            }
            cursor = end.saturating_add(1);
            i += 1;
        }
    }

    fn finalize_global_bytes_with_relocs(
        &mut self,
        buf: Vec<u8>,
        relocs: BTreeMap<usize, GlobalInit>,
    ) -> (SsaTypeId, GlobalInit) {
        if relocs.is_empty() {
            let ty = self.intern_type(SsaType::Array {
                elem: SsaTypeTable::I8,
                len: buf.len() as u64,
            });
            return (ty, GlobalInit::Bytes(buf));
        }
        let ptr_w = usize::from(self.config.target.pointer_width).max(4);
        let mut fields = Vec::new();
        let mut inits = Vec::new();
        let mut pos = 0usize;
        for (roff, rinit) in relocs {
            if roff < pos || roff + ptr_w > buf.len() {
                continue;
            }
            if roff > pos {
                let slice = buf[pos..roff].to_vec();
                let gap_ty = self.intern_type(SsaType::Array {
                    elem: SsaTypeTable::I8,
                    len: slice.len() as u64,
                });
                fields.push(gap_ty);
                inits.push(GlobalInit::Bytes(slice));
            }
            fields.push(SsaTypeTable::PTR);
            inits.push(rinit);
            pos = roff + ptr_w;
        }
        if pos < buf.len() {
            let tail = buf[pos..].to_vec();
            let tail_ty = self.intern_type(SsaType::Array {
                elem: SsaTypeTable::I8,
                len: tail.len() as u64,
            });
            fields.push(tail_ty);
            inits.push(GlobalInit::Bytes(tail));
        }
        let ty = self.intern_type(SsaType::Struct {
            name: None,
            fields,
            packed: true,
        });
        (ty, GlobalInit::Aggregate(inits))
    }

    fn symbol_addr_or_offset(sym: SymbolRef, offset: i64) -> GlobalInit {
        if offset == 0 {
            GlobalInit::SymbolAddr(sym)
        } else {
            GlobalInit::SymbolOffset { sym, offset }
        }
    }

    fn emit_global_init_error(&mut self, msg: impl Into<String>, span: &CSpan) {
        self.diagnostics.push_boxed(type_error(
            "E-C-INIT",
            msg,
            self.unit.files.to_source_span(*span),
            "use a constant address expression with a statically computable byte offset",
        ));
    }

    fn try_resize_global_buf(&mut self, buf: &mut Vec<u8>, needed: usize, span: &CSpan) -> bool {
        const MAX_GLOBAL_FAM_INIT_BYTES: usize = 64 * 1024 * 1024;
        if needed > MAX_GLOBAL_FAM_INIT_BYTES {
            self.emit_global_init_error(
                format!(
                    "global flexible-array initializer exceeds {MAX_GLOBAL_FAM_INIT_BYTES}-byte limit ({needed} bytes)"
                ),
                span,
            );
            return false;
        }
        if needed > buf.len() {
            buf.resize(needed, 0);
        }
        true
    }

    fn intern_compound_literal_global(&mut self, e: &Expr) -> Option<GlobalId> {
        let ExprKind::CompoundLiteral(_tn, init) = &e.kind else {
            return None;
        };
        let c_ty = self.checked.expr_type(e.expr_id);
        let ssa_ty = self.lower_value_type(c_ty);
        let align = self.c_alignof(c_ty);
        let is_const = self.checked.types.get(c_ty).is_const;
        let (eff_ty, ginit) = self.lower_global_init(c_ty, ssa_ty, init);
        let name = format!(".compound.{}", self.next_static_id);
        self.next_static_id += 1;
        let gid = self.mb.add_global(GlobalData {
            name,
            ty: eff_ty,
            linkage: Linkage::Internal,
            is_const,
            align,
            section: None,
            init: ginit,
            span: Some(self.unit.files.to_source_span(e.span)),
        });
        self.global_types.insert(gid, eff_ty);
        Some(gid)
    }

    fn ptr_or_array_elem_ty(&self, ty: CTypeId) -> Option<(CTypeId, bool)> {
        match self.checked.types.get(ty).kind {
            CTypeKind::Ptr(elem) => Some((elem, false)),
            CTypeKind::Array { elem, .. } => Some((elem, true)),
            _ => None,
        }
    }

    pub(super) fn global_elem_stride(&self, elem_ty: CTypeId) -> u64 {
        if matches!(
            self.checked.types.get(elem_ty).kind,
            CTypeKind::Void | CTypeKind::Func { .. }
        ) {
            1
        } else {
            self.c_sizeof(elem_ty)
        }
    }

    fn checked_offset_add(&mut self, base: i64, delta: i128, span: &CSpan) -> Result<i64, ()> {
        let total = i128::from(base).checked_add(delta);
        if let Some(off) = total.and_then(|v| i64::try_from(v).ok()) {
            Ok(off)
        } else {
            self.emit_global_init_error("global initializer byte offset overflows i64", span);
            Err(())
        }
    }

    fn resolve_global_field_offset(
        &mut self,
        sym: SymbolRef,
        base_off: i64,
        rec_ty: CTypeId,
        field: &str,
        span: &CSpan,
    ) -> Result<(SymbolRef, i64), ()> {
        let Some(rid) = self.c_is_record(rec_ty) else {
            self.emit_global_init_error(
                format!(
                    "cannot resolve member `.{field}` on non-record type in global initializer"
                ),
                span,
            );
            return Err(());
        };
        let Some(found) = self.checked.types.lookup_field(rid, field) else {
            self.emit_global_init_error(
                format!("unknown field `.{field}` in global initializer"),
                span,
            );
            return Err(());
        };
        let off = self.checked_offset_add(base_off, i128::from(found.byte_offset), span)?;
        Ok((sym, off))
    }

    fn resolve_global_addr(&mut self, e: &Expr) -> Result<(SymbolRef, i64), ()> {
        match &e.kind {
            ExprKind::Paren(inner) => self.resolve_global_addr(inner),
            ExprKind::CompoundLiteral(..) => {
                let Some(gid) = self.intern_compound_literal_global(e) else {
                    self.emit_global_init_error(
                        "failed to materialize compound literal in global initializer",
                        &e.span,
                    );
                    return Err(());
                };
                Ok((SymbolRef::Global(gid), 0))
            }
            ExprKind::Ident(_) => {
                if let Some(sym_ref) = self.resolve_expr_sym_ref(e) {
                    Ok((sym_ref, 0))
                } else {
                    self.emit_global_init_error(
                        "unresolved symbol in global address initializer",
                        &e.span,
                    );
                    Err(())
                }
            }
            ExprKind::Member(obj, field) => {
                let (sym, base_off) = self.resolve_global_addr(obj)?;
                let obj_ty = self.checked.expr_type(obj.expr_id);
                self.resolve_global_field_offset(sym, base_off, obj_ty, field, &e.span)
            }
            ExprKind::PtrMember(obj, field) => {
                let (sym, base_off) = self.resolve_global_ptr_offset(obj)?;
                let ptr_ty = self.checked.expr_type(obj.expr_id);
                let Some((elem_ty, _)) = self.ptr_or_array_elem_ty(ptr_ty) else {
                    self.emit_global_init_error(
                        format!("cannot resolve `->{field}` on non-pointer in global initializer"),
                        &e.span,
                    );
                    return Err(());
                };
                self.resolve_global_field_offset(sym, base_off, elem_ty, field, &e.span)
            }
            ExprKind::Index(obj, idx) => {
                let obj_ty = self.checked.expr_type(obj.expr_id);
                let idx_ty = self.checked.expr_type(idx.expr_id);
                let (base_expr, idx_expr, elem_ty, is_array) =
                    if let Some((elem, is_arr)) = self.ptr_or_array_elem_ty(obj_ty) {
                        (obj.as_ref(), idx.as_ref(), elem, is_arr)
                    } else if let Some((elem, is_arr)) = self.ptr_or_array_elem_ty(idx_ty) {
                        (idx.as_ref(), obj.as_ref(), elem, is_arr)
                    } else {
                        self.emit_global_init_error(
                            "subscript base is neither array nor pointer in global initializer",
                            &e.span,
                        );
                        return Err(());
                    };
                let (sym, base_off) = if is_array {
                    self.resolve_global_addr(base_expr)?
                } else {
                    self.resolve_global_ptr_offset(base_expr)?
                };
                let Some(idx_val) = self.eval_const_expr(idx_expr).and_then(|v| v.as_i128()) else {
                    self.emit_global_init_error(
                        "non-constant subscript index in global initializer",
                        &idx_expr.span,
                    );
                    return Err(());
                };
                let stride = self.global_elem_stride(elem_ty);
                if stride == 0 {
                    self.emit_global_init_error(
                        "cannot compute element stride for subscript in global initializer",
                        &e.span,
                    );
                    return Err(());
                }
                let Some(delta) = idx_val.checked_mul(i128::from(stride)) else {
                    self.emit_global_init_error(
                        "subscript byte offset overflows in global initializer",
                        &e.span,
                    );
                    return Err(());
                };
                let off = self.checked_offset_add(base_off, delta, &e.span)?;
                Ok((sym, off))
            }
            ExprKind::Unary(UnaryOp::Deref, ptr) => self.resolve_global_ptr_offset(ptr),
            _ => {
                self.emit_global_init_error(
                    "cannot statically compute address offset in global initializer",
                    &e.span,
                );
                Err(())
            }
        }
    }

    fn try_resolve_global_addr(&mut self, e: &Expr) -> Option<(SymbolRef, i64)> {
        match &e.kind {
            ExprKind::Paren(inner) => self.try_resolve_global_addr(inner),
            ExprKind::Ident(_) => self.resolve_expr_sym_ref(e).map(|sym| (sym, 0)),
            ExprKind::Member(obj, field) => {
                let (sym, base_off) = self.try_resolve_global_addr(obj)?;
                let rid = self.c_is_record(self.checked.expr_type(obj.expr_id))?;
                let found = self.checked.types.lookup_field(rid, field)?;
                let off = i128::from(base_off)
                    .checked_add(i128::from(found.byte_offset))
                    .and_then(|v| i64::try_from(v).ok())?;
                Some((sym, off))
            }
            ExprKind::PtrMember(obj, field) => {
                let (sym, base_off) = self.try_resolve_global_sym_offset(obj)?;
                let (elem_ty, _) =
                    self.ptr_or_array_elem_ty(self.checked.expr_type(obj.expr_id))?;
                let rid = self.c_is_record(elem_ty)?;
                let found = self.checked.types.lookup_field(rid, field)?;
                let off = i128::from(base_off)
                    .checked_add(i128::from(found.byte_offset))
                    .and_then(|v| i64::try_from(v).ok())?;
                Some((sym, off))
            }
            ExprKind::Index(obj, idx) => {
                let obj_ty = self.checked.expr_type(obj.expr_id);
                let idx_ty = self.checked.expr_type(idx.expr_id);
                let (base_expr, idx_expr, elem_ty, is_array) =
                    if let Some((elem, is_arr)) = self.ptr_or_array_elem_ty(obj_ty) {
                        (obj.as_ref(), idx.as_ref(), elem, is_arr)
                    } else if let Some((elem, is_arr)) = self.ptr_or_array_elem_ty(idx_ty) {
                        (idx.as_ref(), obj.as_ref(), elem, is_arr)
                    } else {
                        return None;
                    };
                let (sym, base_off) = if is_array {
                    self.try_resolve_global_addr(base_expr)?
                } else {
                    self.try_resolve_global_sym_offset(base_expr)?
                };
                let idx_val = self.eval_const_expr(idx_expr).and_then(|v| v.as_i128())?;
                let stride = self.global_elem_stride(elem_ty);
                if stride == 0 {
                    return None;
                }
                let delta = idx_val.checked_mul(i128::from(stride))?;
                let off = i128::from(base_off)
                    .checked_add(delta)
                    .and_then(|v| i64::try_from(v).ok())?;
                Some((sym, off))
            }
            ExprKind::Unary(UnaryOp::Deref, ptr) => self.try_resolve_global_sym_offset(ptr),
            _ => None,
        }
    }

    fn apply_const_addr_cast(&self, raw: u128, dst_c_ty: CTypeId) -> Option<u128> {
        match self.checked.types.get(dst_c_ty).kind {
            CTypeKind::Bool => Some(u128::from(raw != 0)),
            CTypeKind::Ptr(_) => {
                let ptr_bits = (u32::from(self.config.target.pointer_width) * 8).clamp(1, 128);
                let mask = if ptr_bits >= 128 {
                    u128::MAX
                } else {
                    (1u128 << ptr_bits) - 1
                };
                Some(raw & mask)
            }
            _ if self.checked.types.is_int(dst_c_ty) => {
                let bits = self.checked.types.int_bit_width(dst_c_ty);
                if bits == 0 {
                    return None;
                }
                if bits >= 128 {
                    return Some(raw);
                }
                let mask = (1u128 << bits) - 1;
                let masked = raw & mask;
                if self.checked.types.is_signed_int(dst_c_ty) {
                    let shift = 128 - bits;
                    Some(((masked << shift) as i128 >> shift) as u128)
                } else {
                    Some(masked)
                }
            }
            _ => None,
        }
    }

    fn is_ptr_preserving_cast(&self, dst_c_ty: CTypeId) -> bool {
        matches!(self.checked.types.get(dst_c_ty).kind, CTypeKind::Ptr(_))
            || (self.checked.types.is_int(dst_c_ty)
                && !matches!(self.checked.types.get(dst_c_ty).kind, CTypeKind::Bool)
                && self.c_sizeof(dst_c_ty) == u64::from(self.config.target.pointer_width)
                && self.checked.types.int_bit_width(dst_c_ty)
                    == u32::from(self.config.target.pointer_width) * 8)
    }

    fn unwrap_scalar_ptr_compound_literal<'x>(
        &self,
        e: &'x Expr,
    ) -> Option<Result<Option<&'x Expr>, ()>> {
        let ExprKind::CompoundLiteral(_, init) = &e.kind else {
            return None;
        };
        if !matches!(
            self.checked
                .types
                .get(self.checked.expr_type(e.expr_id))
                .kind,
            CTypeKind::Ptr(_)
        ) {
            return None;
        }
        let mut cur = init.as_ref();
        while let Initializer::List(items, _) = cur {
            match items.as_slice() {
                [] => return Some(Ok(None)),
                [only] if only.designators.is_empty() => cur = &only.init,
                _ => return Some(Err(())),
            }
        }
        match cur {
            Initializer::Expr(inner) => Some(Ok(Some(inner))),
            _ => Some(Err(())),
        }
    }

    fn try_resolve_global_sym_offset(&mut self, e: &Expr) -> Option<(SymbolRef, i64)> {
        match &e.kind {
            ExprKind::Paren(inner) => self.try_resolve_global_sym_offset(inner),
            ExprKind::CompoundLiteral(..) => {
                if let Some(Ok(Some(inner))) = self.unwrap_scalar_ptr_compound_literal(e) {
                    return self.try_resolve_global_sym_offset(inner);
                }
                None
            }
            ExprKind::Cast(tn, inner) => {
                let dst_c_ty = self.checked.type_name_type(tn.type_name_id);
                if !self.is_ptr_preserving_cast(dst_c_ty) {
                    return None;
                }
                self.try_resolve_global_sym_offset(inner)
            }
            ExprKind::Str(parts) => {
                let (bytes, prefix) = concat_string_lits(parts);
                let gid = self.intern_string_literal(&bytes, prefix);
                Some((SymbolRef::Global(gid), 0))
            }
            ExprKind::Unary(UnaryOp::AddrOf, inner) => self.try_resolve_global_addr(inner),
            ExprKind::Ident(_) => {
                let ty = self.checked.expr_type(e.expr_id);
                if matches!(
                    self.checked.types.get(ty).kind,
                    CTypeKind::Array { .. } | CTypeKind::Func { .. }
                ) {
                    self.resolve_expr_sym_ref(e).map(|sym| (sym, 0))
                } else {
                    None
                }
            }
            ExprKind::Member(..) | ExprKind::PtrMember(..) | ExprKind::Index(..) => {
                let ty = self.checked.expr_type(e.expr_id);
                if matches!(self.checked.types.get(ty).kind, CTypeKind::Array { .. }) {
                    self.try_resolve_global_addr(e)
                } else {
                    None
                }
            }
            ExprKind::Binary(op @ (BinaryOp::Add | BinaryOp::Sub), lhs, rhs) => {
                let lhs_ty = self.checked.expr_type(lhs.expr_id);
                let rhs_ty = self.checked.expr_type(rhs.expr_id);
                // Case 1 & 2: pointer/array arithmetic scaled by element stride.
                let ptr_case = if let Some((elem, _)) = self.ptr_or_array_elem_ty(lhs_ty) {
                    Some((lhs.as_ref(), rhs.as_ref(), elem, *op == BinaryOp::Sub))
                } else if *op == BinaryOp::Add
                    && let Some((elem, _)) = self.ptr_or_array_elem_ty(rhs_ty)
                {
                    Some((rhs.as_ref(), lhs.as_ref(), elem, false))
                } else {
                    None
                };
                if let Some((ptr_expr, int_expr, elem_ty, is_sub)) = ptr_case {
                    let raw_idx = self.eval_const_expr(int_expr).and_then(|v| v.as_i128())?;
                    let (sym, base_off) = self.try_resolve_global_sym_offset(ptr_expr)?;
                    let signed_idx = if is_sub {
                        raw_idx.checked_neg()?
                    } else {
                        raw_idx
                    };
                    let stride = self.global_elem_stride(elem_ty);
                    if stride == 0 {
                        return None;
                    }
                    let delta = signed_idx.checked_mul(i128::from(stride))?;
                    let off = i128::from(base_off)
                        .checked_add(delta)
                        .and_then(|v| i64::try_from(v).ok())?;
                    return Some((sym, off));
                }
                // Case 3: byte-level integer arithmetic on a cast symbol address (stride = 1).
                if let Some(raw_rhs) = self.eval_const_expr(rhs).and_then(|v| v.as_i128())
                    && let Some((sym, base_off)) = self.try_resolve_global_sym_offset(lhs)
                {
                    let delta = if *op == BinaryOp::Sub {
                        raw_rhs.checked_neg()?
                    } else {
                        raw_rhs
                    };
                    let off = i128::from(base_off)
                        .checked_add(delta)
                        .and_then(|v| i64::try_from(v).ok())?;
                    return Some((sym, off));
                }
                if *op == BinaryOp::Add
                    && let Some(raw_lhs) = self.eval_const_expr(lhs).and_then(|v| v.as_i128())
                    && let Some((sym, base_off)) = self.try_resolve_global_sym_offset(rhs)
                {
                    let off = i128::from(base_off)
                        .checked_add(raw_lhs)
                        .and_then(|v| i64::try_from(v).ok())?;
                    return Some((sym, off));
                }
                None
            }
            _ => None,
        }
    }

    fn resolve_global_ptr_offset(&mut self, e: &Expr) -> Result<(SymbolRef, i64), ()> {
        match &e.kind {
            ExprKind::Paren(inner) => self.resolve_global_ptr_offset(inner),
            ExprKind::Cast(tn, inner) => {
                let dst_c_ty = self.checked.type_name_type(tn.type_name_id);
                if !self.is_ptr_preserving_cast(dst_c_ty) {
                    self.emit_global_init_error(
                        "narrowing or non-pointer cast of address constant in global initializer",
                        &e.span,
                    );
                    return Err(());
                }
                self.resolve_global_ptr_offset(inner)
            }
            ExprKind::Str(parts) => {
                let (bytes, prefix) = concat_string_lits(parts);
                let gid = self.intern_string_literal(&bytes, prefix);
                Ok((SymbolRef::Global(gid), 0))
            }
            ExprKind::CompoundLiteral(..) => {
                if let Some(res) = self.unwrap_scalar_ptr_compound_literal(e) {
                    return match res {
                        Ok(Some(inner)) => self.resolve_global_ptr_offset(inner),
                        _ => {
                            self.emit_global_init_error(
                                "invalid scalar pointer compound literal in global initializer",
                                &e.span,
                            );
                            Err(())
                        }
                    };
                }
                let Some(gid) = self.intern_compound_literal_global(e) else {
                    self.emit_global_init_error(
                        "failed to materialize compound literal in global initializer",
                        &e.span,
                    );
                    return Err(());
                };
                Ok((SymbolRef::Global(gid), 0))
            }
            ExprKind::Unary(UnaryOp::AddrOf, inner) => self.resolve_global_addr(inner),
            ExprKind::Ident(_) => {
                let ty = self.checked.expr_type(e.expr_id);
                if !matches!(
                    self.checked.types.get(ty).kind,
                    CTypeKind::Array { .. } | CTypeKind::Func { .. }
                ) {
                    self.emit_global_init_error(
                        "non-constant pointer identifier in global initializer",
                        &e.span,
                    );
                    return Err(());
                }
                if let Some(sym_ref) = self.resolve_expr_sym_ref(e) {
                    Ok((sym_ref, 0))
                } else {
                    self.emit_global_init_error(
                        "unresolved symbol in global pointer initializer",
                        &e.span,
                    );
                    Err(())
                }
            }
            ExprKind::Member(..) | ExprKind::PtrMember(..) | ExprKind::Index(..) => {
                let ty = self.checked.expr_type(e.expr_id);
                if !matches!(self.checked.types.get(ty).kind, CTypeKind::Array { .. }) {
                    self.emit_global_init_error(
                        "non-constant member or subscript pointer in global initializer",
                        &e.span,
                    );
                    return Err(());
                }
                self.resolve_global_addr(e)
            }
            ExprKind::Binary(op @ (BinaryOp::Add | BinaryOp::Sub), lhs, rhs) => {
                let lhs_ty = self.checked.expr_type(lhs.expr_id);
                let rhs_ty = self.checked.expr_type(rhs.expr_id);
                let (ptr_expr, int_expr, elem_ty, is_sub) =
                    if let Some((elem, _)) = self.ptr_or_array_elem_ty(lhs_ty) {
                        (lhs.as_ref(), rhs.as_ref(), elem, *op == BinaryOp::Sub)
                    } else if *op == BinaryOp::Add
                        && let Some((elem, _)) = self.ptr_or_array_elem_ty(rhs_ty)
                    {
                        (rhs.as_ref(), lhs.as_ref(), elem, false)
                    } else {
                        if let Some((sym, off)) = self.try_resolve_global_sym_offset(e) {
                            return Ok((sym, off));
                        }
                        self.emit_global_init_error(
                            "unsupported pointer arithmetic in global initializer",
                            &e.span,
                        );
                        return Err(());
                    };
                let (sym, base_off) = self.resolve_global_ptr_offset(ptr_expr)?;
                let Some(raw_idx) = self.eval_const_expr(int_expr).and_then(|v| v.as_i128()) else {
                    self.emit_global_init_error(
                        "non-constant offset in global pointer initializer",
                        &int_expr.span,
                    );
                    return Err(());
                };
                let signed_idx = if is_sub {
                    raw_idx.checked_neg().ok_or_else(|| {
                        self.emit_global_init_error(
                            "pointer offset negation overflows in global initializer",
                            &e.span,
                        );
                    })?
                } else {
                    raw_idx
                };
                let stride = self.global_elem_stride(elem_ty);
                if stride == 0 {
                    self.emit_global_init_error(
                        "cannot compute element stride in global pointer arithmetic",
                        &e.span,
                    );
                    return Err(());
                }
                let Some(delta) = signed_idx.checked_mul(i128::from(stride)) else {
                    self.emit_global_init_error(
                        "pointer arithmetic byte offset overflows in global initializer",
                        &e.span,
                    );
                    return Err(());
                };
                let off = self.checked_offset_add(base_off, delta, &e.span)?;
                Ok((sym, off))
            }
            _ => {
                self.emit_global_init_error(
                    "cannot statically compute pointer offset in global initializer",
                    &e.span,
                );
                Err(())
            }
        }
    }

    fn const_ptr_global_init(&self, raw: u128) -> GlobalInit {
        let ptr_bits = u32::from(self.config.target.pointer_width) * 8;
        let mask = if ptr_bits >= 128 {
            u128::MAX
        } else {
            (1u128 << ptr_bits) - 1
        };
        let masked = raw & mask;
        if masked == 0 {
            GlobalInit::ZeroInit
        } else {
            GlobalInit::Int {
                ty: SsaTypeTable::PTR,
                value: masked,
            }
        }
    }

    fn try_eval_const_ptr_diff(&mut self, e: &Expr) -> Option<i128> {
        match &e.kind {
            ExprKind::Paren(inner) => self.try_eval_const_ptr_diff(inner),
            ExprKind::Cast(tn, inner) => {
                let dst = self.checked.type_name_type(tn.type_name_id);
                let v = self.try_eval_const_ptr_diff(inner)?;
                self.apply_const_addr_cast(v as u128, dst)
                    .map(|u| u as i128)
            }
            ExprKind::Binary(BinaryOp::Sub, lhs, rhs) => {
                let lhs_ty = self.checked.expr_type(lhs.expr_id);
                let rhs_ty = self.checked.expr_type(rhs.expr_id);
                let ptr_elem = self
                    .ptr_or_array_elem_ty(lhs_ty)
                    .filter(|_| self.ptr_or_array_elem_ty(rhs_ty).is_some());
                let stride = if let Some((elem, _)) = ptr_elem {
                    self.global_elem_stride(elem)
                } else {
                    1
                };
                if stride == 0 {
                    return None;
                }
                if let (Some((sl, ol)), Some((sr, or))) = (
                    self.try_resolve_global_sym_offset(lhs),
                    self.try_resolve_global_sym_offset(rhs),
                ) {
                    if sl == sr {
                        return (i128::from(ol) - i128::from(or)).checked_div(i128::from(stride));
                    }
                    return None;
                }
                if ptr_elem.is_some()
                    && let (Some(al), Some(ar)) = (
                        self.try_eval_const_addr_int(lhs),
                        self.try_eval_const_addr_int(rhs),
                    )
                {
                    let diff = i128::try_from(al)
                        .ok()?
                        .checked_sub(i128::try_from(ar).ok()?)?;
                    return diff.checked_div(i128::from(stride));
                }
                None
            }
            _ => None,
        }
    }

    fn try_eval_const_lvalue_addr_int(&mut self, e: &Expr) -> Option<u128> {
        match &e.kind {
            ExprKind::Paren(inner) => self.try_eval_const_lvalue_addr_int(inner),
            ExprKind::Member(obj, field) => {
                let base = i128::try_from(self.try_eval_const_lvalue_addr_int(obj)?).ok()?;
                let obj_ty = self.checked.expr_type(obj.expr_id);
                let rid = self.c_is_record(obj_ty)?;
                let found = self.checked.types.lookup_field(rid, field)?;
                base.checked_add(i128::from(found.byte_offset))
                    .map(|v| v as u128)
            }
            ExprKind::PtrMember(obj, field) => {
                let base = i128::try_from(self.try_eval_const_addr_int(obj)?).ok()?;
                let ptr_ty = self.checked.expr_type(obj.expr_id);
                let (elem_ty, _) = self.ptr_or_array_elem_ty(ptr_ty)?;
                let rid = self.c_is_record(elem_ty)?;
                let found = self.checked.types.lookup_field(rid, field)?;
                base.checked_add(i128::from(found.byte_offset))
                    .map(|v| v as u128)
            }
            ExprKind::Index(obj, idx) => {
                let obj_ty = self.checked.expr_type(obj.expr_id);
                let idx_ty = self.checked.expr_type(idx.expr_id);
                let (base_expr, idx_expr, elem_ty, is_array) =
                    if let Some((elem, is_arr)) = self.ptr_or_array_elem_ty(obj_ty) {
                        (obj.as_ref(), idx.as_ref(), elem, is_arr)
                    } else if let Some((elem, is_arr)) = self.ptr_or_array_elem_ty(idx_ty) {
                        (idx.as_ref(), obj.as_ref(), elem, is_arr)
                    } else {
                        return None;
                    };
                let base_u = if is_array {
                    self.try_eval_const_lvalue_addr_int(base_expr)?
                } else {
                    self.try_eval_const_addr_int(base_expr)?
                };
                let base = i128::try_from(base_u).ok()?;
                let idx_val = self.eval_const_expr(idx_expr)?.as_i128()?;
                let stride = self.global_elem_stride(elem_ty);
                if stride == 0 {
                    return None;
                }
                let delta = idx_val.checked_mul(i128::from(stride))?;
                base.checked_add(delta).map(|v| v as u128)
            }
            ExprKind::Unary(UnaryOp::Deref, ptr) => self.try_eval_const_addr_int(ptr),
            _ => None,
        }
    }

    fn try_eval_const_addr_int(&mut self, e: &Expr) -> Option<u128> {
        match &e.kind {
            ExprKind::Paren(inner) => self.try_eval_const_addr_int(inner),
            ExprKind::Cast(tn, inner) => {
                let dst = self.checked.type_name_type(tn.type_name_id);
                let raw = self.try_eval_const_addr_int(inner)?;
                self.apply_const_addr_cast(raw, dst)
            }
            ExprKind::Nullptr => Some(0),
            ExprKind::Int(lit) => Some(lit.value),
            ExprKind::Unary(UnaryOp::AddrOf, inner) => self.try_eval_const_lvalue_addr_int(inner),
            ExprKind::Member(..) | ExprKind::PtrMember(..) | ExprKind::Index(..) => {
                let ty = self.checked.expr_type(e.expr_id);
                if matches!(self.checked.types.get(ty).kind, CTypeKind::Array { .. }) {
                    self.try_eval_const_lvalue_addr_int(e)
                } else {
                    None
                }
            }
            ExprKind::Binary(op @ (BinaryOp::Add | BinaryOp::Sub), lhs, rhs) => {
                if let Some(cv) = self.eval_const_expr(e) {
                    return cv.as_u128();
                }
                let lhs_ty = self.checked.expr_type(lhs.expr_id);
                let rhs_ty = self.checked.expr_type(rhs.expr_id);
                let (ptr_e, int_e, elem_ty, is_sub) =
                    if let Some((elem, _)) = self.ptr_or_array_elem_ty(lhs_ty) {
                        (lhs.as_ref(), rhs.as_ref(), elem, *op == BinaryOp::Sub)
                    } else if *op == BinaryOp::Add
                        && let Some((elem, _)) = self.ptr_or_array_elem_ty(rhs_ty)
                    {
                        (rhs.as_ref(), lhs.as_ref(), elem, false)
                    } else {
                        return None;
                    };
                let base = i128::try_from(self.try_eval_const_addr_int(ptr_e)?).ok()?;
                let raw_idx = self.eval_const_expr(int_e)?.as_i128()?;
                let signed_idx = if is_sub {
                    raw_idx.checked_neg()?
                } else {
                    raw_idx
                };
                let stride = self.global_elem_stride(elem_ty);
                if stride == 0 {
                    return None;
                }
                let delta = signed_idx.checked_mul(i128::from(stride))?;
                base.checked_add(delta).map(|v| v as u128)
            }
            _ => self.eval_const_expr(e).and_then(|v| v.as_u128()),
        }
    }

    fn lower_global_ptr_init(&mut self, e: &Expr) -> GlobalInit {
        match &e.kind {
            ExprKind::Paren(inner) => self.lower_global_ptr_init(inner),
            ExprKind::Cast(tn, inner) => {
                if let Some(raw) = self.try_eval_const_addr_int(e) {
                    return self.const_ptr_global_init(raw);
                }
                let dst_c_ty = self.checked.type_name_type(tn.type_name_id);
                if !self.is_ptr_preserving_cast(dst_c_ty) {
                    self.emit_global_init_error(
                        "narrowing or non-pointer cast of address constant in global initializer",
                        &e.span,
                    );
                    return GlobalInit::ZeroInit;
                }
                self.lower_global_ptr_init(inner)
            }
            ExprKind::Nullptr => GlobalInit::ZeroInit,
            ExprKind::Int(lit) => self.const_ptr_global_init(lit.value),
            ExprKind::Str(parts) => {
                let (bytes, prefix) = concat_string_lits(parts);
                let gid = self.intern_string_literal(&bytes, prefix);
                GlobalInit::SymbolAddr(SymbolRef::Global(gid))
            }
            ExprKind::CompoundLiteral(..) => {
                if let Some(res) = self.unwrap_scalar_ptr_compound_literal(e) {
                    return match res {
                        Ok(None) => GlobalInit::ZeroInit,
                        Ok(Some(inner)) => self.lower_global_ptr_init(inner),
                        Err(()) => {
                            self.emit_global_init_error(
                                "invalid scalar pointer compound literal in global initializer",
                                &e.span,
                            );
                            GlobalInit::ZeroInit
                        }
                    };
                }
                match self.intern_compound_literal_global(e) {
                    Some(gid) => GlobalInit::SymbolAddr(SymbolRef::Global(gid)),
                    None => {
                        self.emit_global_init_error(
                            "failed to materialize compound literal in global pointer initializer",
                            &e.span,
                        );
                        GlobalInit::ZeroInit
                    }
                }
            }
            ExprKind::Unary(UnaryOp::AddrOf, inner) => {
                if let Some(addr) = self.try_eval_const_lvalue_addr_int(inner) {
                    return self.const_ptr_global_init(addr);
                }
                match self.resolve_global_addr(inner) {
                    Ok((sym, offset)) => Self::symbol_addr_or_offset(sym, offset),
                    Err(()) => GlobalInit::ZeroInit,
                }
            }
            ExprKind::Ident(_) => {
                let ty = self.checked.expr_type(e.expr_id);
                if matches!(
                    self.checked.types.get(ty).kind,
                    CTypeKind::Array { .. } | CTypeKind::Func { .. }
                ) {
                    if let Some(sym_ref) = self.resolve_expr_sym_ref(e) {
                        return GlobalInit::SymbolAddr(sym_ref);
                    }
                } else if let Some(cv) = self.eval_const_expr(e)
                    && let Some(raw) = cv.as_u128()
                {
                    return self.const_ptr_global_init(raw);
                }
                self.emit_global_init_error(
                    "non-constant identifier in global pointer initializer",
                    &e.span,
                );
                GlobalInit::ZeroInit
            }
            ExprKind::Member(..) | ExprKind::PtrMember(..) | ExprKind::Index(..) => {
                let ty = self.checked.expr_type(e.expr_id);
                if !matches!(self.checked.types.get(ty).kind, CTypeKind::Array { .. }) {
                    self.emit_global_init_error(
                        "non-constant member or subscript pointer in global initializer",
                        &e.span,
                    );
                    return GlobalInit::ZeroInit;
                }
                if let Some(addr) = self.try_eval_const_lvalue_addr_int(e) {
                    return self.const_ptr_global_init(addr);
                }
                match self.resolve_global_addr(e) {
                    Ok((sym, offset)) => Self::symbol_addr_or_offset(sym, offset),
                    Err(()) => GlobalInit::ZeroInit,
                }
            }
            ExprKind::LabelAddr(name) => {
                if let Some(tag) = self
                    .active_label_tags
                    .as_ref()
                    .and_then(|tags| tags.get(name))
                    .copied()
                {
                    return self.const_ptr_global_init(u128::from(tag));
                }
                self.emit_global_init_error("non-constant global pointer initializer", &e.span);
                GlobalInit::ZeroInit
            }
            ExprKind::Binary(BinaryOp::Add | BinaryOp::Sub, _, _) => {
                if let Some(raw) = self.try_eval_const_addr_int(e) {
                    return self.const_ptr_global_init(raw);
                }
                match self.resolve_global_ptr_offset(e) {
                    Ok((sym, offset)) => Self::symbol_addr_or_offset(sym, offset),
                    Err(()) => GlobalInit::ZeroInit,
                }
            }
            _ => {
                if let Some(cv) = self.eval_const_expr(e)
                    && let Some(raw) = cv.as_u128()
                {
                    return self.const_ptr_global_init(raw);
                }
                self.emit_global_init_error("non-constant global pointer initializer", &e.span);
                GlobalInit::ZeroInit
            }
        }
    }

    fn resolve_expr_sym_ref(&mut self, e: &Expr) -> Option<SymbolRef> {
        let inner = unwrap_paren(e);
        if let Some(sid) = self.checked.expr_symbol(inner.expr_id) {
            if let Some(&gid) = self.sym_globals.get(&sid) {
                return Some(SymbolRef::Global(gid));
            }
            if let Some(fid) = self.ensure_func_id_by_sym(sid) {
                return Some(SymbolRef::Func(fid));
            }
        }
        if let ExprKind::Ident(name) = &inner.kind {
            if let Some(&gid) = self.file_globals.get(name) {
                return Some(SymbolRef::Global(gid));
            }
            if let Some(fid) = self.ensure_func_id_by_name(name) {
                return Some(SymbolRef::Func(fid));
            }
        }
        None
    }
}

fn write_bitfield_const(
    buf: &mut [u8],
    byte_off: usize,
    bit_off: u32,
    width: u32,
    val: u128,
    big_endian: bool,
) {
    let w = width.min(128) as usize;
    if w == 0 {
        return;
    }
    let mask = if w >= 128 {
        u128::MAX
    } else {
        (1u128 << w) - 1
    };
    let v = val & mask;
    for i in 0..w {
        let bit_pos = bit_off as usize + i;
        let b_idx = byte_off + bit_pos / 8;
        let b_bit = if big_endian {
            7 - (bit_pos % 8)
        } else {
            bit_pos % 8
        };
        if b_idx >= buf.len() {
            break;
        }
        if (v >> i) & 1 != 0 {
            buf[b_idx] |= 1 << b_bit;
        } else {
            buf[b_idx] &= !(1 << b_bit);
        }
    }
}

fn write_scalar_const_bytes(
    buf: &mut [u8],
    byte_off: usize,
    size: usize,
    c_ty: CTypeId,
    cv: ConstVal,
    types: &CTypeArena,
    big_endian: bool,
) {
    if byte_off >= buf.len() {
        return;
    }
    let avail = buf.len() - byte_off;
    let n = size.min(avail);
    let val_bytes: Vec<u8> = if types.is_float(c_ty) {
        let f = cv.as_f64();
        if n == 4 {
            let b = if big_endian {
                (f as f32).to_be_bytes()
            } else {
                (f as f32).to_le_bytes()
            };
            b.to_vec()
        } else if n >= 10 && matches!(types.get(c_ty).kind, CTypeKind::LongDouble) {
            let bits = crate::c_v2::f64_to_f80_bits(f);
            let mut out = vec![0u8; n];
            let le = bits.to_le_bytes();
            let copy = n.min(10);
            if big_endian {
                let mut rev = [0u8; 10];
                for i in 0..10 {
                    rev[i] = le[9 - i];
                }
                out[..copy].copy_from_slice(&rev[..copy]);
            } else {
                out[..copy].copy_from_slice(&le[..copy]);
            }
            out
        } else {
            let b = if big_endian {
                f.to_be_bytes()
            } else {
                f.to_le_bytes()
            };
            b.to_vec()
        }
    } else {
        let raw = if matches!(types.get(c_ty).kind, CTypeKind::Bool) {
            u128::from(cv.is_nonzero())
        } else {
            cv.as_u128().unwrap_or(0)
        };
        if big_endian {
            let full = raw.to_be_bytes();
            let start = full.len().saturating_sub(n);
            full[start..].to_vec()
        } else {
            raw.to_le_bytes().to_vec()
        }
    };
    let copy_n = n.min(val_bytes.len());
    buf[byte_off..byte_off + copy_n].copy_from_slice(&val_bytes[..copy_n]);
}

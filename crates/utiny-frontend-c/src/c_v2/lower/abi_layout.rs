//! C-to-SSA type lowering, `%__utiny_abi_*` layout flattening, and function signature classification.

use utiny_base::diagnostic::SourceSpan;
use utiny_frontend_kit::diag::type_error;
use utiny_ir::ssa::{
    FieldLayout, ScalarAbiKind, SsaType, SsaTypeTable, TypeId as SsaTypeId, TypeLayout,
};

use crate::c_v2::RecordKind;
use crate::c_v2::lower::ModuleLowerer;
use crate::c_v2::types::{CTypeArena, CTypeKind, RecordId, TypeId as CTypeId};

impl<'a> ModuleLowerer<'a> {
    pub(super) fn lower_type(&mut self, c_ty: CTypeId) -> SsaTypeId {
        let kind = self.checked.types.get(c_ty).kind.clone();
        match kind {
            CTypeKind::Void => SsaTypeTable::VOID,
            CTypeKind::Bool => SsaTypeTable::I8,
            CTypeKind::Char | CTypeKind::SChar | CTypeKind::UChar => SsaTypeTable::I8,
            CTypeKind::Short | CTypeKind::UShort => SsaTypeTable::I16,
            CTypeKind::Int | CTypeKind::UInt => SsaTypeTable::I32,
            CTypeKind::Long | CTypeKind::ULong => {
                if self.config.target.pointer_width >= 8 {
                    SsaTypeTable::I64
                } else {
                    SsaTypeTable::I32
                }
            }
            CTypeKind::LLong | CTypeKind::ULLong => SsaTypeTable::I64,
            CTypeKind::Int128 | CTypeKind::UInt128 => self.intern_type(SsaType::Int { bits: 128 }),
            CTypeKind::BitInt { bits, .. } => self.int_ssa_ty(bits.clamp(1, 128) as u16),
            CTypeKind::Float => SsaTypeTable::F32,
            CTypeKind::Double | CTypeKind::Float128 => SsaTypeTable::F64,
            CTypeKind::LongDouble => {
                if self.uses_f80() {
                    self.intern_type(SsaType::Float(utiny_ir::ssa::FloatKind::F80))
                } else {
                    SsaTypeTable::F64
                }
            }
            CTypeKind::ComplexFloat => self.intern_type(SsaType::Struct {
                name: Some("_Complex.f32".to_owned()),
                fields: vec![SsaTypeTable::F32, SsaTypeTable::F32],
                packed: false,
            }),
            CTypeKind::ComplexDouble => self.intern_type(SsaType::Struct {
                name: Some("_Complex.f64".to_owned()),
                fields: vec![SsaTypeTable::F64, SsaTypeTable::F64],
                packed: false,
            }),
            CTypeKind::ComplexLongDouble => {
                let elem = if self.uses_f80() {
                    self.intern_type(SsaType::Float(utiny_ir::ssa::FloatKind::F80))
                } else {
                    SsaTypeTable::F64
                };
                self.intern_type(SsaType::Struct {
                    name: Some("_Complex.ld".to_owned()),
                    fields: vec![elem, elem],
                    packed: false,
                })
            }
            CTypeKind::VaList => {
                let sz = self.c_sizeof(c_ty).max(1);
                self.intern_type(SsaType::Array {
                    elem: SsaTypeTable::I8,
                    len: sz,
                })
            }
            CTypeKind::OpaqueBuiltin(name) => {
                self.diagnostics.push_boxed(type_error(
                    "E-C-TYPE",
                    format!("cannot lower opaque builtin type `{name}` to native SSA IR"),
                    SourceSpan {
                        file: self
                            .config
                            .source_file
                            .clone()
                            .unwrap_or_else(|| "<builtin>".to_owned()),
                        start: 0,
                        end: 0,
                    },
                    "use AArch64 NEON/SVE builtin types only in typedefs or unused prototypes",
                ));
                SsaTypeTable::VOID
            }
            CTypeKind::Ptr(_) | CTypeKind::Func { .. } => SsaTypeTable::PTR,
            CTypeKind::Array { elem, len } => {
                let elem_ty = self.lower_value_type(elem);
                let n = len.unwrap_or(0);
                self.intern_type(SsaType::Array {
                    elem: elem_ty,
                    len: n,
                })
            }
            CTypeKind::Record(rid) => self.lower_record_type(rid),
            CTypeKind::Enum(eid) => {
                let u = self.checked.types.enum_info(eid).underlying;
                self.lower_type(u)
            }
            CTypeKind::Error => SsaTypeTable::I32,
        }
    }

    /// Lowers a type for a value/storage position (never `Void` or `Func`).
    pub(super) fn lower_value_type(&mut self, c_ty: CTypeId) -> SsaTypeId {
        let t = self.lower_type(c_ty);
        if t == SsaTypeTable::VOID {
            SsaTypeTable::I8
        } else {
            t
        }
    }

    pub(super) fn lower_record_type(&mut self, rid: RecordId) -> SsaTypeId {
        if let Some(&cached) = self.record_ssa_types.get(&rid) {
            return cached;
        }
        // Insert opaque placeholder first to break any unexpected recursion.
        let placeholder = self.intern_type(SsaType::Array {
            elem: SsaTypeTable::I8,
            len: 0,
        });
        self.record_ssa_types.insert(rid, placeholder);

        let rec = self.checked.types.record(rid).clone();
        let res = if !rec.complete || rec.size == 0 {
            self.intern_type(SsaType::Array {
                elem: SsaTypeTable::I8,
                len: rec.size,
            })
        } else if rec.kind == RecordKind::Struct
            && !rec.has_flexible_array
            && rec.min_align == 0
            && rec.fields.iter().all(|f| f.bit_width.is_none())
            && self.can_lower_natural_struct(&rec.fields, rec.size, rec.packed)
        {
            let mut fields = Vec::with_capacity(rec.fields.len());
            for f in &rec.fields {
                fields.push(self.lower_value_type(f.ty));
            }
            let ty = SsaType::Struct {
                name: rec.tag.clone(),
                fields,
                packed: rec.packed,
            };
            self.intern_type(ty)
        } else {
            let mut fields = Vec::new();
            if rec.size <= 32 && !self.flatten_record_layout(rid, 0, &mut fields) {
                fields.clear();
            }
            let layout = TypeLayout {
                size: rec.size,
                align: rec.align.max(1),
                fields,
            };
            let mut abi_fields = Vec::with_capacity(2);
            if rec.align >= 8 && rec.size >= 8 {
                abi_fields.push(self.intern_type(SsaType::Array {
                    elem: SsaTypeTable::I64,
                    len: rec.size / 8,
                }));
                let rem = rec.size % 8;
                if rem > 0 {
                    abi_fields.push(self.intern_type(SsaType::Array {
                        elem: SsaTypeTable::I8,
                        len: rem,
                    }));
                }
            } else if rec.align >= 4 && rec.size >= 4 {
                abi_fields.push(self.intern_type(SsaType::Array {
                    elem: SsaTypeTable::I32,
                    len: rec.size / 4,
                }));
                let rem = rec.size % 4;
                if rem > 0 {
                    abi_fields.push(self.intern_type(SsaType::Array {
                        elem: SsaTypeTable::I8,
                        len: rem,
                    }));
                }
            } else {
                abi_fields.push(self.intern_type(SsaType::Array {
                    elem: SsaTypeTable::I8,
                    len: rec.size,
                }));
            }
            let ssa_ty = self.intern_type(SsaType::Struct {
                name: Some(canonical_abi_rec_name(&layout)),
                fields: abi_fields,
                packed: true,
            });
            self.abi_layouts.insert(ssa_ty, layout);
            ssa_ty
        };
        self.record_ssa_types.insert(rid, res);
        res
    }

    pub(super) fn contains_abi_layout(&self, ty: SsaTypeId) -> bool {
        if self.abi_layouts.contains_key(&ty) {
            return true;
        }
        match self.type_cache.get(ty) {
            Some(SsaType::Array { elem, .. }) => self.contains_abi_layout(*elem),
            Some(SsaType::Struct { fields, .. }) => {
                fields.iter().any(|&f| self.contains_abi_layout(f))
            }
            _ => false,
        }
    }

    pub(super) fn flatten_c_type_layout(
        &self,
        c_ty: CTypeId,
        base_offset: u64,
        out: &mut Vec<FieldLayout>,
    ) -> bool {
        if out.len() > 128 {
            return false;
        }
        let kind = self.checked.types.get(c_ty).kind.clone();
        match kind {
            CTypeKind::Void | CTypeKind::Func { .. } | CTypeKind::Error => true,
            CTypeKind::Bool | CTypeKind::Char | CTypeKind::SChar | CTypeKind::UChar => {
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: 1,
                        kind: ScalarAbiKind::Int(8),
                    },
                );
                true
            }
            CTypeKind::Short | CTypeKind::UShort => {
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: 2,
                        kind: ScalarAbiKind::Int(16),
                    },
                );
                true
            }
            CTypeKind::Int | CTypeKind::UInt => {
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: 4,
                        kind: ScalarAbiKind::Int(32),
                    },
                );
                true
            }
            CTypeKind::Long | CTypeKind::ULong => {
                let sz = u64::from(self.config.target.pointer_width).clamp(4, 8);
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: sz,
                        kind: ScalarAbiKind::Int((sz * 8) as u16),
                    },
                );
                true
            }
            CTypeKind::LLong | CTypeKind::ULLong => {
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: 8,
                        kind: ScalarAbiKind::Int(64),
                    },
                );
                true
            }
            CTypeKind::Int128 | CTypeKind::UInt128 => {
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: 16,
                        kind: ScalarAbiKind::Int(128),
                    },
                );
                true
            }
            CTypeKind::BitInt { bits, .. } => {
                let sz = self.c_sizeof(c_ty).max(1);
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: sz,
                        kind: ScalarAbiKind::Int(bits.clamp(1, 128) as u16),
                    },
                );
                true
            }
            CTypeKind::Float => {
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: 4,
                        kind: ScalarAbiKind::Float(32),
                    },
                );
                true
            }
            CTypeKind::Double => {
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: 8,
                        kind: ScalarAbiKind::Float(64),
                    },
                );
                true
            }
            CTypeKind::LongDouble => {
                let sz = self.c_sizeof(c_ty);
                let bits = if self.uses_f80() {
                    80
                } else if sz >= 16 {
                    128
                } else {
                    64
                };
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: sz.max(8),
                        kind: ScalarAbiKind::Float(bits),
                    },
                );
                true
            }
            CTypeKind::Float128 => {
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: 16,
                        kind: ScalarAbiKind::Float(128),
                    },
                );
                true
            }
            CTypeKind::ComplexFloat => {
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: 4,
                        kind: ScalarAbiKind::Float(32),
                    },
                );
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset + 4,
                        size: 4,
                        kind: ScalarAbiKind::Float(32),
                    },
                );
                true
            }
            CTypeKind::ComplexDouble => {
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: 8,
                        kind: ScalarAbiKind::Float(64),
                    },
                );
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset + 8,
                        size: 8,
                        kind: ScalarAbiKind::Float(64),
                    },
                );
                true
            }
            CTypeKind::ComplexLongDouble => {
                let elem_sz = self.c_sizeof(CTypeArena::LONG_DOUBLE).max(8);
                let bits = if self.uses_f80() {
                    80
                } else if elem_sz >= 16 {
                    128
                } else {
                    64
                };
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: elem_sz,
                        kind: ScalarAbiKind::Float(bits),
                    },
                );
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset + elem_sz,
                        size: elem_sz,
                        kind: ScalarAbiKind::Float(bits),
                    },
                );
                true
            }
            CTypeKind::Ptr(_) => {
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: u64::from(self.config.target.pointer_width),
                        kind: ScalarAbiKind::Pointer,
                    },
                );
                true
            }
            CTypeKind::Enum(eid) => {
                let u = self.checked.types.enum_info(eid).underlying;
                self.flatten_c_type_layout(u, base_offset, out)
            }
            CTypeKind::VaList | CTypeKind::OpaqueBuiltin(_) => false,
            CTypeKind::Array { elem, len } => {
                let Some(n) = len else {
                    return false;
                };
                if n == 0 {
                    return true;
                }
                let stride = self.c_sizeof(elem);
                if stride == 0 {
                    return true;
                }
                if n > 64 {
                    return false;
                }
                for i in 0..n {
                    if !self.flatten_c_type_layout(elem, base_offset + i * stride, out) {
                        return false;
                    }
                }
                true
            }
            CTypeKind::Record(rid) => self.flatten_record_layout(rid, base_offset, out),
        }
    }

    pub(super) fn flatten_record_layout(
        &self,
        rid: RecordId,
        base_offset: u64,
        out: &mut Vec<FieldLayout>,
    ) -> bool {
        let rec = self.checked.types.record(rid);
        if !rec.complete || rec.size == 0 {
            return true;
        }
        for f in &rec.fields {
            let f_off = if rec.kind == RecordKind::Union {
                base_offset
            } else {
                base_offset + f.byte_offset
            };
            if let Some(bw) = f.bit_width {
                // SysV64 treats unnamed bitfields (both zero and non-zero width) as NO_CLASS.
                if bw == 0 || f.name.is_none() {
                    continue;
                }
                // Emit byte-level INTEGER leaves for bitfields so packed bitfields never trigger
                // misaligned-scalar MEMORY fallback or exceed record byte bounds.
                let bit_off = u64::from(f.bit_offset.unwrap_or(0));
                let start_byte = f_off + bit_off / 8;
                let end_byte = f_off + (bit_off + u64::from(bw)).div_ceil(8);
                for byte_off in start_byte..end_byte {
                    push_unique_field(
                        out,
                        FieldLayout {
                            offset: byte_off,
                            size: 1,
                            kind: ScalarAbiKind::Int(8),
                        },
                    );
                }
            } else if !self.flatten_c_type_layout(f.ty, f_off, out) {
                return false;
            }
        }
        true
    }

    pub(super) fn can_lower_natural_struct(
        &mut self,
        fields: &[crate::c_v2::types::FieldInfo],
        c_size: u64,
        packed: bool,
    ) -> bool {
        if fields.is_empty() {
            return false;
        }
        let mut ssa_fields = Vec::with_capacity(fields.len());
        for f in fields {
            let fkind = &self.checked.types.get(f.ty).kind;
            if matches!(fkind, CTypeKind::Float128)
                || (!self.uses_f80()
                    && matches!(fkind, CTypeKind::LongDouble | CTypeKind::ComplexLongDouble))
            {
                return false;
            }
            let ft = self.lower_value_type(f.ty);
            if !self.type_cache.is_sized(ft) || self.contains_abi_layout(ft) {
                return false;
            }
            ssa_fields.push(ft);
        }
        let expected_offsets: Vec<u64> = fields.iter().map(|f| f.byte_offset).collect();
        self.type_cache.natural_struct_matches(
            &self.config.target,
            &ssa_fields,
            packed,
            &expected_offsets,
            c_size,
        )
    }

    pub(super) fn func_sig_has_opaque_builtin(&self, c_ty: CTypeId) -> bool {
        match &self.checked.types.get(c_ty).kind {
            CTypeKind::Ptr(inner) => self.func_sig_has_opaque_builtin(*inner),
            CTypeKind::Func { ret, params, .. } => {
                self.checked.types.opaque_builtin_name(*ret).is_some()
                    || params
                        .iter()
                        .any(|p| self.checked.types.opaque_builtin_name(*p).is_some())
            }
            _ => false,
        }
    }

    pub(super) fn lower_func_sig(&mut self, func_ty: CTypeId) -> (Vec<SsaTypeId>, SsaTypeId, bool) {
        let (ssa, _, ret, var) = self.lower_func_sig_with_c(func_ty);
        (ssa, ret, var)
    }

    pub(super) fn va_list_decays_to_ptr(&self) -> bool {
        self.config.target.cc_id.as_str() == "sysv64"
    }

    pub(super) fn lower_func_sig_with_c(
        &mut self,
        func_ty: CTypeId,
    ) -> (Vec<SsaTypeId>, Vec<CTypeId>, SsaTypeId, bool) {
        let kind = self.checked.types.get(func_ty).kind.clone();
        match kind {
            CTypeKind::Ptr(inner) => self.lower_func_sig_with_c(inner),
            CTypeKind::Func {
                ret,
                params,
                variadic,
            } => {
                let ssa_ret = if matches!(self.checked.types.get(ret).kind, CTypeKind::Void) {
                    SsaTypeTable::VOID
                } else {
                    self.lower_value_type(ret)
                };
                let mut ssa_params = Vec::with_capacity(params.len());
                let mut c_params = Vec::with_capacity(params.len());
                let decay_va = self.va_list_decays_to_ptr();
                for p in params {
                    if matches!(self.checked.types.get(p).kind, CTypeKind::Void) {
                        continue;
                    }
                    let (adjusted_ssa, adjusted_c) = match self.checked.types.get(p).kind {
                        CTypeKind::Array { .. } | CTypeKind::Func { .. } => {
                            (SsaTypeTable::PTR, CTypeArena::VOID_PTR)
                        }
                        CTypeKind::VaList if decay_va => (SsaTypeTable::PTR, CTypeArena::VOID_PTR),
                        _ => (self.lower_value_type(p), p),
                    };
                    ssa_params.push(adjusted_ssa);
                    c_params.push(adjusted_c);
                }
                (ssa_params, c_params, ssa_ret, variadic)
            }
            _ => (Vec::new(), Vec::new(), SsaTypeTable::I32, false),
        }
    }
}

fn canonical_abi_rec_name(layout: &TypeLayout) -> String {
    let mut buf = Vec::with_capacity(24 + layout.fields.len() * 19);
    buf.extend_from_slice(&layout.size.to_le_bytes());
    buf.extend_from_slice(&layout.align.to_le_bytes());
    buf.extend_from_slice(&(layout.fields.len() as u64).to_le_bytes());
    for f in &layout.fields {
        buf.extend_from_slice(&f.offset.to_le_bytes());
        buf.extend_from_slice(&f.size.to_le_bytes());
        match f.kind {
            ScalarAbiKind::Int(b) => {
                buf.push(1);
                buf.extend_from_slice(&b.to_le_bytes());
            }
            ScalarAbiKind::Float(b) => {
                buf.push(2);
                buf.extend_from_slice(&b.to_le_bytes());
            }
            ScalarAbiKind::Pointer => {
                buf.push(3);
                buf.extend_from_slice(&0u16.to_le_bytes());
            }
        }
    }
    let hex = utiny_base::hash::blake3_hex(&buf);
    format!("__utiny_abi_{}", &hex[..16])
}

fn push_unique_field(out: &mut Vec<FieldLayout>, field: FieldLayout) {
    if !out.contains(&field) {
        out.push(field);
    }
}

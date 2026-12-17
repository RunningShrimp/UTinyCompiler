use utiny_core::diagnostic::DiagnosticResult;

use super::support::type_table_err;
use super::{
    MAX_BY_VALUE_AGGREGATE_BYTES, StructFieldDef, TypeId, TypeKind, TypeTable, UnionFieldDef,
};

impl TypeTable {
    pub(super) fn visit_array(
        &self,
        elem: TypeId,
        len: u64,
        state: &mut [u8],
        memo: &mut [Option<(u64, usize)>],
    ) -> DiagnosticResult<(u64, usize)> {
        let elem_idx = elem.0 as usize;
        let (elem_size, elem_depth) = self.visit_type(elem_idx, state, memo)?;
        if matches!(self.entries.get(elem_idx), Some(TypeKind::Unit)) {
            return Err(type_table_err(
                "E-IR-TYPE",
                "array element type cannot be unit",
            ));
        }
        let total = elem_size.checked_mul(len).ok_or_else(|| {
            type_table_err(
                "E-IR-AGGREGATE-SIZE",
                "array size overflows 64-bit byte count",
            )
        })?;
        if total > MAX_BY_VALUE_AGGREGATE_BYTES {
            return Err(type_table_err(
                "E-IR-AGGREGATE-SIZE",
                "by-value array exceeds the 16 MiB aggregate size limit",
            ));
        }
        Ok((total, elem_depth + 1))
    }

    pub(super) fn visit_struct(
        &self,
        fields: &[StructFieldDef],
        size: u64,
        has_flex_array: bool,
        state: &mut [u8],
        memo: &mut [Option<(u64, usize)>],
    ) -> DiagnosticResult<(u64, usize)> {
        if size > MAX_BY_VALUE_AGGREGATE_BYTES {
            return Err(type_table_err(
                "E-IR-AGGREGATE-SIZE",
                "by-value struct exceeds the 16 MiB aggregate size limit",
            ));
        }
        if has_flex_array && fields.is_empty() {
            return Err(type_table_err(
                "E-IR-FLEX-ARRAY",
                "struct with flexible array member must have at least one named member",
            ));
        }
        let mut max_child_depth = 0_usize;
        for field in fields {
            let fidx = field.ty.0 as usize;
            let (fsize, fdepth) = self.visit_type(fidx, state, memo)?;
            max_child_depth = max_child_depth.max(fdepth + 1);
            if matches!(self.entries.get(fidx), Some(TypeKind::Unit)) {
                return Err(type_table_err(
                    "E-IR-FIELD",
                    "struct field cannot have unit type",
                ));
            }
            if let Some(bf) = field.bitfield {
                let unit_bits = u32::from(bf.storage_unit_bytes) * 8;
                if bf.storage_unit_bytes == 0
                    || bf.bit_width == 0
                    || bf.bit_width > unit_bits
                    || bf.bit_offset.saturating_add(bf.bit_width) > unit_bits
                    || bf
                        .storage_unit_offset
                        .checked_add(u64::from(bf.storage_unit_bytes))
                        .is_none_or(|end| end > size)
                {
                    return Err(type_table_err(
                        "E-IR-BITFIELD",
                        "invalid bit-field width, offset or storage unit bounds",
                    ));
                }
            } else {
                let end = field
                    .byte_offset
                    .checked_add(fsize)
                    .ok_or_else(|| type_table_err("E-IR-FIELD", "struct field offset overflow"))?;
                if end > size {
                    return Err(type_table_err(
                        "E-IR-FIELD",
                        "struct field extends beyond declared struct size",
                    ));
                }
            }
        }
        Ok((size, max_child_depth))
    }

    pub(super) fn visit_union(
        &self,
        fields: &[UnionFieldDef],
        size: u64,
        state: &mut [u8],
        memo: &mut [Option<(u64, usize)>],
    ) -> DiagnosticResult<(u64, usize)> {
        // An empty union is a complete GNU-dialect record (size 0,
        // alignment 1; mm/slab.h CONFIG-off residuals) and mirrors the
        // empty-struct representation above: no field constraint here,
        // only the by-value aggregate limit.
        if size > MAX_BY_VALUE_AGGREGATE_BYTES {
            return Err(type_table_err(
                "E-IR-AGGREGATE-SIZE",
                "union exceeds the 64 KiB aggregate size limit",
            ));
        }
        let mut max_child_depth = 0_usize;
        for field in fields {
            let fidx = field.ty.0 as usize;
            let (fsize, fdepth) = self.visit_type(fidx, state, memo)?;
            max_child_depth = max_child_depth.max(fdepth + 1);
            if matches!(self.entries.get(fidx), Some(TypeKind::Unit)) {
                return Err(type_table_err(
                    "E-IR-FIELD",
                    "union field cannot have unit type",
                ));
            }
            if fsize > size {
                return Err(type_table_err(
                    "E-IR-FIELD",
                    "union field exceeds declared union size",
                ));
            }
        }
        Ok((size, max_child_depth))
    }
}

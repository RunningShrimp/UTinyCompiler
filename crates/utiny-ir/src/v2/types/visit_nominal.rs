use std::collections::BTreeSet;

use utiny_core::diagnostic::DiagnosticResult;

use super::support::{align_up_8, type_table_err};
use super::{MAX_BY_VALUE_AGGREGATE_BYTES, TaggedVariantDef, TypeId, TypeKind, TypeTable};

impl TypeTable {
    pub(super) fn visit_enum(
        &self,
        underlying: TypeId,
        state: &mut [u8],
        memo: &mut [Option<(u64, usize)>],
    ) -> DiagnosticResult<(u64, usize)> {
        let uidx = underlying.0 as usize;
        let (usize_bytes, udepth) = self.visit_type(uidx, state, memo)?;
        if !matches!(self.entries.get(uidx), Some(TypeKind::Int { .. })) {
            return Err(type_table_err(
                "E-IR-TYPE",
                "enum underlying type must be an integer type",
            ));
        }
        Ok((usize_bytes, udepth + 1))
    }

    pub(super) fn visit_named(
        &self,
        underlying: TypeId,
        state: &mut [u8],
        memo: &mut [Option<(u64, usize)>],
    ) -> DiagnosticResult<(u64, usize)> {
        let uidx = underlying.0 as usize;
        let (usize_bytes, udepth) = self.visit_type(uidx, state, memo)?;
        if matches!(self.entries.get(uidx), Some(TypeKind::Unit)) {
            return Err(type_table_err(
                "E-IR-TYPE",
                "named type underlying cannot be unit",
            ));
        }
        Ok((usize_bytes, udepth + 1))
    }

    pub(super) fn visit_tagged_enum(
        &self,
        variants: &[TaggedVariantDef],
        state: &mut [u8],
        memo: &mut [Option<(u64, usize)>],
    ) -> DiagnosticResult<(u64, usize)> {
        if variants.is_empty() {
            return Err(type_table_err(
                "E-IR-TAGGED-ENUM",
                "tagged enum must define at least one variant",
            ));
        }
        let mut seen_names = BTreeSet::new();
        let mut seen_tags = BTreeSet::new();
        let mut max_payload_bytes = 0_u64;
        let mut max_child_depth = 0_usize;
        for v in variants {
            if v.name.is_empty() || !seen_names.insert(v.name.as_str()) {
                return Err(type_table_err(
                    "E-IR-TAGGED-ENUM",
                    "tagged enum variant names must be non-empty and unique",
                ));
            }
            if !seen_tags.insert(v.tag) {
                return Err(type_table_err(
                    "E-IR-TAGGED-ENUM",
                    "tagged enum variant tags must be unique",
                ));
            }
            let mut v_bytes = 0_u64;
            for &pty in &v.payload {
                let pidx = pty.0 as usize;
                let (psize, pdepth) = self.visit_type(pidx, state, memo)?;
                max_child_depth = max_child_depth.max(pdepth + 1);
                if matches!(self.entries.get(pidx), Some(TypeKind::Unit)) {
                    return Err(type_table_err(
                        "E-IR-TYPE",
                        "tagged enum payload field cannot have unit type",
                    ));
                }
                v_bytes = v_bytes.checked_add(psize).ok_or_else(|| {
                    type_table_err(
                        "E-IR-AGGREGATE-SIZE",
                        "tagged enum payload size overflows 64-bit byte count",
                    )
                })?;
            }
            max_payload_bytes = max_payload_bytes.max(v_bytes);
        }
        let total = align_up_8(4_u64.saturating_add(max_payload_bytes));
        if total > MAX_BY_VALUE_AGGREGATE_BYTES {
            return Err(type_table_err(
                "E-IR-AGGREGATE-SIZE",
                "tagged enum exceeds the 16 MiB aggregate size limit",
            ));
        }
        Ok((total, max_child_depth))
    }
}

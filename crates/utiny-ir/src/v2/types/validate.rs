use utiny_core::diagnostic::DiagnosticResult;

use super::support::type_table_err;
use super::{MAX_TYPE_DEPTH, MAX_TYPE_TABLE_ENTRIES, TypeId, TypeKind, TypeTable};

impl TypeTable {
    pub fn validate(&self) -> DiagnosticResult<()> {
        if self.entries.len() < 15 || self.entries.len() > MAX_TYPE_TABLE_ENTRIES {
            return Err(type_table_err(
                "E-IR-TYPE-ID",
                "type table is missing required v2 prefix slots or exceeds maximum entries",
            ));
        }
        let expected_prefix = Self::new_v2();
        if self.entries[..15] != expected_prefix.entries[..15] {
            return Err(type_table_err(
                "E-IR-TYPE-ID",
                "type table prefix slots 0..=14 do not match canonical utiny.ir.v2 types",
            ));
        }
        let mut state = vec![0_u8; self.entries.len()];
        let mut memo = vec![None::<(u64, usize)>; self.entries.len()];
        for idx in 0..self.entries.len() {
            let (_, depth) = self.visit_type(idx, &mut state, &mut memo)?;
            if depth > MAX_TYPE_DEPTH {
                return Err(type_table_err(
                    "E-IR-TYPE-DEPTH",
                    "type nesting depth exceeds maximum limit of 64",
                ));
            }
        }
        // Second pass (after cycle check): validate map key comparability and interface method order
        for kind in &self.entries {
            match kind {
                TypeKind::Map { key, .. } => {
                    if !self.is_comparable(*key) {
                        return Err(type_table_err(
                            "E-IR-MAP-KEY",
                            "map key type is not comparable",
                        ));
                    }
                }
                TypeKind::Interface { methods, .. } => {
                    for pair in methods.windows(2) {
                        if pair[0].name >= pair[1].name {
                            return Err(type_table_err(
                                "E-IR-ITABLE",
                                "interface methods must be strictly sorted and unique by name",
                            ));
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub fn is_comparable(&self, id: TypeId) -> bool {
        match self.get(id) {
            Some(
                TypeKind::Bool
                | TypeKind::Int { .. }
                | TypeKind::Float { .. }
                | TypeKind::Complex { .. }
                | TypeKind::String
                | TypeKind::Pointer { .. }
                | TypeKind::Interface { .. }
                | TypeKind::Chan { .. }
                | TypeKind::Enum { .. },
            ) => true,
            Some(TypeKind::Array { elem, .. }) => self.is_comparable(*elem),
            Some(TypeKind::Struct {
                fields,
                flex_member,
                ..
            }) => {
                fields.iter().all(|f| self.is_comparable(f.ty))
                    && flex_member
                        .as_ref()
                        .is_none_or(|flex| self.is_comparable(flex.elem))
            }
            Some(TypeKind::TaggedEnum { variants, .. }) => variants
                .iter()
                .all(|v| v.payload.iter().all(|&p| self.is_comparable(p))),
            Some(TypeKind::Named { underlying, .. }) => self.is_comparable(*underlying),
            _ => false,
        }
    }
}

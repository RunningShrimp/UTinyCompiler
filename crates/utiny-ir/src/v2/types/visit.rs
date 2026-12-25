use utiny_core::diagnostic::DiagnosticResult;

use super::support::type_table_err;
use super::{MAX_TYPE_DEPTH, TypeKind, TypeTable};

impl TypeTable {
    pub(super) fn visit_type(
        &self,
        idx: usize,
        state: &mut [u8],
        memo: &mut [Option<(u64, usize)>],
    ) -> DiagnosticResult<(u64, usize)> {
        if idx >= self.entries.len() {
            return Err(type_table_err(
                "E-IR-TYPE-ID",
                "type table contains an out-of-bounds TypeId reference",
            ));
        }
        if state[idx] == 1 {
            return Err(type_table_err(
                "E-IR-TYPE-CYCLE",
                "type table contains an illegal by-value recursive cycle",
            ));
        }
        if state[idx] == 2 {
            return Ok(memo[idx].expect("visited type has computed size and depth"));
        }
        state[idx] = 1;
        let (size, depth) = self.visit_kind(&self.entries[idx], state, memo)?;
        if depth > MAX_TYPE_DEPTH {
            return Err(type_table_err(
                "E-IR-TYPE-DEPTH",
                "type nesting depth exceeds maximum limit of 64",
            ));
        }
        state[idx] = 2;
        memo[idx] = Some((size, depth));
        Ok((size, depth))
    }

    fn visit_kind(
        &self,
        kind: &TypeKind,
        state: &mut [u8],
        memo: &mut [Option<(u64, usize)>],
    ) -> DiagnosticResult<(u64, usize)> {
        match kind {
            TypeKind::Unit => Ok((0, 0)),
            TypeKind::Bool => Ok((1, 0)),
            TypeKind::Int { width, .. } => Ok((width.bytes(), 0)),
            TypeKind::Float { width } => Ok((width.bytes(), 0)),
            TypeKind::Complex { elem } => Ok((elem.bytes() * 2, 0)),
            TypeKind::String => Ok((16, 0)),
            TypeKind::DynValue => Ok((8, 0)),
            TypeKind::Pointer { target, .. } => self.visit_pointer(*target),
            TypeKind::Slice { elem } => self.visit_slice(*elem),
            TypeKind::Func {
                params, results, ..
            } => self.visit_func(params, results),
            TypeKind::Map { key, value } => self.visit_map(*key, *value),
            TypeKind::Interface { methods, .. } => self.visit_interface(methods),
            TypeKind::Chan { elem, .. } => self.visit_chan(*elem),
            TypeKind::Rc { elem } => self.visit_rc(*elem),
            TypeKind::RefCell { elem } => self.visit_refcell(*elem),
            TypeKind::Array { elem, len } => self.visit_array(*elem, *len, state, memo),
            TypeKind::Struct {
                fields,
                size,
                has_flex_array,
                flex_member,
                ..
            } => self.visit_struct(
                fields,
                *size,
                *has_flex_array,
                flex_member.as_ref(),
                state,
                memo,
            ),
            TypeKind::Union { fields, size, .. } => self.visit_union(fields, *size, state, memo),
            TypeKind::Enum { underlying, .. } => self.visit_enum(*underlying, state, memo),
            TypeKind::Named { underlying, .. } => self.visit_named(*underlying, state, memo),
            TypeKind::TaggedEnum { variants, .. } => self.visit_tagged_enum(variants, state, memo),
        }
    }
}

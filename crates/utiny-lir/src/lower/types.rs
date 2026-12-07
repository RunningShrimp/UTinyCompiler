use super::support::{invalid, unsupported_type};

use super::*;

impl Lowerer<'_> {
    // ---- types -----------------------------------------------------------

    pub(super) fn lir_ty(&self, ty: TypeId) -> DiagnosticResult<LirType> {
        let resolved = self.table.unwrap_named(ty);
        match self.table.get(resolved) {
            Some(TypeKind::Bool) => Ok(LirType::Bool),
            Some(TypeKind::Int { width, signed }) => Ok(match (width, signed) {
                (IntWidth::I8, true) => LirType::I8,
                (IntWidth::I8, false) => LirType::U8,
                (IntWidth::I16, true) => LirType::I16,
                (IntWidth::I16, false) => LirType::U16,
                (IntWidth::I32, true) => LirType::I32,
                (IntWidth::I32, false) => LirType::U32,
                (IntWidth::I64, true) => LirType::I64,
                (IntWidth::I64, false) => LirType::U64,
            }),
            Some(TypeKind::Float { width }) => Ok(match width {
                FloatWidth::F32 => LirType::F32,
                FloatWidth::F64 => LirType::F64,
            }),
            // `String` is an opaque dynamic value until a dedicated LIR string
            // type lands: both Python and Rust lower strings through DynValue.
            Some(TypeKind::String) | Some(TypeKind::DynValue) => Ok(LirType::Dyn),
            // A slice is an opaque runtime descriptor; element types are only
            // interpreted by slice instructions.
            Some(TypeKind::Slice { .. }) => Ok(LirType::Slice),
            // A map is an opaque runtime handle, like a slice; map
            // instructions interpret the key and value types.
            Some(TypeKind::Map { .. }) => Ok(LirType::Ptr),
            // A channel is an opaque runtime handle; channel instructions
            // interpret the element type.
            Some(TypeKind::Chan { .. }) => Ok(LirType::Ptr),
            // A tagged enum is stack memory with a u32 tag at offset 0 and the
            // payload fields packed after it; its value is a pointer to that
            // memory, like a struct.
            Some(TypeKind::TaggedEnum { .. }) => Ok(LirType::Ptr),
            // A complex value is a two-float block in the frame (re at offset
            // 0, im at elem.bytes()); its value is a pointer to that memory.
            Some(TypeKind::Complex { .. }) => Ok(LirType::Ptr),
            // An interface handle is opaque: its concrete type id and method
            // set travel inside the handle, and interface instructions
            // interpret them; the value itself is a pointer.
            Some(TypeKind::Interface { .. })
            | Some(TypeKind::Pointer { .. })
            | Some(TypeKind::Func { .. })
            | Some(TypeKind::Array { .. })
            | Some(TypeKind::Struct { .. })
            | Some(TypeKind::Union { .. }) => Ok(LirType::Ptr),
            Some(other) => Err(unsupported_type(format!(
                "type {other:?} is not yet lowerable to LIR"
            ))),
            None => Err(Diagnostic::project_config(
                "E-IR-TYPE-ID",
                "type id out of bounds in HIR to LIR lowering",
                "",
            )),
        }
    }

    pub(super) fn kind(&self, ty: TypeId) -> DiagnosticResult<&TypeKind> {
        self.table
            .get(self.table.unwrap_named(ty))
            .ok_or_else(|| Diagnostic::project_config("E-IR-TYPE-ID", "type id out of bounds", ""))
    }

    /// The element `TypeId` and its LIR type for a slice. Aggregate element
    /// values are refused: LIR does not model aggregate by-value loads yet, so
    /// `Get`/`Set`/`Append` on such a slice would silently produce a pointer.
    pub(super) fn slice_parts(&self, ty: TypeId) -> DiagnosticResult<(TypeId, LirType)> {
        let elem = match self.kind(ty)? {
            TypeKind::Slice { elem } => *elem,
            other => {
                return Err(invalid(
                    "E-IR-TYPE",
                    format!("expected a slice type, got {other:?}"),
                ));
            }
        };
        if self.is_aggregate(elem) {
            return Err(unsupported_type(
                "a slice whose elements are aggregates is not yet lowerable to LIR",
            ));
        }
        Ok((elem, self.lir_ty(elem)?))
    }

    pub(super) fn is_aggregate(&self, ty: TypeId) -> bool {
        matches!(
            self.kind(ty),
            Ok(TypeKind::Array { .. }
                | TypeKind::Struct { .. }
                | TypeKind::Union { .. }
                | TypeKind::TaggedEnum { .. }
                | TypeKind::Complex { .. })
        )
    }

    pub(super) fn size_of(&self, ty: TypeId) -> DiagnosticResult<u64> {
        self.table
            .size_of(ty)
            .ok_or_else(|| unsupported_type(format!("type {ty:?} has no computable size")))
    }

    pub(super) fn pointee(&self, ptr_ty: TypeId) -> DiagnosticResult<TypeId> {
        match self.kind(ptr_ty)? {
            TypeKind::Pointer { target, .. } => Ok(*target),
            other => Err(invalid(
                "E-IR-TYPE",
                format!("expected a pointer type, got {other:?}"),
            )),
        }
    }

    pub(super) fn array_parts(&self, ty: TypeId) -> DiagnosticResult<(TypeId, u64)> {
        match self.kind(ty)? {
            TypeKind::Array { elem, len } => Ok((*elem, *len)),
            other => Err(invalid(
                "E-IR-TYPE",
                format!("expected an array type, got {other:?}"),
            )),
        }
    }

    pub(super) fn struct_fields(&self, ty: TypeId) -> DiagnosticResult<Vec<(TypeId, u64)>> {
        match self.kind(ty)? {
            TypeKind::Struct { fields, .. } => {
                let mut out = Vec::with_capacity(fields.len());
                for f in fields {
                    if f.bitfield.is_some() {
                        return Err(unsupported_type(
                            "bitfield struct fields are not yet lowerable to LIR",
                        ));
                    }
                    out.push((f.ty, f.byte_offset));
                }
                Ok(out)
            }
            other => Err(invalid(
                "E-IR-TYPE",
                format!("expected a struct type, got {other:?}"),
            )),
        }
    }

    pub(super) fn struct_field(&self, ty: TypeId, idx: usize) -> DiagnosticResult<(TypeId, u64)> {
        let fields = self.struct_fields(ty)?;
        fields
            .get(idx)
            .copied()
            .ok_or_else(|| invalid("E-IR-FIELD", format!("struct field {idx} is out of bounds")))
    }

    pub(super) fn union_field(&self, ty: TypeId, idx: usize) -> DiagnosticResult<(TypeId, u64)> {
        match self.kind(ty)? {
            TypeKind::Union { fields, .. } => fields.get(idx).map(|f| (f.ty, 0)).ok_or_else(|| {
                invalid("E-IR-FIELD", format!("union field {idx} is out of bounds"))
            }),
            other => Err(invalid(
                "E-IR-TYPE",
                format!("expected a union type, got {other:?}"),
            )),
        }
    }

    /// The canonical `TypeKind::DynValue` row the IR verifier used for a
    /// dynamic value; verified IR always carries one.
    pub(super) fn dyn_value_id(&self) -> DiagnosticResult<TypeId> {
        self.table
            .entries()
            .iter()
            .position(|kind| matches!(kind, TypeKind::DynValue))
            .map(|i| TypeId(i as u32))
            .ok_or_else(|| {
                invalid(
                    "E-IR-DYN",
                    "DynValue instruction requires a TypeKind::DynValue entry in TypeTable",
                )
            })
    }

    pub(super) fn int_shape(&self, ty: TypeId) -> DiagnosticResult<(u32, bool)> {
        match self.kind(ty)? {
            TypeKind::Int { width, signed } => Ok((u32::from(width.bits()), *signed)),
            other => Err(invalid(
                "E-IR-TYPE",
                format!("expected an integer type, got {other:?}"),
            )),
        }
    }
}

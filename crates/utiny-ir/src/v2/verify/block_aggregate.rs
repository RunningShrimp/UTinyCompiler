use utiny_core::diagnostic::DiagnosticResult;

use super::helpers::*;
use crate::v2::inst::*;
use crate::v2::types::*;

pub(super) fn verify_aggregates(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::MakeArray { ty, len } => {
            let TypeKind::Array {
                elem,
                len: expected_len,
            } = *require_type(table, *ty)?
            else {
                return Err(invalid("E-IR-TYPE", "MakeArray requires an Array TypeId"));
            };
            if *len != expected_len {
                return Err(invalid(
                    "E-IR-SHAPE",
                    "MakeArray element count does not match array length",
                ));
            }
            for _ in 0..*len {
                pop_expect(stack, elem)?;
            }
            stack.push(*ty);
        }
        InstructionV2::MakeStruct { ty } => {
            let TypeKind::Struct { fields, .. } = require_type(table, *ty)? else {
                return Err(invalid("E-IR-TYPE", "MakeStruct requires a Struct TypeId"));
            };
            for field in fields.iter().rev() {
                pop_expect(stack, field.ty)?;
            }
            stack.push(*ty);
        }
        InstructionV2::MakeUnion { ty, field_idx } => {
            let TypeKind::Union { fields, .. } = require_type(table, *ty)? else {
                return Err(invalid("E-IR-TYPE", "MakeUnion requires a Union TypeId"));
            };
            let field = fields
                .get(*field_idx)
                .ok_or_else(|| invalid("E-IR-FIELD", "union field index out of bounds"))?;
            pop_expect(stack, field.ty)?;
            stack.push(*ty);
        }
        InstructionV2::IndexArrayAt { ty, source } => {
            check_span(source)?;
            let TypeKind::Array { elem, .. } = *require_type(table, *ty)? else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "IndexArrayAt requires an Array TypeId",
                ));
            };
            pop_any_int(stack, table)?;
            pop_expect(stack, *ty)?;
            stack.push(elem);
        }
        InstructionV2::SetArrayElemAt { ty, source } => {
            check_span(source)?;
            let TypeKind::Array { elem, .. } = *require_type(table, *ty)? else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "SetArrayElemAt requires an Array TypeId",
                ));
            };
            pop_expect(stack, elem)?;
            pop_any_int(stack, table)?;
            pop_expect(stack, *ty)?;
            stack.push(*ty);
        }
        InstructionV2::ProjectField { ty, field_idx } => {
            let TypeKind::Struct { fields, .. } = require_type(table, *ty)? else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "ProjectField requires a Struct TypeId",
                ));
            };
            let field = fields
                .get(*field_idx)
                .ok_or_else(|| invalid("E-IR-FIELD", "struct field index out of bounds"))?;
            pop_expect(stack, *ty)?;
            stack.push(field.ty);
        }
        InstructionV2::SetField { ty, field_idx } => {
            let TypeKind::Struct { fields, .. } = require_type(table, *ty)? else {
                return Err(invalid("E-IR-TYPE", "SetField requires a Struct TypeId"));
            };
            let field = fields
                .get(*field_idx)
                .ok_or_else(|| invalid("E-IR-FIELD", "struct field index out of bounds"))?;
            pop_expect(stack, field.ty)?;
            pop_expect(stack, *ty)?;
            stack.push(*ty);
        }
        InstructionV2::ReadUnionFieldAt {
            ty,
            field_idx,
            source,
        } => {
            check_span(source)?;
            let TypeKind::Union { fields, .. } = require_type(table, *ty)? else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "ReadUnionFieldAt requires a Union TypeId",
                ));
            };
            let field = fields
                .get(*field_idx)
                .ok_or_else(|| invalid("E-IR-FIELD", "union field index out of bounds"))?;
            pop_expect(stack, *ty)?;
            stack.push(field.ty);
        }
        InstructionV2::WriteUnionFieldAt {
            ty,
            field_idx,
            source,
        } => {
            check_span(source)?;
            let TypeKind::Union { fields, .. } = require_type(table, *ty)? else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "WriteUnionFieldAt requires a Union TypeId",
                ));
            };
            let field = fields
                .get(*field_idx)
                .ok_or_else(|| invalid("E-IR-FIELD", "union field index out of bounds"))?;
            pop_expect(stack, field.ty)?;
            pop_expect(stack, *ty)?;
            stack.push(*ty);
        }
        InstructionV2::WrapNamed { from, to } => {
            require_type(table, *from)?;
            match require_type(table, *to)? {
                TypeKind::Named { underlying, .. } | TypeKind::Enum { underlying, .. }
                    if underlying == from => {}
                _ => {
                    return Err(invalid(
                        "E-IR-CAST",
                        "WrapNamed target must be a Named or Enum wrapping source type",
                    ));
                }
            }
            pop_expect(stack, *from)?;
            stack.push(*to);
        }
        InstructionV2::UnwrapNamed { from, to } => {
            require_type(table, *to)?;
            match require_type(table, *from)? {
                TypeKind::Named { underlying, .. } | TypeKind::Enum { underlying, .. }
                    if underlying == to => {}
                _ => {
                    return Err(invalid(
                        "E-IR-CAST",
                        "UnwrapNamed source must be a Named or Enum wrapping target type",
                    ));
                }
            }
            pop_expect(stack, *from)?;
            stack.push(*to);
        }
        InstructionV2::ScopeEnter | InstructionV2::ScopeExit => {}
        _ => return Ok(false),
    }
    Ok(true)
}

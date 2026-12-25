use utiny_core::diagnostic::DiagnosticResult;

use super::helpers::*;
use crate::v2::inst::*;
use crate::v2::types::*;

pub(super) fn verify_pointer_ops(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::GlobalCell { ptr_ty, source, .. } => {
            check_span(source)?;
            let TypeKind::Pointer { target, .. } = *require_type(table, *ptr_ty)? else {
                return Err(invalid("E-IR-TYPE", "GlobalCell requires a Pointer TypeId"));
            };
            // r18-c47: a global cell for a void-typed extern object
            // (`extern const void sym;`) only carries the symbol address.
            // Allow its Unit target as an opaque address while keeping the
            // TypeId in range; LoadPtrAt/StorePtrAt/PtrAddAt/PtrDiffAt still
            // reject a Unit target, so unit values cannot be loaded or
            // stepped through.
            let _target_kind = require_type(table, target)?;
            stack.push(*ptr_ty);
        }
        InstructionV2::StackAllocAt {
            ptr_ty,
            count_on_stack,
            source,
            ..
        }
        | InstructionV2::HeapAllocAt {
            ptr_ty,
            count_on_stack,
            source,
        } => {
            check_span(source)?;
            let TypeKind::Pointer { target, .. } = *require_type(table, *ptr_ty)? else {
                return Err(invalid("E-IR-TYPE", "Alloc requires a Pointer TypeId"));
            };
            require_non_unit_type(table, target)?;
            if *count_on_stack {
                pop_any_int(stack, table)?;
            }
            stack.push(*ptr_ty);
        }
        InstructionV2::HeapFreeAt { ptr_ty, source } => {
            check_span(source)?;
            if !matches!(require_type(table, *ptr_ty)?, TypeKind::Pointer { .. }) {
                return Err(invalid("E-IR-TYPE", "HeapFreeAt requires a Pointer TypeId"));
            }
            pop_expect(stack, *ptr_ty)?;
        }
        InstructionV2::MarkReadonly { ptr_ty } => {
            if !matches!(require_type(table, *ptr_ty)?, TypeKind::Pointer { .. }) {
                return Err(invalid(
                    "E-IR-TYPE",
                    "MarkReadonly requires a Pointer TypeId",
                ));
            }
            pop_expect(stack, *ptr_ty)?;
        }
        InstructionV2::LoadPtrAt { ptr_ty, source, .. } => {
            check_span(source)?;
            let TypeKind::Pointer { target, .. } = *require_type(table, *ptr_ty)? else {
                return Err(invalid("E-IR-TYPE", "LoadPtrAt requires a Pointer TypeId"));
            };
            require_non_unit_type(table, target)?;
            pop_expect(stack, *ptr_ty)?;
            stack.push(target);
        }
        InstructionV2::StorePtrAt { ptr_ty, source, .. } => {
            check_span(source)?;
            let TypeKind::Pointer { target, .. } = *require_type(table, *ptr_ty)? else {
                return Err(invalid("E-IR-TYPE", "StorePtrAt requires a Pointer TypeId"));
            };
            require_non_unit_type(table, target)?;
            pop_expect(stack, target)?;
            pop_expect(stack, *ptr_ty)?;
        }
        InstructionV2::PtrAddAt { ptr_ty, source } => {
            check_span(source)?;
            let TypeKind::Pointer {
                target,
                allow_arithmetic,
                ..
            } = *require_type(table, *ptr_ty)?
            else {
                return Err(invalid("E-IR-TYPE", "PtrAddAt requires a Pointer TypeId"));
            };
            if !allow_arithmetic {
                return Err(invalid(
                    "E-IR-PTR-ARITH",
                    "pointer arithmetic is disallowed on this pointer type",
                ));
            }
            require_non_unit_type(table, target)?;
            pop_any_int(stack, table)?;
            pop_expect(stack, *ptr_ty)?;
            stack.push(*ptr_ty);
        }
        InstructionV2::PtrDiffAt { ptr_ty, source } => {
            check_span(source)?;
            let TypeKind::Pointer {
                target,
                allow_arithmetic,
                ..
            } = *require_type(table, *ptr_ty)?
            else {
                return Err(invalid("E-IR-TYPE", "PtrDiffAt requires a Pointer TypeId"));
            };
            if !allow_arithmetic {
                return Err(invalid(
                    "E-IR-PTR-ARITH",
                    "pointer subtraction is disallowed on this pointer type",
                ));
            }
            require_non_unit_type(table, target)?;
            pop_expect(stack, *ptr_ty)?;
            pop_expect(stack, *ptr_ty)?;
            stack.push(table.i64_id());
        }
        InstructionV2::FieldPtr {
            ptr_ty,
            field_idx,
            out_ptr_ty,
        } => {
            let TypeKind::Pointer { target, .. } = *require_type(table, *ptr_ty)? else {
                return Err(invalid("E-IR-TYPE", "FieldPtr requires a Pointer TypeId"));
            };
            let TypeKind::Pointer {
                target: out_target, ..
            } = *require_type(table, *out_ptr_ty)?
            else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "FieldPtr output must be a Pointer TypeId",
                ));
            };
            let resolved_target = table.unwrap_named(target);
            let field_ty = match require_type(table, resolved_target)? {
                TypeKind::Struct { fields, .. } => {
                    fields
                        .get(*field_idx)
                        .ok_or_else(|| invalid("E-IR-FIELD", "FieldPtr field_idx out of bounds"))?
                        .ty
                }
                TypeKind::Union { fields, .. } => {
                    fields
                        .get(*field_idx)
                        .ok_or_else(|| invalid("E-IR-FIELD", "FieldPtr union field out of bounds"))?
                        .ty
                }
                _ => {
                    return Err(invalid(
                        "E-IR-TYPE",
                        "FieldPtr target must be pointer to struct or union",
                    ));
                }
            };
            if field_ty != out_target {
                return Err(invalid(
                    "E-IR-TYPE",
                    "FieldPtr output pointer target does not match field type",
                ));
            }
            pop_expect(stack, *ptr_ty)?;
            stack.push(*out_ptr_ty);
        }
        _ => return Ok(false),
    }
    Ok(true)
}

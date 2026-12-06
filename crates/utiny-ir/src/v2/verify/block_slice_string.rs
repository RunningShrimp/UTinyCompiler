use utiny_core::diagnostic::DiagnosticResult;

use super::helpers::*;
use crate::v2::inst::*;
use crate::v2::types::*;

pub(super) fn verify_slice_string_ops(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::SliceMakeAt {
            slice_ty,
            has_cap,
            source,
        } => {
            check_span(source)?;
            if !matches!(require_type(table, *slice_ty)?, TypeKind::Slice { .. }) {
                return Err(invalid("E-IR-TYPE", "SliceMakeAt requires a Slice TypeId"));
            }
            if *has_cap {
                pop_any_int(stack, table)?;
            }
            pop_any_int(stack, table)?;
            stack.push(*slice_ty);
        }
        InstructionV2::SliceSubAt {
            slice_ty,
            has_max,
            source,
        } => {
            check_span(source)?;
            if !matches!(require_type(table, *slice_ty)?, TypeKind::Slice { .. }) {
                return Err(invalid("E-IR-TYPE", "SliceSubAt requires a Slice TypeId"));
            }
            if *has_max {
                pop_any_int(stack, table)?;
            }
            pop_any_int(stack, table)?;
            pop_any_int(stack, table)?;
            pop_expect(stack, *slice_ty)?;
            stack.push(*slice_ty);
        }
        InstructionV2::SliceLen(slice_ty) | InstructionV2::SliceCap(slice_ty) => {
            if !matches!(require_type(table, *slice_ty)?, TypeKind::Slice { .. }) {
                return Err(invalid("E-IR-TYPE", "SliceLen/Cap requires a Slice TypeId"));
            }
            pop_expect(stack, *slice_ty)?;
            stack.push(table.i64_id());
        }
        InstructionV2::SliceGetAt { slice_ty, source } => {
            check_span(source)?;
            let TypeKind::Slice { elem } = *require_type(table, *slice_ty)? else {
                return Err(invalid("E-IR-TYPE", "SliceGetAt requires a Slice TypeId"));
            };
            pop_any_int(stack, table)?;
            pop_expect(stack, *slice_ty)?;
            stack.push(elem);
        }
        InstructionV2::SliceSetAt { slice_ty, source } => {
            check_span(source)?;
            let TypeKind::Slice { elem } = *require_type(table, *slice_ty)? else {
                return Err(invalid("E-IR-TYPE", "SliceSetAt requires a Slice TypeId"));
            };
            pop_expect(stack, elem)?;
            pop_any_int(stack, table)?;
            pop_expect(stack, *slice_ty)?;
        }
        InstructionV2::SliceAppendAt { slice_ty, source } => {
            check_span(source)?;
            let TypeKind::Slice { elem } = *require_type(table, *slice_ty)? else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "SliceAppendAt requires a Slice TypeId",
                ));
            };
            pop_expect(stack, elem)?;
            pop_expect(stack, *slice_ty)?;
            stack.push(*slice_ty);
        }
        InstructionV2::SliceCopyAt { slice_ty, source } => {
            check_span(source)?;
            if !matches!(require_type(table, *slice_ty)?, TypeKind::Slice { .. }) {
                return Err(invalid("E-IR-TYPE", "SliceCopyAt requires a Slice TypeId"));
            }
            pop_expect(stack, *slice_ty)?;
            pop_expect(stack, *slice_ty)?;
            stack.push(table.i64_id());
        }
        InstructionV2::StringLen => {
            pop_expect(stack, table.string_id())?;
            stack.push(table.i64_id());
        }
        InstructionV2::StringIndexAt { source } => {
            check_span(source)?;
            pop_any_int(stack, table)?;
            pop_expect(stack, table.string_id())?;
            stack.push(table.u8_id());
        }
        InstructionV2::StringSliceAt { source } => {
            check_span(source)?;
            pop_any_int(stack, table)?;
            pop_any_int(stack, table)?;
            pop_expect(stack, table.string_id())?;
            stack.push(table.string_id());
        }
        InstructionV2::StringConcatAt { source } => {
            check_span(source)?;
            pop_expect(stack, table.string_id())?;
            pop_expect(stack, table.string_id())?;
            stack.push(table.string_id());
        }
        InstructionV2::IntOpAt { ty, op, source, .. } => {
            check_span(source)?;
            if !matches!(require_type(table, *ty)?, TypeKind::Int { .. }) {
                return Err(invalid("E-IR-TYPE", "IntOpAt requires an integer TypeId"));
            }
            match op {
                IntOp::Neg | IntOp::BitNot => pop_expect(stack, *ty)?,
                IntOp::Shl | IntOp::Shr => {
                    pop_any_int(stack, table)?;
                    pop_expect(stack, *ty)?;
                }
                _ => {
                    pop_expect(stack, *ty)?;
                    pop_expect(stack, *ty)?;
                }
            }
            stack.push(*ty);
        }
        InstructionV2::FloatOpAt { ty, op, source } => {
            check_span(source)?;
            if !matches!(require_type(table, *ty)?, TypeKind::Float { .. }) {
                return Err(invalid("E-IR-TYPE", "FloatOpAt requires a float TypeId"));
            }
            pop_expect(stack, *ty)?;
            if *op != FloatOp::Neg {
                pop_expect(stack, *ty)?;
            }
            stack.push(*ty);
        }
        _ => return Ok(false),
    }
    Ok(true)
}

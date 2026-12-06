use utiny_core::diagnostic::DiagnosticResult;

use super::helpers::*;
use crate::v2::inst::*;
use crate::v2::types::*;

pub(super) fn verify_builtins(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::BuiltinAt { op, aux_ty, source } => {
            check_span(source)?;
            match op {
                StdlibBuiltinOp::WriteStdoutByte => {
                    pop_expect(stack, table.i32_id())?;
                    stack.push(table.i32_id());
                }
                StdlibBuiltinOp::WriteStdoutStr | StdlibBuiltinOp::WriteStderrStr => {
                    pop_expect(stack, table.string_id())?;
                    stack.push(table.i64_id());
                }
                StdlibBuiltinOp::AllocBytes => {
                    let ptr_ty = aux_ty.ok_or_else(|| {
                        invalid("E-IR-TYPE", "AllocBytes requires pointer aux_ty")
                    })?;
                    if !matches!(require_type(table, ptr_ty)?, TypeKind::Pointer { .. }) {
                        return Err(invalid("E-IR-TYPE", "AllocBytes aux_ty must be Pointer"));
                    }
                    pop_any_int(stack, table)?;
                    stack.push(ptr_ty);
                }
                StdlibBuiltinOp::ReallocBytes => {
                    let ptr_ty = aux_ty.ok_or_else(|| {
                        invalid("E-IR-TYPE", "ReallocBytes requires pointer aux_ty")
                    })?;
                    if !matches!(require_type(table, ptr_ty)?, TypeKind::Pointer { .. }) {
                        return Err(invalid("E-IR-TYPE", "ReallocBytes aux_ty must be Pointer"));
                    }
                    pop_any_int(stack, table)?;
                    pop_expect(stack, ptr_ty)?;
                    stack.push(ptr_ty);
                }
                StdlibBuiltinOp::FreeBytes => {
                    let ptr_ty = aux_ty
                        .ok_or_else(|| invalid("E-IR-TYPE", "FreeBytes requires pointer aux_ty"))?;
                    if !matches!(require_type(table, ptr_ty)?, TypeKind::Pointer { .. }) {
                        return Err(invalid("E-IR-TYPE", "FreeBytes aux_ty must be Pointer"));
                    }
                    pop_expect(stack, ptr_ty)?;
                }
                StdlibBuiltinOp::MemCopy => {
                    let dst_ty = aux_ty
                        .ok_or_else(|| invalid("E-IR-TYPE", "MemCopy requires pointer aux_ty"))?;
                    if !matches!(require_type(table, dst_ty)?, TypeKind::Pointer { .. }) {
                        return Err(invalid("E-IR-TYPE", "MemCopy aux_ty must be Pointer"));
                    }
                    pop_any_int(stack, table)?;
                    let src_ty = stack.pop().ok_or_else(stack_err)?;
                    if !matches!(require_type(table, src_ty)?, TypeKind::Pointer { .. }) {
                        return Err(invalid("E-IR-TYPE", "MemCopy src operand must be Pointer"));
                    }
                    pop_expect(stack, dst_ty)?;
                    stack.push(dst_ty);
                }
                StdlibBuiltinOp::MathSqrt
                | StdlibBuiltinOp::MathFloor
                | StdlibBuiltinOp::MathCeil
                | StdlibBuiltinOp::MathFabs
                | StdlibBuiltinOp::MathSin
                | StdlibBuiltinOp::MathCos
                | StdlibBuiltinOp::MathLog
                | StdlibBuiltinOp::MathExp
                | StdlibBuiltinOp::MathTan
                | StdlibBuiltinOp::MathRound
                | StdlibBuiltinOp::MathTrunc => {
                    pop_expect(stack, table.f64_id())?;
                    stack.push(table.f64_id());
                }
                StdlibBuiltinOp::MathPow
                | StdlibBuiltinOp::MathFmod
                | StdlibBuiltinOp::MathAtan2 => {
                    pop_expect(stack, table.f64_id())?;
                    pop_expect(stack, table.f64_id())?;
                    stack.push(table.f64_id());
                }
                StdlibBuiltinOp::FormatI64 => {
                    pop_expect(stack, table.i64_id())?;
                    stack.push(table.string_id());
                }
                StdlibBuiltinOp::FormatU64 => {
                    pop_expect(stack, table.u64_id())?;
                    stack.push(table.string_id());
                }
                StdlibBuiltinOp::FormatF64 => {
                    pop_expect(stack, table.f64_id())?;
                    stack.push(table.string_id());
                }
                StdlibBuiltinOp::FormatF64Prec => {
                    pop_expect(stack, table.i32_id())?;
                    pop_expect(stack, table.f64_id())?;
                    stack.push(table.string_id());
                }
                StdlibBuiltinOp::ParseI64 => {
                    pop_expect(stack, table.string_id())?;
                    stack.push(table.i64_id());
                    stack.push(table.bool_id());
                }
                StdlibBuiltinOp::ParseF64 => {
                    pop_expect(stack, table.string_id())?;
                    stack.push(table.f64_id());
                    stack.push(table.bool_id());
                }
                StdlibBuiltinOp::Utf8CharLen => {
                    pop_expect(stack, table.string_id())?;
                    stack.push(table.i64_id());
                }
                StdlibBuiltinOp::Utf8DecodeChar => {
                    pop_expect(stack, table.i64_id())?;
                    pop_expect(stack, table.string_id())?;
                    stack.push(table.u32_id());
                    stack.push(table.i64_id());
                }
                StdlibBuiltinOp::Utf8EncodeChar => {
                    pop_expect(stack, table.u32_id())?;
                    stack.push(table.string_id());
                }
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

use utiny_core::diagnostic::DiagnosticResult;

use super::helpers::*;
use crate::v2::inst::*;
use crate::v2::types::*;

pub(super) fn verify_channels(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
    functions: &[FunctionIrV2],
    locals: &[Option<TypeId>],
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::ChanMakeAt { chan_ty, source } => {
            check_span(source)?;
            let TypeKind::Chan { dir, .. } = *require_type(table, table.unwrap_named(*chan_ty))?
            else {
                return Err(invalid("E-IR-TYPE", "ChanMakeAt requires a Chan TypeId"));
            };
            if dir != ChanDir::Both {
                return Err(invalid(
                    "E-IR-CHAN-DIR",
                    "ChanMakeAt requires a bidirectional Chan TypeId",
                ));
            }
            pop_any_int(stack, table)?;
            stack.push(*chan_ty);
        }
        InstructionV2::ChanSendAt { chan_ty, source } => {
            check_span(source)?;
            let TypeKind::Chan { elem, dir } = *require_type(table, table.unwrap_named(*chan_ty))?
            else {
                return Err(invalid("E-IR-TYPE", "ChanSendAt requires a Chan TypeId"));
            };
            if dir == ChanDir::RecvOnly {
                return Err(invalid(
                    "E-IR-CHAN-DIR",
                    "cannot send on a receive-only channel",
                ));
            }
            pop_expect(stack, elem)?;
            pop_expect(stack, *chan_ty)?;
        }
        InstructionV2::ChanRecvAt {
            chan_ty,
            checked,
            source,
        } => {
            check_span(source)?;
            let TypeKind::Chan { elem, dir } = *require_type(table, table.unwrap_named(*chan_ty))?
            else {
                return Err(invalid("E-IR-TYPE", "ChanRecvAt requires a Chan TypeId"));
            };
            if dir == ChanDir::SendOnly {
                return Err(invalid(
                    "E-IR-CHAN-DIR",
                    "cannot receive from a send-only channel",
                ));
            }
            pop_expect(stack, *chan_ty)?;
            stack.push(elem);
            if *checked {
                stack.push(table.bool_id());
            }
        }
        InstructionV2::ChanCloseAt { chan_ty, source } => {
            check_span(source)?;
            let TypeKind::Chan { dir, .. } = *require_type(table, table.unwrap_named(*chan_ty))?
            else {
                return Err(invalid("E-IR-TYPE", "ChanCloseAt requires a Chan TypeId"));
            };
            if dir == ChanDir::RecvOnly {
                return Err(invalid(
                    "E-IR-CHAN-DIR",
                    "cannot close a receive-only channel",
                ));
            }
            pop_expect(stack, *chan_ty)?;
        }
        InstructionV2::ChanLen(chan_ty) | InstructionV2::ChanCap(chan_ty) => {
            let TypeKind::Chan { .. } = *require_type(table, table.unwrap_named(*chan_ty))? else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "ChanLen/ChanCap requires a Chan TypeId",
                ));
            };
            pop_expect(stack, *chan_ty)?;
            stack.push(table.i64_id());
        }
        InstructionV2::SpawnGoroutineDirect { function, source } => {
            check_span(source)?;
            let callee = functions
                .get(*function)
                .ok_or_else(|| invalid("E-IR-CALL", "goroutine refers to a missing function"))?;
            for &param_ty in callee.params.iter().rev() {
                pop_expect(stack, param_ty)?;
            }
        }
        InstructionV2::SpawnGoroutineIndirect { func_ty, source } => {
            check_span(source)?;
            let TypeKind::Func { params, .. } = require_type(table, table.unwrap_named(*func_ty))?
            else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "SpawnGoroutineIndirect requires a Func TypeId",
                ));
            };
            for &p in params.iter().rev() {
                pop_expect(stack, p)?;
            }
            pop_expect(stack, *func_ty)?;
        }
        InstructionV2::SelectAt { cases, source, .. } => {
            check_span(source)?;
            for c in cases.iter().rev() {
                match c {
                    SelectCaseOp::Send { chan_ty } => {
                        let TypeKind::Chan { elem, dir } =
                            *require_type(table, table.unwrap_named(*chan_ty))?
                        else {
                            return Err(invalid(
                                "E-IR-TYPE",
                                "SelectAt Send requires a Chan TypeId",
                            ));
                        };
                        if dir == ChanDir::RecvOnly {
                            return Err(invalid(
                                "E-IR-CHAN-DIR",
                                "SelectAt cannot send on a receive-only channel",
                            ));
                        }
                        pop_expect(stack, elem)?;
                        pop_expect(stack, *chan_ty)?;
                    }
                    SelectCaseOp::Recv {
                        chan_ty,
                        dst_slot,
                        ok_slot,
                    } => {
                        let TypeKind::Chan { elem, dir } =
                            *require_type(table, table.unwrap_named(*chan_ty))?
                        else {
                            return Err(invalid(
                                "E-IR-TYPE",
                                "SelectAt Recv requires a Chan TypeId",
                            ));
                        };
                        if dir == ChanDir::SendOnly {
                            return Err(invalid(
                                "E-IR-CHAN-DIR",
                                "SelectAt cannot receive from a send-only channel",
                            ));
                        }
                        if let Some(ds) = dst_slot {
                            if local_type(locals, *ds)? != elem {
                                return Err(invalid(
                                    "E-IR-TYPE",
                                    "SelectAt dst_slot type does not match channel elem type",
                                ));
                            }
                        }
                        if let Some(os) = ok_slot {
                            if local_type(locals, *os)? != table.bool_id() {
                                return Err(invalid(
                                    "E-IR-TYPE",
                                    "SelectAt ok_slot type must be bool",
                                ));
                            }
                        }
                        pop_expect(stack, *chan_ty)?;
                    }
                }
            }
            stack.push(table.i64_id());
        }
        _ => return Ok(false),
    }
    Ok(true)
}

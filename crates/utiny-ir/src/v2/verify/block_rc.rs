use utiny_core::diagnostic::DiagnosticResult;

use super::helpers::*;
use crate::v2::inst::*;
use crate::v2::types::*;

pub(super) fn verify_rc_refcell(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::RcNewAt { rc_ty, source, .. } => {
            check_span(source)?;
            let resolved = table.unwrap_named(*rc_ty);
            let TypeKind::Rc { elem } = *require_type(table, resolved)? else {
                return Err(invalid("E-IR-RC", "RcNewAt requires Rc TypeId"));
            };
            pop_expect(stack, elem)?;
            stack.push(*rc_ty);
        }
        InstructionV2::RcClone { rc_ty } => {
            let resolved = table.unwrap_named(*rc_ty);
            if !matches!(require_type(table, resolved)?, TypeKind::Rc { .. }) {
                return Err(invalid("E-IR-RC", "RcClone requires Rc TypeId"));
            }
            pop_expect(stack, *rc_ty)?;
            stack.push(*rc_ty);
        }
        InstructionV2::RcDropAt { rc_ty, source } => {
            check_span(source)?;
            let resolved = table.unwrap_named(*rc_ty);
            if !matches!(require_type(table, resolved)?, TypeKind::Rc { .. }) {
                return Err(invalid("E-IR-RC", "RcDropAt requires Rc TypeId"));
            }
            pop_expect(stack, *rc_ty)?;
        }
        InstructionV2::RcDerefAt { rc_ty, source } => {
            check_span(source)?;
            let resolved = table.unwrap_named(*rc_ty);
            let TypeKind::Rc { elem } = *require_type(table, resolved)? else {
                return Err(invalid("E-IR-RC", "RcDerefAt requires Rc TypeId"));
            };
            pop_expect(stack, *rc_ty)?;
            stack.push(elem);
        }
        InstructionV2::RcAsPtrAt {
            rc_ty,
            out_ptr_ty,
            source,
        } => {
            check_span(source)?;
            let resolved = table.unwrap_named(*rc_ty);
            let TypeKind::Rc { elem } = *require_type(table, resolved)? else {
                return Err(invalid("E-IR-RC", "RcAsPtrAt requires Rc TypeId"));
            };
            let TypeKind::Pointer { target, .. } =
                *require_type(table, table.unwrap_named(*out_ptr_ty))?
            else {
                return Err(invalid("E-IR-RC", "RcAsPtrAt out_ptr_ty must be Pointer"));
            };
            if target != elem {
                return Err(invalid(
                    "E-IR-RC",
                    "RcAsPtrAt pointer target must match Rc element type",
                ));
            }
            pop_expect(stack, *rc_ty)?;
            stack.push(*out_ptr_ty);
        }
        InstructionV2::RcStrongCount { rc_ty } => {
            let resolved = table.unwrap_named(*rc_ty);
            if !matches!(require_type(table, resolved)?, TypeKind::Rc { .. }) {
                return Err(invalid("E-IR-RC", "RcStrongCount requires Rc TypeId"));
            }
            pop_expect(stack, *rc_ty)?;
            stack.push(table.u64_id());
        }
        InstructionV2::RefCellNewAt { cell_ty, source } => {
            check_span(source)?;
            let resolved = table.unwrap_named(*cell_ty);
            let TypeKind::RefCell { elem } = *require_type(table, resolved)? else {
                return Err(invalid(
                    "E-IR-REFCELL",
                    "RefCellNewAt requires RefCell TypeId",
                ));
            };
            pop_expect(stack, elem)?;
            stack.push(*cell_ty);
        }
        InstructionV2::RefCellBorrowAt {
            cell_ty,
            ptr_ty,
            mutable,
            source,
        } => {
            check_span(source)?;
            let resolved = table.unwrap_named(*cell_ty);
            let TypeKind::RefCell { elem } = *require_type(table, resolved)? else {
                return Err(invalid(
                    "E-IR-REFCELL",
                    "RefCellBorrowAt requires RefCell TypeId",
                ));
            };
            let TypeKind::Pointer {
                target, qualifiers, ..
            } = *require_type(table, table.unwrap_named(*ptr_ty))?
            else {
                return Err(invalid(
                    "E-IR-REFCELL",
                    "RefCellBorrowAt ptr_ty must be Pointer",
                ));
            };
            if target != elem {
                return Err(invalid(
                    "E-IR-REFCELL",
                    "RefCellBorrowAt pointer target must match RefCell element type",
                ));
            }
            if *mutable && qualifiers.is_const {
                return Err(invalid(
                    "E-IR-REFCELL",
                    "mutable RefCell borrow cannot return a const pointer",
                ));
            }
            pop_expect(stack, *cell_ty)?;
            stack.push(*ptr_ty);
        }
        InstructionV2::RefCellReleaseAt {
            cell_ty, source, ..
        } => {
            check_span(source)?;
            let resolved = table.unwrap_named(*cell_ty);
            if !matches!(require_type(table, resolved)?, TypeKind::RefCell { .. }) {
                return Err(invalid(
                    "E-IR-REFCELL",
                    "RefCellReleaseAt requires RefCell TypeId",
                ));
            }
            pop_expect(stack, *cell_ty)?;
        }
        InstructionV2::Drop => {
            stack.pop().ok_or_else(stack_err)?;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

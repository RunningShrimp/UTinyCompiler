use utiny_core::diagnostic::DiagnosticResult;

use super::helpers::*;
use crate::v2::inst::*;
use crate::v2::types::*;

pub(super) fn verify_maps(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::MapMake { map_ty } => {
            let TypeKind::Map { .. } = require_type(table, table.unwrap_named(*map_ty))? else {
                return Err(invalid("E-IR-TYPE", "MapMake requires a Map TypeId"));
            };
            stack.push(*map_ty);
        }
        InstructionV2::MapGetAt { map_ty, source } => {
            check_span(source)?;
            let TypeKind::Map { key, value } = *require_type(table, table.unwrap_named(*map_ty))?
            else {
                return Err(invalid("E-IR-TYPE", "MapGetAt requires a Map TypeId"));
            };
            pop_expect(stack, key)?;
            pop_expect(stack, *map_ty)?;
            stack.push(value);
            stack.push(table.bool_id());
        }
        InstructionV2::MapSetAt { map_ty, source } => {
            check_span(source)?;
            let TypeKind::Map { key, value } = *require_type(table, table.unwrap_named(*map_ty))?
            else {
                return Err(invalid("E-IR-TYPE", "MapSetAt requires a Map TypeId"));
            };
            pop_expect(stack, value)?;
            pop_expect(stack, key)?;
            pop_expect(stack, *map_ty)?;
        }
        InstructionV2::MapDeleteAt { map_ty, source } => {
            check_span(source)?;
            let TypeKind::Map { key, .. } = *require_type(table, table.unwrap_named(*map_ty))?
            else {
                return Err(invalid("E-IR-TYPE", "MapDeleteAt requires a Map TypeId"));
            };
            pop_expect(stack, key)?;
            pop_expect(stack, *map_ty)?;
        }
        InstructionV2::MapLen(map_ty) => {
            let TypeKind::Map { .. } = require_type(table, table.unwrap_named(*map_ty))? else {
                return Err(invalid("E-IR-TYPE", "MapLen requires a Map TypeId"));
            };
            pop_expect(stack, *map_ty)?;
            stack.push(table.i64_id());
        }
        InstructionV2::MapEntriesAt {
            map_ty,
            keys_slice_ty,
            vals_slice_ty,
            source,
        } => {
            check_span(source)?;
            let TypeKind::Map { key, value } = *require_type(table, table.unwrap_named(*map_ty))?
            else {
                return Err(invalid("E-IR-TYPE", "MapEntriesAt requires a Map TypeId"));
            };
            let TypeKind::Slice { elem: ke } = *require_type(table, *keys_slice_ty)? else {
                return Err(invalid("E-IR-TYPE", "MapEntriesAt keys must be Slice"));
            };
            let TypeKind::Slice { elem: ve } = *require_type(table, *vals_slice_ty)? else {
                return Err(invalid("E-IR-TYPE", "MapEntriesAt vals must be Slice"));
            };
            if ke != key || ve != value {
                return Err(invalid(
                    "E-IR-TYPE",
                    "MapEntriesAt slice element types do not match map key/value",
                ));
            }
            pop_expect(stack, *map_ty)?;
            stack.push(*keys_slice_ty);
            stack.push(*vals_slice_ty);
        }
        _ => return Ok(false),
    }
    Ok(true)
}

use utiny_base::diagnostic::DiagnosticResult;
use utiny_base::numerics::BigInt;

use super::helpers::*;
use crate::v2::inst::*;
use crate::v2::types::*;

const MAX_BIGINT_BITS: usize = 65_536;

pub(super) fn verify_enum_dyn(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::SliceFromArrayPtr {
            slice_ty,
            array_ptr_ty,
        } => {
            let TypeKind::Slice { elem: s_elem } =
                *require_type(table, table.unwrap_named(*slice_ty))?
            else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "SliceFromArrayPtr requires Slice TypeId",
                ));
            };
            let TypeKind::Pointer { target, .. } =
                *require_type(table, table.unwrap_named(*array_ptr_ty))?
            else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "SliceFromArrayPtr requires Pointer TypeId",
                ));
            };
            let TypeKind::Array { elem: a_elem, .. } =
                *require_type(table, table.unwrap_named(target))?
            else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "SliceFromArrayPtr pointer must point to Array TypeId",
                ));
            };
            if s_elem != a_elem {
                return Err(invalid(
                    "E-IR-TYPE",
                    "SliceFromArrayPtr slice and array element types must match",
                ));
            }
            pop_expect(stack, *array_ptr_ty)?;
            stack.push(*slice_ty);
        }
        InstructionV2::MakeTaggedEnum { ty, variant_idx } => {
            let resolved = table.unwrap_named(*ty);
            let TypeKind::TaggedEnum { variants, .. } = require_type(table, resolved)? else {
                return Err(invalid(
                    "E-IR-TAGGED-ENUM",
                    "MakeTaggedEnum requires TaggedEnum TypeId",
                ));
            };
            let variant = variants.get(*variant_idx).ok_or_else(|| {
                invalid(
                    "E-IR-TAGGED-ENUM",
                    "MakeTaggedEnum variant_idx out of bounds",
                )
            })?;
            for &pty in variant.payload.iter().rev() {
                pop_expect(stack, pty)?;
            }
            stack.push(*ty);
        }
        InstructionV2::TaggedEnumTag { ty } => {
            let resolved = table.unwrap_named(*ty);
            if !matches!(require_type(table, resolved)?, TypeKind::TaggedEnum { .. }) {
                return Err(invalid(
                    "E-IR-TAGGED-ENUM",
                    "TaggedEnumTag requires TaggedEnum TypeId",
                ));
            }
            pop_expect(stack, *ty)?;
            stack.push(table.u32_id());
        }
        InstructionV2::TaggedEnumPayloadAt {
            ty,
            variant_idx,
            field_idx,
            source,
        } => {
            check_span(source)?;
            let resolved = table.unwrap_named(*ty);
            let TypeKind::TaggedEnum { variants, .. } = require_type(table, resolved)? else {
                return Err(invalid(
                    "E-IR-TAGGED-ENUM",
                    "TaggedEnumPayloadAt requires TaggedEnum TypeId",
                ));
            };
            let variant = variants.get(*variant_idx).ok_or_else(|| {
                invalid(
                    "E-IR-TAGGED-ENUM",
                    "TaggedEnumPayloadAt variant_idx out of bounds",
                )
            })?;
            let field_ty = *variant.payload.get(*field_idx).ok_or_else(|| {
                invalid(
                    "E-IR-TAGGED-ENUM",
                    "TaggedEnumPayloadAt field_idx out of bounds",
                )
            })?;
            pop_expect(stack, *ty)?;
            stack.push(field_ty);
        }
        InstructionV2::DynBox { from_ty } => {
            let dyn_ty = find_dyn_type_id(table)?;
            let resolved = table.unwrap_named(*from_ty);
            let kind = require_type(table, resolved)?;
            if !matches!(
                kind,
                TypeKind::Bool
                    | TypeKind::Int { .. }
                    | TypeKind::Float { .. }
                    | TypeKind::Complex { .. }
                    | TypeKind::String
                    | TypeKind::Func { .. }
                    | TypeKind::DynValue
            ) {
                return Err(invalid(
                    "E-IR-DYN",
                    "DynBox does not support boxing this TypeId",
                ));
            }
            pop_expect(stack, *from_ty)?;
            stack.push(dyn_ty);
        }
        InstructionV2::DynUnboxAt { to_ty, source } => {
            check_span(source)?;
            let resolved = table.unwrap_named(*to_ty);
            let kind = require_type(table, resolved)?;
            if !matches!(
                kind,
                TypeKind::Bool
                    | TypeKind::Int { .. }
                    | TypeKind::Float { .. }
                    | TypeKind::Complex { .. }
                    | TypeKind::String
                    | TypeKind::Func { .. }
            ) {
                return Err(invalid(
                    "E-IR-DYN",
                    "DynUnboxAt does not support unboxing to this TypeId",
                ));
            }
            pop_dyn(stack, table)?;
            stack.push(*to_ty);
        }
        InstructionV2::DynConst { lit } => {
            let dyn_ty = find_dyn_type_id(table)?;
            if let DynLiteral::BigInt(ref dec) = *lit {
                if BigInt::parse_decimal_checked(dec, MAX_BIGINT_BITS).is_none() {
                    return Err(invalid(
                        "E-IR-DYN",
                        "DynConst BigInt literal is not a valid decimal integer or exceeds bit budget",
                    ));
                }
            }
            stack.push(dyn_ty);
        }
        InstructionV2::DynUnaryAt { op, source } => {
            check_span(source)?;
            let dyn_ty = find_dyn_type_id(table)?;
            pop_dyn(stack, table)?;
            match op {
                DynUnaryOp::Neg
                | DynUnaryOp::Pos
                | DynUnaryOp::BitNot
                | DynUnaryOp::Not
                | DynUnaryOp::Clone => stack.push(dyn_ty),
                DynUnaryOp::Truthy => stack.push(table.bool_id()),
                DynUnaryOp::TypeTag => stack.push(table.i32_id()),
                DynUnaryOp::Len => stack.push(table.i64_id()),
                DynUnaryOp::ToStr | DynUnaryOp::Repr => stack.push(table.string_id()),
            }
        }
        InstructionV2::DynBinaryAt { op, source } => {
            check_span(source)?;
            let dyn_ty = find_dyn_type_id(table)?;
            pop_dyn(stack, table)?;
            pop_dyn(stack, table)?;
            match op {
                DynBinaryOp::Eq
                | DynBinaryOp::Ne
                | DynBinaryOp::Lt
                | DynBinaryOp::Le
                | DynBinaryOp::Gt
                | DynBinaryOp::Ge
                | DynBinaryOp::Is
                | DynBinaryOp::Contains => stack.push(table.bool_id()),
                _ => stack.push(dyn_ty),
            }
        }
        InstructionV2::DynContainerAt { op, arity, source } => {
            check_span(source)?;
            let dyn_ty = find_dyn_type_id(table)?;
            let (pop_count, push_ty): (usize, Option<TypeId>) = match op {
                DynContainerOp::MakeTuple | DynContainerOp::MakeList | DynContainerOp::MakeSet => {
                    (*arity, Some(dyn_ty))
                }
                DynContainerOp::MakeDict => {
                    let pops = arity
                        .checked_mul(2)
                        .ok_or_else(|| invalid("E-IR-DYN", "MakeDict arity overflow"))?;
                    (pops, Some(dyn_ty))
                }
                DynContainerOp::MakeObject { .. } => {
                    if *arity != 0 {
                        return Err(invalid("E-IR-DYN", "MakeObject requires arity 0"));
                    }
                    (0, Some(dyn_ty))
                }
                DynContainerOp::ListPush
                | DynContainerOp::ListExtend
                | DynContainerOp::ListRemove
                | DynContainerOp::DelItem
                | DynContainerOp::DictUpdate
                | DynContainerOp::SetAdd
                | DynContainerOp::SetDiscard
                | DynContainerOp::ObjDelAttr => (2, None),
                DynContainerOp::ListPop
                | DynContainerOp::DictKeys
                | DynContainerOp::DictValues
                | DynContainerOp::DictItems
                | DynContainerOp::ObjAttrsDict => (1, Some(dyn_ty)),
                DynContainerOp::ListInsert
                | DynContainerOp::SetItem
                | DynContainerOp::ObjSetAttr => (3, None),
                DynContainerOp::ListReverse | DynContainerOp::ListSort => (1, None),
                DynContainerOp::SliceGet => (4, Some(dyn_ty)),
                DynContainerOp::SliceSet => (5, None),
                DynContainerOp::DictGetDefault | DynContainerOp::DictPop => (3, Some(dyn_ty)),
                DynContainerOp::SetUnion
                | DynContainerOp::SetInter
                | DynContainerOp::SetDiff
                | DynContainerOp::ObjGetAttr => (2, Some(dyn_ty)),
                DynContainerOp::ObjClassId => (1, Some(table.i64_id())),
                DynContainerOp::ObjHasAttr => (2, Some(table.bool_id())),
                DynContainerOp::CallDyn => {
                    let pops = arity
                        .checked_add(1)
                        .ok_or_else(|| invalid("E-IR-DYN", "CallDyn arity overflow"))?;
                    (pops, Some(dyn_ty))
                }
            };
            for _ in 0..pop_count {
                pop_dyn(stack, table)?;
            }
            if let Some(out_ty) = push_ty {
                stack.push(out_ty);
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

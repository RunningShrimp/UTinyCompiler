use super::*;

pub(super) fn relocate_runtime(
    inst: &InstructionV2,
    rt: impl Fn(TypeId) -> TypeId,
) -> Option<InstructionV2> {
    Some(match inst.clone() {
        InstructionV2::BuiltinAt { op, aux_ty, source } => InstructionV2::BuiltinAt {
            op,
            aux_ty: aux_ty.map(&rt),
            source,
        },
        InstructionV2::DeferPush {
            func_ty,
            recover_block,
        } => InstructionV2::DeferPush {
            func_ty: rt(func_ty),
            recover_block,
        },
        InstructionV2::DeferRun { source } => InstructionV2::DeferRun { source },
        InstructionV2::PanicAt { any_ty, source } => InstructionV2::PanicAt {
            any_ty: rt(any_ty),
            source,
        },
        InstructionV2::Recover { any_ty } => InstructionV2::Recover { any_ty: rt(any_ty) },
        InstructionV2::MakeTaggedEnum { ty, variant_idx } => InstructionV2::MakeTaggedEnum {
            ty: rt(ty),
            variant_idx,
        },
        InstructionV2::TaggedEnumTag { ty } => InstructionV2::TaggedEnumTag { ty: rt(ty) },
        InstructionV2::TaggedEnumPayloadAt {
            ty,
            variant_idx,
            field_idx,
            source,
        } => InstructionV2::TaggedEnumPayloadAt {
            ty: rt(ty),
            variant_idx,
            field_idx,
            source,
        },
        InstructionV2::DynBox { from_ty } => InstructionV2::DynBox {
            from_ty: rt(from_ty),
        },
        InstructionV2::DynUnboxAt { to_ty, source } => InstructionV2::DynUnboxAt {
            to_ty: rt(to_ty),
            source,
        },
        InstructionV2::CleanupPush { func_ty } => InstructionV2::CleanupPush {
            func_ty: rt(func_ty),
        },
        InstructionV2::TryPush {
            catch_block,
            exc_ty,
        } => InstructionV2::TryPush {
            catch_block,
            exc_ty: rt(exc_ty),
        },
        InstructionV2::ThrowAt { exc_ty, source } => InstructionV2::ThrowAt {
            exc_ty: rt(exc_ty),
            source,
        },
        InstructionV2::CatchValue { exc_ty } => InstructionV2::CatchValue { exc_ty: rt(exc_ty) },
        InstructionV2::RcNewAt {
            rc_ty,
            mutable,
            source,
        } => InstructionV2::RcNewAt {
            rc_ty: rt(rc_ty),
            mutable,
            source,
        },
        InstructionV2::RcClone { rc_ty } => InstructionV2::RcClone { rc_ty: rt(rc_ty) },
        InstructionV2::RcDropAt { rc_ty, source } => InstructionV2::RcDropAt {
            rc_ty: rt(rc_ty),
            source,
        },
        InstructionV2::RcDerefAt { rc_ty, source } => InstructionV2::RcDerefAt {
            rc_ty: rt(rc_ty),
            source,
        },
        InstructionV2::RcAsPtrAt {
            rc_ty,
            out_ptr_ty,
            source,
        } => InstructionV2::RcAsPtrAt {
            rc_ty: rt(rc_ty),
            out_ptr_ty: rt(out_ptr_ty),
            source,
        },
        InstructionV2::RcStrongCount { rc_ty } => InstructionV2::RcStrongCount { rc_ty: rt(rc_ty) },
        InstructionV2::RefCellNewAt { cell_ty, source } => InstructionV2::RefCellNewAt {
            cell_ty: rt(cell_ty),
            source,
        },
        InstructionV2::RefCellBorrowAt {
            cell_ty,
            ptr_ty,
            mutable,
            source,
        } => InstructionV2::RefCellBorrowAt {
            cell_ty: rt(cell_ty),
            ptr_ty: rt(ptr_ty),
            mutable,
            source,
        },
        InstructionV2::RefCellReleaseAt {
            cell_ty,
            mutable,
            source,
        } => InstructionV2::RefCellReleaseAt {
            cell_ty: rt(cell_ty),
            mutable,
            source,
        },
        _ => return None,
    })
}

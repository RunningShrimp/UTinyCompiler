use super::*;

pub(super) fn relocate_memory(
    inst: &InstructionV2,
    rt: impl Fn(TypeId) -> TypeId,
) -> Option<InstructionV2> {
    Some(match inst.clone() {
        InstructionV2::StackAllocAt {
            ptr_ty,
            count_on_stack,
            readonly,
            source,
        } => InstructionV2::StackAllocAt {
            ptr_ty: rt(ptr_ty),
            count_on_stack,
            readonly,
            source,
        },
        InstructionV2::HeapAllocAt {
            ptr_ty,
            count_on_stack,
            source,
        } => InstructionV2::HeapAllocAt {
            ptr_ty: rt(ptr_ty),
            count_on_stack,
            source,
        },
        InstructionV2::GlobalCell {
            name,
            ptr_ty,
            source,
        } => InstructionV2::GlobalCell {
            name,
            ptr_ty: rt(ptr_ty),
            source,
        },
        InstructionV2::HeapFreeAt { ptr_ty, source } => InstructionV2::HeapFreeAt {
            ptr_ty: rt(ptr_ty),
            source,
        },
        InstructionV2::MarkReadonly { ptr_ty } => {
            InstructionV2::MarkReadonly { ptr_ty: rt(ptr_ty) }
        }
        InstructionV2::LoadPtrAt {
            ptr_ty,
            volatile,
            atomic,
            source,
        } => InstructionV2::LoadPtrAt {
            ptr_ty: rt(ptr_ty),
            volatile,
            atomic,
            source,
        },
        InstructionV2::StorePtrAt {
            ptr_ty,
            volatile,
            atomic,
            source,
        } => InstructionV2::StorePtrAt {
            ptr_ty: rt(ptr_ty),
            volatile,
            atomic,
            source,
        },
        InstructionV2::PtrAddAt { ptr_ty, source } => InstructionV2::PtrAddAt {
            ptr_ty: rt(ptr_ty),
            source,
        },
        InstructionV2::PtrDiffAt { ptr_ty, source } => InstructionV2::PtrDiffAt {
            ptr_ty: rt(ptr_ty),
            source,
        },
        InstructionV2::FieldPtr {
            ptr_ty,
            field_idx,
            out_ptr_ty,
        } => InstructionV2::FieldPtr {
            ptr_ty: rt(ptr_ty),
            field_idx,
            out_ptr_ty: rt(out_ptr_ty),
        },
        InstructionV2::SliceMakeAt {
            slice_ty,
            has_cap,
            source,
        } => InstructionV2::SliceMakeAt {
            slice_ty: rt(slice_ty),
            has_cap,
            source,
        },
        InstructionV2::SliceSubAt {
            slice_ty,
            has_max,
            source,
        } => InstructionV2::SliceSubAt {
            slice_ty: rt(slice_ty),
            has_max,
            source,
        },
        InstructionV2::SliceLen(ty) => InstructionV2::SliceLen(rt(ty)),
        InstructionV2::SliceCap(ty) => InstructionV2::SliceCap(rt(ty)),
        InstructionV2::SliceGetAt { slice_ty, source } => InstructionV2::SliceGetAt {
            slice_ty: rt(slice_ty),
            source,
        },
        InstructionV2::SliceSetAt { slice_ty, source } => InstructionV2::SliceSetAt {
            slice_ty: rt(slice_ty),
            source,
        },
        InstructionV2::SliceAppendAt { slice_ty, source } => InstructionV2::SliceAppendAt {
            slice_ty: rt(slice_ty),
            source,
        },
        InstructionV2::SliceCopyAt { slice_ty, source } => InstructionV2::SliceCopyAt {
            slice_ty: rt(slice_ty),
            source,
        },
        InstructionV2::SliceFromArrayPtr {
            slice_ty,
            array_ptr_ty,
        } => InstructionV2::SliceFromArrayPtr {
            slice_ty: rt(slice_ty),
            array_ptr_ty: rt(array_ptr_ty),
        },
        _ => return None,
    })
}

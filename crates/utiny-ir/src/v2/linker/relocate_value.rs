use super::*;

pub(super) fn relocate_value(
    inst: &InstructionV2,
    rt: impl Fn(TypeId) -> TypeId,
    fremap: &[usize],
) -> Option<InstructionV2> {
    Some(match inst.clone() {
        InstructionV2::ConstInt { ty, bits } => InstructionV2::ConstInt { ty: rt(ty), bits },
        InstructionV2::ConstFloat { ty, bits } => InstructionV2::ConstFloat { ty: rt(ty), bits },
        InstructionV2::ConstComplex {
            ty,
            re_bits,
            im_bits,
        } => InstructionV2::ConstComplex {
            ty: rt(ty),
            re_bits,
            im_bits,
        },
        InstructionV2::ConstNull(ty) => InstructionV2::ConstNull(rt(ty)),
        InstructionV2::ConstFunc { ty, function } => InstructionV2::ConstFunc {
            ty: rt(ty),
            function: fremap[function],
        },
        InstructionV2::ZeroInit(ty) => InstructionV2::ZeroInit(rt(ty)),
        InstructionV2::Local(slot, ty) => InstructionV2::Local(slot, rt(ty)),
        InstructionV2::MakeArray { ty, len } => InstructionV2::MakeArray { ty: rt(ty), len },
        InstructionV2::MakeStruct { ty } => InstructionV2::MakeStruct { ty: rt(ty) },
        InstructionV2::MakeUnion { ty, field_idx } => InstructionV2::MakeUnion {
            ty: rt(ty),
            field_idx,
        },
        InstructionV2::IndexArrayAt { ty, source } => {
            InstructionV2::IndexArrayAt { ty: rt(ty), source }
        }
        InstructionV2::SetArrayElemAt { ty, source } => {
            InstructionV2::SetArrayElemAt { ty: rt(ty), source }
        }
        InstructionV2::ProjectField { ty, field_idx } => InstructionV2::ProjectField {
            ty: rt(ty),
            field_idx,
        },
        InstructionV2::SetField { ty, field_idx } => InstructionV2::SetField {
            ty: rt(ty),
            field_idx,
        },
        InstructionV2::ReadUnionFieldAt {
            ty,
            field_idx,
            source,
        } => InstructionV2::ReadUnionFieldAt {
            ty: rt(ty),
            field_idx,
            source,
        },
        InstructionV2::WriteUnionFieldAt {
            ty,
            field_idx,
            source,
        } => InstructionV2::WriteUnionFieldAt {
            ty: rt(ty),
            field_idx,
            source,
        },
        InstructionV2::WrapNamed { from, to } => InstructionV2::WrapNamed {
            from: rt(from),
            to: rt(to),
        },
        InstructionV2::UnwrapNamed { from, to } => InstructionV2::UnwrapNamed {
            from: rt(from),
            to: rt(to),
        },
        InstructionV2::MapMake { map_ty } => InstructionV2::MapMake { map_ty: rt(map_ty) },
        InstructionV2::MapGetAt { map_ty, source } => InstructionV2::MapGetAt {
            map_ty: rt(map_ty),
            source,
        },
        InstructionV2::MapSetAt { map_ty, source } => InstructionV2::MapSetAt {
            map_ty: rt(map_ty),
            source,
        },
        InstructionV2::MapDeleteAt { map_ty, source } => InstructionV2::MapDeleteAt {
            map_ty: rt(map_ty),
            source,
        },
        InstructionV2::MapLen(ty) => InstructionV2::MapLen(rt(ty)),
        InstructionV2::MapEntriesAt {
            map_ty,
            keys_slice_ty,
            vals_slice_ty,
            source,
        } => InstructionV2::MapEntriesAt {
            map_ty: rt(map_ty),
            keys_slice_ty: rt(keys_slice_ty),
            vals_slice_ty: rt(vals_slice_ty),
            source,
        },
        _ => return None,
    })
}

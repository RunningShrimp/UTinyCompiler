use super::*;

pub(super) fn relocate_numeric(
    inst: &InstructionV2,
    rt: impl Fn(TypeId) -> TypeId,
) -> Option<InstructionV2> {
    Some(match inst.clone() {
        InstructionV2::IntOpAt {
            ty,
            op,
            overflow,
            source,
        } => InstructionV2::IntOpAt {
            ty: rt(ty),
            op,
            overflow,
            source,
        },
        InstructionV2::FloatOpAt { ty, op, source } => InstructionV2::FloatOpAt {
            ty: rt(ty),
            op,
            source,
        },
        InstructionV2::ComplexOpAt { ty, op, source } => InstructionV2::ComplexOpAt {
            ty: rt(ty),
            op,
            source,
        },
        InstructionV2::CompareAt { ty, op, source } => InstructionV2::CompareAt {
            ty: rt(ty),
            op,
            source,
        },
        InstructionV2::CastAt {
            from,
            to,
            mode,
            source,
        } => InstructionV2::CastAt {
            from: rt(from),
            to: rt(to),
            mode,
            source,
        },
        _ => return None,
    })
}

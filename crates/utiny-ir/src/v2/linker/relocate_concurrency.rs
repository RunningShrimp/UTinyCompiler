use super::*;

pub(super) fn relocate_concurrency(
    inst: &InstructionV2,
    rt: impl Fn(TypeId) -> TypeId,
    fremap: &[usize],
) -> Option<InstructionV2> {
    Some(match inst.clone() {
        InstructionV2::ChanMakeAt { chan_ty, source } => InstructionV2::ChanMakeAt {
            chan_ty: rt(chan_ty),
            source,
        },
        InstructionV2::ChanSendAt { chan_ty, source } => InstructionV2::ChanSendAt {
            chan_ty: rt(chan_ty),
            source,
        },
        InstructionV2::ChanRecvAt {
            chan_ty,
            checked,
            source,
        } => InstructionV2::ChanRecvAt {
            chan_ty: rt(chan_ty),
            checked,
            source,
        },
        InstructionV2::ChanCloseAt { chan_ty, source } => InstructionV2::ChanCloseAt {
            chan_ty: rt(chan_ty),
            source,
        },
        InstructionV2::ChanLen(ty) => InstructionV2::ChanLen(rt(ty)),
        InstructionV2::ChanCap(ty) => InstructionV2::ChanCap(rt(ty)),
        InstructionV2::SpawnGoroutineDirect { function, source } => {
            InstructionV2::SpawnGoroutineDirect {
                function: fremap[function],
                source,
            }
        }
        InstructionV2::SpawnGoroutineIndirect { func_ty, source } => {
            InstructionV2::SpawnGoroutineIndirect {
                func_ty: rt(func_ty),
                source,
            }
        }
        InstructionV2::SelectAt {
            cases,
            has_default,
            site_id,
            source,
        } => InstructionV2::SelectAt {
            cases: cases
                .into_iter()
                .map(|c| match c {
                    SelectCaseOp::Send { chan_ty } => SelectCaseOp::Send {
                        chan_ty: rt(chan_ty),
                    },
                    SelectCaseOp::Recv {
                        chan_ty,
                        dst_slot,
                        ok_slot,
                    } => SelectCaseOp::Recv {
                        chan_ty: rt(chan_ty),
                        dst_slot,
                        ok_slot,
                    },
                })
                .collect(),
            has_default,
            site_id,
            source,
        },
        _ => return None,
    })
}

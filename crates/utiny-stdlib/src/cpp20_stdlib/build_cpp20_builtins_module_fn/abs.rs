//! Integer absolute-value builtins.
use super::context::{BuiltinsCtx, add_blocks};
use super::*;

pub(super) fn add_abs_builtins(ctx: &mut BuiltinsCtx<'_>) {
    let span = ctx.span.clone();
    let i32_id = ctx.i32_id;
    let i64_id = ctx.i64_id;

    add_blocks(
        ctx,
        "abs",
        vec![i32_id],
        vec![i32_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstInt {
                        ty: i32_id,
                        bits: 0,
                    },
                    InstructionV2::CompareAt {
                        ty: i32_id,
                        op: CompareOpV2::Lt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 1,
                    if_false: 2,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::IntOpAt {
                        ty: i32_id,
                        op: IntOp::Neg,
                        overflow: OverflowMode::Wrapping,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::LoadLocal(0)],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );
    add_blocks(
        ctx,
        "labs",
        vec![i64_id],
        vec![i64_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 0,
                    },
                    InstructionV2::CompareAt {
                        ty: i64_id,
                        op: CompareOpV2::Lt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 1,
                    if_false: 2,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::IntOpAt {
                        ty: i64_id,
                        op: IntOp::Neg,
                        overflow: OverflowMode::Wrapping,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::LoadLocal(0)],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );
}

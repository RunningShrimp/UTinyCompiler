//! C character classification builtins.
use super::context::{BuiltinsCtx, add_blocks};
use super::*;

pub(super) fn add_ctype_builtins(ctx: &mut BuiltinsCtx<'_>) {
    let span = ctx.span.clone();
    let bool_id = ctx.bool_id;
    let i32_id = ctx.i32_id;

    // 10. CType & abs helpers
    add_blocks(
        ctx,
        "isdigit",
        vec![i32_id],
        vec![i32_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstInt {
                        ty: i32_id,
                        bits: 48,
                    },
                    InstructionV2::CompareAt {
                        ty: i32_id,
                        op: CompareOpV2::Ge,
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
                    InstructionV2::ConstInt {
                        ty: i32_id,
                        bits: 57,
                    },
                    InstructionV2::CompareAt {
                        ty: i32_id,
                        op: CompareOpV2::Le,
                        source: span.clone(),
                    },
                    InstructionV2::CastAt {
                        from: bool_id,
                        to: i32_id,
                        mode: CastMode::BoolToInt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::ConstInt {
                    ty: i32_id,
                    bits: 0,
                }],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );
    add_blocks(
        ctx,
        "isspace",
        vec![i32_id],
        vec![i32_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstInt {
                        ty: i32_id,
                        bits: 32,
                    },
                    InstructionV2::CompareAt {
                        ty: i32_id,
                        op: CompareOpV2::Eq,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 2,
                    if_false: 1,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstInt {
                        ty: i32_id,
                        bits: 9,
                    },
                    InstructionV2::CompareAt {
                        ty: i32_id,
                        op: CompareOpV2::Ge,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 3,
                    if_false: 4,
                },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::ConstInt {
                    ty: i32_id,
                    bits: 1,
                }],
                terminator: TerminatorV2::Return { count: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstInt {
                        ty: i32_id,
                        bits: 13,
                    },
                    InstructionV2::CompareAt {
                        ty: i32_id,
                        op: CompareOpV2::Le,
                        source: span.clone(),
                    },
                    InstructionV2::CastAt {
                        from: bool_id,
                        to: i32_id,
                        mode: CastMode::BoolToInt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::ConstInt {
                    ty: i32_id,
                    bits: 0,
                }],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );
}

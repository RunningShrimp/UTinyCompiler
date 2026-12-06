//! Numeric conversion builtins.
use super::context::{BuiltinsCtx, add_blocks};
use super::*;

pub(super) fn add_numeric_conversion_builtins(ctx: &mut BuiltinsCtx<'_>) {
    let span = ctx.span.clone();
    let i32_id = ctx.i32_id;

    for (name, lo, hi, delta) in [
        ("tolower", 65_u64, 90_u64, 32_u64),
        ("toupper", 97_u64, 122_u64, (-32_i32) as u32 as u64),
    ] {
        add_blocks(
            ctx,
            name,
            vec![i32_id],
            vec![i32_id],
            vec![
                BlockIrV2 {
                    instructions: vec![
                        InstructionV2::LoadLocal(0),
                        InstructionV2::ConstInt {
                            ty: i32_id,
                            bits: lo,
                        },
                        InstructionV2::CompareAt {
                            ty: i32_id,
                            op: CompareOpV2::Ge,
                            source: span.clone(),
                        },
                    ],
                    terminator: TerminatorV2::Branch {
                        if_true: 1,
                        if_false: 3,
                    },
                },
                BlockIrV2 {
                    instructions: vec![
                        InstructionV2::LoadLocal(0),
                        InstructionV2::ConstInt {
                            ty: i32_id,
                            bits: hi,
                        },
                        InstructionV2::CompareAt {
                            ty: i32_id,
                            op: CompareOpV2::Le,
                            source: span.clone(),
                        },
                    ],
                    terminator: TerminatorV2::Branch {
                        if_true: 2,
                        if_false: 3,
                    },
                },
                BlockIrV2 {
                    instructions: vec![
                        InstructionV2::LoadLocal(0),
                        InstructionV2::ConstInt {
                            ty: i32_id,
                            bits: delta,
                        },
                        InstructionV2::IntOpAt {
                            ty: i32_id,
                            op: IntOp::Add,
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
    for (name, check_ranges) in [
        ("isalpha", vec![(65_u64, 90_u64), (97, 122)]),
        ("isalnum", vec![(48_u64, 57_u64), (65, 90), (97, 122)]),
        ("isxdigit", vec![(48_u64, 57_u64), (65, 70), (97, 102)]),
    ] {
        let mut blocks = Vec::new();
        let ret_true = check_ranges.len() * 2;
        let ret_false = ret_true + 1;
        for (idx, (lo, hi)) in check_ranges.iter().enumerate() {
            let check_hi = idx * 2 + 1;
            let next_lo = if idx + 1 < check_ranges.len() {
                (idx + 1) * 2
            } else {
                ret_false
            };
            blocks.push(BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstInt {
                        ty: i32_id,
                        bits: *lo,
                    },
                    InstructionV2::CompareAt {
                        ty: i32_id,
                        op: CompareOpV2::Ge,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: check_hi,
                    if_false: next_lo,
                },
            });
            blocks.push(BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstInt {
                        ty: i32_id,
                        bits: *hi,
                    },
                    InstructionV2::CompareAt {
                        ty: i32_id,
                        op: CompareOpV2::Le,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: ret_true,
                    if_false: next_lo,
                },
            });
        }
        blocks.push(BlockIrV2 {
            instructions: vec![InstructionV2::ConstInt {
                ty: i32_id,
                bits: 1,
            }],
            terminator: TerminatorV2::Return { count: 1 },
        });
        blocks.push(BlockIrV2 {
            instructions: vec![InstructionV2::ConstInt {
                ty: i32_id,
                bits: 0,
            }],
            terminator: TerminatorV2::Return { count: 1 },
        });
        add_blocks(ctx, name, vec![i32_id], vec![i32_id], blocks);
    }
}

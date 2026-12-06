//! Substring extraction and comparison builtins.
use super::context::{BuiltinsCtx, add_blocks};
use super::*;

pub(super) fn add_str_substr_builtins(ctx: &mut BuiltinsCtx<'_>) {
    let span = ctx.span.clone();
    let i64_id = ctx.i64_id;
    let u64_id = ctx.u64_id;
    let str_id = ctx.str_id;

    // 14. __utiny_cpp_str_substr(s: String, pos: u64, count: u64) -> String
    add_blocks(
        ctx,
        "__utiny_cpp_str_substr",
        vec![str_id, u64_id, u64_id],
        vec![str_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::Local(3, u64_id), // slen
                    InstructionV2::Local(4, u64_id), // rem
                    InstructionV2::Local(5, u64_id), // take
                    InstructionV2::LoadLocal(0),
                    InstructionV2::StringLen,
                    InstructionV2::CastAt {
                        from: i64_id,
                        to: u64_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(3),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::LoadLocal(3),
                    InstructionV2::CompareAt {
                        ty: u64_id,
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
                instructions: vec![InstructionV2::ConstString(Vec::new())],
                terminator: TerminatorV2::Return { count: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(3),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::IntOpAt {
                        ty: u64_id,
                        op: IntOp::Sub,
                        overflow: OverflowMode::UnsignedWrap,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(4),
                    InstructionV2::LoadLocal(2),
                    InstructionV2::LoadLocal(4),
                    InstructionV2::CompareAt {
                        ty: u64_id,
                        op: CompareOpV2::Lt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 3,
                    if_false: 4,
                },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::LoadLocal(2), InstructionV2::StoreLocal(5)],
                terminator: TerminatorV2::Jump { target: 5 },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::LoadLocal(4), InstructionV2::StoreLocal(5)],
                terminator: TerminatorV2::Jump { target: 5 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::LoadLocal(5),
                    InstructionV2::IntOpAt {
                        ty: u64_id,
                        op: IntOp::Add,
                        overflow: OverflowMode::UnsignedWrap,
                        source: span.clone(),
                    },
                    InstructionV2::StringSliceAt {
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );
}

pub(super) fn add_str_compare_builtins(ctx: &mut BuiltinsCtx<'_>) {
    let span = ctx.span.clone();
    let i32_id = ctx.i32_id;
    let str_id = ctx.str_id;

    // 15. __utiny_cpp_str_compare(a: String, b: String) -> i32
    add_blocks(
        ctx,
        "__utiny_cpp_str_compare",
        vec![str_id, str_id],
        vec![i32_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::CompareAt {
                        ty: str_id,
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
                instructions: vec![InstructionV2::ConstInt {
                    ty: i32_id,
                    bits: (-1_i32) as u32 as u64,
                }],
                terminator: TerminatorV2::Return { count: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::CompareAt {
                        ty: str_id,
                        op: CompareOpV2::Gt,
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
                instructions: vec![InstructionV2::ConstInt {
                    ty: i32_id,
                    bits: 0,
                }],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );
}

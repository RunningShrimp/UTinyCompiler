//! Reverse substring search and containment builtins.
use super::context::{BuiltinsCtx, add_blocks, add_simple};
use super::*;

pub(super) fn add_str_rfind_builtins(ctx: &mut BuiltinsCtx<'_>) {
    let span = ctx.span.clone();
    let i64_id = ctx.i64_id;
    let u64_id = ctx.u64_id;
    let str_id = ctx.str_id;

    // 12. __utiny_cpp_str_rfind(haystack: String, needle: String, max_pos: u64) -> u64
    add_blocks(
        ctx,
        "__utiny_cpp_str_rfind",
        vec![str_id, str_id, u64_id],
        vec![u64_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::Local(3, i64_id), // hlen
                    InstructionV2::Local(4, i64_id), // nlen
                    InstructionV2::Local(5, i64_id), // i
                    InstructionV2::Local(6, i64_id), // limit
                    InstructionV2::LoadLocal(0),
                    InstructionV2::StringLen,
                    InstructionV2::StoreLocal(3),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::StringLen,
                    InstructionV2::StoreLocal(4),
                    InstructionV2::LoadLocal(4),
                    InstructionV2::LoadLocal(3),
                    InstructionV2::CompareAt {
                        ty: i64_id,
                        op: CompareOpV2::Gt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 6,
                    if_false: 1,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(3),
                    InstructionV2::LoadLocal(4),
                    InstructionV2::IntOpAt {
                        ty: i64_id,
                        op: IntOp::Sub,
                        overflow: OverflowMode::Wrapping,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(6),
                    InstructionV2::LoadLocal(2),
                    InstructionV2::LoadLocal(6),
                    InstructionV2::CastAt {
                        from: i64_id,
                        to: u64_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::CompareAt {
                        ty: u64_id,
                        op: CompareOpV2::Lt,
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
                    InstructionV2::LoadLocal(2),
                    InstructionV2::CastAt {
                        from: u64_id,
                        to: i64_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(5),
                ],
                terminator: TerminatorV2::Jump { target: 4 },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::LoadLocal(6), InstructionV2::StoreLocal(5)],
                terminator: TerminatorV2::Jump { target: 4 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(5),
                    InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 0,
                    },
                    InstructionV2::CompareAt {
                        ty: i64_id,
                        op: CompareOpV2::Ge,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 5,
                    if_false: 6,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::LoadLocal(5),
                    InstructionV2::LoadLocal(5),
                    InstructionV2::LoadLocal(4),
                    InstructionV2::IntOpAt {
                        ty: i64_id,
                        op: IntOp::Add,
                        overflow: OverflowMode::Wrapping,
                        source: span.clone(),
                    },
                    InstructionV2::StringSliceAt {
                        source: span.clone(),
                    },
                    InstructionV2::LoadLocal(1),
                    InstructionV2::CompareAt {
                        ty: str_id,
                        op: CompareOpV2::Eq,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 8,
                    if_false: 7,
                },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::ConstInt {
                    ty: u64_id,
                    bits: u64::MAX,
                }],
                terminator: TerminatorV2::Return { count: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(5),
                    InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 1,
                    },
                    InstructionV2::IntOpAt {
                        ty: i64_id,
                        op: IntOp::Sub,
                        overflow: OverflowMode::Wrapping,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(5),
                ],
                terminator: TerminatorV2::Jump { target: 4 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(5),
                    InstructionV2::CastAt {
                        from: i64_id,
                        to: u64_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );
}

pub(super) fn add_str_contains_builtins(ctx: &mut BuiltinsCtx<'_>) {
    let span = ctx.span.clone();
    let bool_id = ctx.bool_id;
    let u64_id = ctx.u64_id;
    let str_id = ctx.str_id;

    // 13. __utiny_cpp_str_contains(haystack: String, needle: String) -> bool
    let find_fn_idx = ctx
        .exports
        .iter()
        .find(|e| e.symbol == "__utiny_cpp_str_find")
        .expect("find")
        .local_fn_idx;
    add_simple(
        ctx,
        "__utiny_cpp_str_contains",
        vec![str_id, str_id],
        vec![bool_id],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::LoadLocal(1),
            InstructionV2::ConstInt {
                ty: u64_id,
                bits: 0,
            },
            InstructionV2::CallDirect {
                function: find_fn_idx,
            },
            InstructionV2::ConstInt {
                ty: u64_id,
                bits: u64::MAX,
            },
            InstructionV2::CompareAt {
                ty: u64_id,
                op: CompareOpV2::Ne,
                source: span.clone(),
            },
        ],
    );
}

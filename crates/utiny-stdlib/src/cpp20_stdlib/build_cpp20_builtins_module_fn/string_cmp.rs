//! String length and comparison builtins.
use super::context::{BuiltinsCtx, add_blocks};
use super::*;

pub(super) fn add_string_compare_builtins(ctx: &mut BuiltinsCtx<'_>) {
    let span = ctx.span.clone();
    let i8_id = ctx.i8_id;
    let u8_id = ctx.u8_id;
    let i32_id = ctx.i32_id;
    let u64_id = ctx.u64_id;
    let const_char_ptr = ctx.const_char_ptr;

    // 7. strlen(const char* s) -> u64
    add_blocks(
        ctx,
        "strlen",
        vec![const_char_ptr],
        vec![u64_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::Local(1, u64_id),
                    InstructionV2::ConstInt {
                        ty: u64_id,
                        bits: 0,
                    },
                    InstructionV2::StoreLocal(1),
                ],
                terminator: TerminatorV2::Jump { target: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::PtrAddAt {
                        ptr_ty: const_char_ptr,
                        source: span.clone(),
                    },
                    InstructionV2::LoadPtrAt {
                        ptr_ty: const_char_ptr,
                        volatile: false,
                        atomic: false,
                        source: span.clone(),
                    },
                    InstructionV2::ConstInt { ty: i8_id, bits: 0 },
                    InstructionV2::CompareAt {
                        ty: i8_id,
                        op: CompareOpV2::Ne,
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
                    InstructionV2::LoadLocal(1),
                    InstructionV2::ConstInt {
                        ty: u64_id,
                        bits: 1,
                    },
                    InstructionV2::IntOpAt {
                        ty: u64_id,
                        op: IntOp::Add,
                        overflow: OverflowMode::UnsignedWrap,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(1),
                ],
                terminator: TerminatorV2::Jump { target: 1 },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::LoadLocal(1)],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );

    // 8. strcmp(const char* a, const char* b) -> i32
    add_blocks(
        ctx,
        "strcmp",
        vec![const_char_ptr, const_char_ptr],
        vec![i32_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::Local(2, u64_id),
                    InstructionV2::Local(3, u8_id),
                    InstructionV2::Local(4, u8_id),
                    InstructionV2::ConstInt {
                        ty: u64_id,
                        bits: 0,
                    },
                    InstructionV2::StoreLocal(2),
                ],
                terminator: TerminatorV2::Jump { target: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::LoadLocal(2),
                    InstructionV2::PtrAddAt {
                        ptr_ty: const_char_ptr,
                        source: span.clone(),
                    },
                    InstructionV2::LoadPtrAt {
                        ptr_ty: const_char_ptr,
                        volatile: false,
                        atomic: false,
                        source: span.clone(),
                    },
                    InstructionV2::CastAt {
                        from: i8_id,
                        to: u8_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(3),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::LoadLocal(2),
                    InstructionV2::PtrAddAt {
                        ptr_ty: const_char_ptr,
                        source: span.clone(),
                    },
                    InstructionV2::LoadPtrAt {
                        ptr_ty: const_char_ptr,
                        volatile: false,
                        atomic: false,
                        source: span.clone(),
                    },
                    InstructionV2::CastAt {
                        from: i8_id,
                        to: u8_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(4),
                    InstructionV2::LoadLocal(3),
                    InstructionV2::LoadLocal(4),
                    InstructionV2::CompareAt {
                        ty: u8_id,
                        op: CompareOpV2::Ne,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 4,
                    if_false: 2,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(3),
                    InstructionV2::ConstInt { ty: u8_id, bits: 0 },
                    InstructionV2::CompareAt {
                        ty: u8_id,
                        op: CompareOpV2::Eq,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 4,
                    if_false: 3,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(2),
                    InstructionV2::ConstInt {
                        ty: u64_id,
                        bits: 1,
                    },
                    InstructionV2::IntOpAt {
                        ty: u64_id,
                        op: IntOp::Add,
                        overflow: OverflowMode::UnsignedWrap,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(2),
                ],
                terminator: TerminatorV2::Jump { target: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(3),
                    InstructionV2::CastAt {
                        from: u8_id,
                        to: i32_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::LoadLocal(4),
                    InstructionV2::CastAt {
                        from: u8_id,
                        to: i32_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::IntOpAt {
                        ty: i32_id,
                        op: IntOp::Sub,
                        overflow: OverflowMode::Wrapping,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );
}

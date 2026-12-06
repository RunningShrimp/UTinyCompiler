//! memcmp builtin.
use super::context::{BuiltinsCtx, add_blocks};
use super::*;

pub(super) fn add_memcmp_builtins(ctx: &mut BuiltinsCtx<'_>) {
    let span = ctx.span.clone();
    let u8_id = ctx.u8_id;
    let i32_id = ctx.i32_id;
    let u64_id = ctx.u64_id;
    let const_void_ptr = ctx.const_void_ptr;
    let const_u8_ptr = ctx.const_u8_ptr;

    // 6. memcmp(const void* a, const void* b, u64 n) -> i32
    add_blocks(
        ctx,
        "memcmp",
        vec![const_void_ptr, const_void_ptr, u64_id],
        vec![i32_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::Local(3, const_u8_ptr),
                    InstructionV2::Local(4, const_u8_ptr),
                    InstructionV2::Local(5, u64_id),
                    InstructionV2::Local(6, i32_id),
                    InstructionV2::Local(7, i32_id),
                    InstructionV2::LoadLocal(0),
                    InstructionV2::CastAt {
                        from: const_void_ptr,
                        to: const_u8_ptr,
                        mode: CastMode::PtrToPtr,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(3),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::CastAt {
                        from: const_void_ptr,
                        to: const_u8_ptr,
                        mode: CastMode::PtrToPtr,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(4),
                    InstructionV2::ConstInt {
                        ty: u64_id,
                        bits: 0,
                    },
                    InstructionV2::StoreLocal(5),
                ],
                terminator: TerminatorV2::Jump { target: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(5),
                    InstructionV2::LoadLocal(2),
                    InstructionV2::CompareAt {
                        ty: u64_id,
                        op: CompareOpV2::Lt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 2,
                    if_false: 5,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(3),
                    InstructionV2::LoadLocal(5),
                    InstructionV2::PtrAddAt {
                        ptr_ty: const_u8_ptr,
                        source: span.clone(),
                    },
                    InstructionV2::LoadPtrAt {
                        ptr_ty: const_u8_ptr,
                        volatile: false,
                        atomic: false,
                        source: span.clone(),
                    },
                    InstructionV2::CastAt {
                        from: u8_id,
                        to: i32_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(6),
                    InstructionV2::LoadLocal(4),
                    InstructionV2::LoadLocal(5),
                    InstructionV2::PtrAddAt {
                        ptr_ty: const_u8_ptr,
                        source: span.clone(),
                    },
                    InstructionV2::LoadPtrAt {
                        ptr_ty: const_u8_ptr,
                        volatile: false,
                        atomic: false,
                        source: span.clone(),
                    },
                    InstructionV2::CastAt {
                        from: u8_id,
                        to: i32_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(7),
                    InstructionV2::LoadLocal(6),
                    InstructionV2::LoadLocal(7),
                    InstructionV2::CompareAt {
                        ty: i32_id,
                        op: CompareOpV2::Ne,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 3,
                    if_false: 4,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(6),
                    InstructionV2::LoadLocal(7),
                    InstructionV2::IntOpAt {
                        ty: i32_id,
                        op: IntOp::Sub,
                        overflow: OverflowMode::Wrapping,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(5),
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
                    InstructionV2::StoreLocal(5),
                ],
                terminator: TerminatorV2::Jump { target: 1 },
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

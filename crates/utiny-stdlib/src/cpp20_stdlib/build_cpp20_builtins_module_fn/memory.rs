//! Memory builtins.
use super::context::{BuiltinsCtx, add_blocks, add_simple};
use super::*;

pub(super) fn add_memory_builtins(ctx: &mut BuiltinsCtx<'_>) {
    let span = ctx.span.clone();
    let u8_id = ctx.u8_id;
    let i32_id = ctx.i32_id;
    let u64_id = ctx.u64_id;
    let void_ptr = ctx.void_ptr;
    let const_void_ptr = ctx.const_void_ptr;
    let u8_ptr = ctx.u8_ptr;

    // 4. Memory builtins (malloc, calloc, realloc, free, memcpy, memmove)
    add_simple(
        ctx,
        "malloc",
        vec![u64_id],
        vec![void_ptr],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::AllocBytes,
                aux_ty: Some(void_ptr),
                source: span.clone(),
            },
        ],
    );
    add_simple(
        ctx,
        "calloc",
        vec![u64_id, u64_id],
        vec![void_ptr],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::LoadLocal(1),
            InstructionV2::IntOpAt {
                ty: u64_id,
                op: IntOp::Mul,
                overflow: OverflowMode::UnsignedWrap,
                source: span.clone(),
            },
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::AllocBytes,
                aux_ty: Some(void_ptr),
                source: span.clone(),
            },
        ],
    );
    add_simple(
        ctx,
        "realloc",
        vec![void_ptr, u64_id],
        vec![void_ptr],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::LoadLocal(1),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::ReallocBytes,
                aux_ty: Some(void_ptr),
                source: span.clone(),
            },
        ],
    );
    add_simple(
        ctx,
        "free",
        vec![void_ptr],
        Vec::new(),
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::FreeBytes,
                aux_ty: Some(void_ptr),
                source: span.clone(),
            },
        ],
    );
    for name in ["memcpy", "memmove"] {
        add_simple(
            ctx,
            name,
            vec![void_ptr, const_void_ptr, u64_id],
            vec![void_ptr],
            vec![
                InstructionV2::LoadLocal(0),
                InstructionV2::LoadLocal(1),
                InstructionV2::LoadLocal(2),
                InstructionV2::BuiltinAt {
                    op: StdlibBuiltinOp::MemCopy,
                    aux_ty: Some(void_ptr),
                    source: span.clone(),
                },
            ],
        );
    }

    // 5. memset(void* dst, int c, u64 n) -> void*
    add_blocks(
        ctx,
        "memset",
        vec![void_ptr, i32_id, u64_id],
        vec![void_ptr],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::Local(3, u8_ptr),
                    InstructionV2::Local(4, u8_id),
                    InstructionV2::Local(5, u64_id),
                    InstructionV2::LoadLocal(0),
                    InstructionV2::CastAt {
                        from: void_ptr,
                        to: u8_ptr,
                        mode: CastMode::PtrToPtr,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(3),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::CastAt {
                        from: i32_id,
                        to: u8_id,
                        mode: CastMode::IntToInt,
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
                    if_false: 3,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(3),
                    InstructionV2::LoadLocal(5),
                    InstructionV2::PtrAddAt {
                        ptr_ty: u8_ptr,
                        source: span.clone(),
                    },
                    InstructionV2::LoadLocal(4),
                    InstructionV2::StorePtrAt {
                        ptr_ty: u8_ptr,
                        volatile: false,
                        atomic: false,
                        source: span.clone(),
                    },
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
                instructions: vec![InstructionV2::LoadLocal(0)],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );
}

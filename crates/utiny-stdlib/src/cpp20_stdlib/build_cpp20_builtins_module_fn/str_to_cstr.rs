//! String to C-string builtin.
use super::context::{BuiltinsCtx, add_blocks};
use super::*;

pub(super) fn add_str_to_cstr_builtins(ctx: &mut BuiltinsCtx<'_>) {
    let span = ctx.span.clone();
    let i8_id = ctx.i8_id;
    let u8_id = ctx.u8_id;
    let i64_id = ctx.i64_id;
    let str_id = ctx.str_id;
    let char_ptr = ctx.char_ptr;
    let const_char_ptr = ctx.const_char_ptr;

    // 16. __utiny_cpp_str_to_cstr(s: String) -> const char*
    add_blocks(
        ctx,
        "__utiny_cpp_str_to_cstr",
        vec![str_id],
        vec![const_char_ptr],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::Local(1, i64_id), // len
                    InstructionV2::Local(2, char_ptr),
                    InstructionV2::Local(3, i64_id), // i
                    InstructionV2::LoadLocal(0),
                    InstructionV2::StringLen,
                    InstructionV2::StoreLocal(1),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 1,
                    },
                    InstructionV2::IntOpAt {
                        ty: i64_id,
                        op: IntOp::Add,
                        overflow: OverflowMode::Wrapping,
                        source: span.clone(),
                    },
                    InstructionV2::HeapAllocAt {
                        ptr_ty: char_ptr,
                        count_on_stack: true,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(2),
                    InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 0,
                    },
                    InstructionV2::StoreLocal(3),
                ],
                terminator: TerminatorV2::Jump { target: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(3),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::CompareAt {
                        ty: i64_id,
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
                    InstructionV2::LoadLocal(3),
                    InstructionV2::PtrAddAt {
                        ptr_ty: char_ptr,
                        source: span.clone(),
                    },
                    InstructionV2::LoadLocal(0),
                    InstructionV2::LoadLocal(3),
                    InstructionV2::StringIndexAt {
                        source: span.clone(),
                    },
                    InstructionV2::CastAt {
                        from: u8_id,
                        to: i8_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::StorePtrAt {
                        ptr_ty: char_ptr,
                        volatile: false,
                        atomic: false,
                        source: span.clone(),
                    },
                    InstructionV2::LoadLocal(3),
                    InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 1,
                    },
                    InstructionV2::IntOpAt {
                        ty: i64_id,
                        op: IntOp::Add,
                        overflow: OverflowMode::Wrapping,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(3),
                ],
                terminator: TerminatorV2::Jump { target: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(2),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::PtrAddAt {
                        ptr_ty: char_ptr,
                        source: span.clone(),
                    },
                    InstructionV2::ConstInt { ty: i8_id, bits: 0 },
                    InstructionV2::StorePtrAt {
                        ptr_ty: char_ptr,
                        volatile: false,
                        atomic: false,
                        source: span.clone(),
                    },
                    InstructionV2::LoadLocal(2),
                    InstructionV2::CastAt {
                        from: char_ptr,
                        to: const_char_ptr,
                        mode: CastMode::PtrToPtr,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );
}

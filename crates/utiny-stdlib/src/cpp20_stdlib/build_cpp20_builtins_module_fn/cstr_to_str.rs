//! C-string to string and byte to string builtins.
use super::context::{BuiltinsCtx, add_blocks, add_simple};
use super::*;

pub(super) fn add_cstr_to_str_builtins(ctx: &mut BuiltinsCtx<'_>) {
    let span = ctx.span.clone();
    let i8_id = ctx.i8_id;
    let u8_id = ctx.u8_id;
    let i64_id = ctx.i64_id;
    let u64_id = ctx.u64_id;
    let str_id = ctx.str_id;
    let const_char_ptr = ctx.const_char_ptr;
    let u8_slice = ctx.u8_slice;

    // 17. __utiny_cpp_cstr_to_str(p: const char*) -> String
    let strlen_fn_idx = ctx
        .exports
        .iter()
        .find(|e| e.symbol == "strlen")
        .expect("strlen")
        .local_fn_idx;
    add_blocks(
        ctx,
        "__utiny_cpp_cstr_to_str",
        vec![const_char_ptr],
        vec![str_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::Local(1, i64_id), // len
                    InstructionV2::Local(2, u8_slice),
                    InstructionV2::Local(3, i64_id), // i
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstNull(const_char_ptr),
                    InstructionV2::CompareAt {
                        ty: const_char_ptr,
                        op: CompareOpV2::Eq,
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
                    InstructionV2::LoadLocal(0),
                    InstructionV2::CallDirect {
                        function: strlen_fn_idx,
                    },
                    InstructionV2::CastAt {
                        from: u64_id,
                        to: i64_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(1),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::SliceMakeAt {
                        slice_ty: u8_slice,
                        has_cap: false,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(2),
                    InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 0,
                    },
                    InstructionV2::StoreLocal(3),
                ],
                terminator: TerminatorV2::Jump { target: 3 },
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
                    if_true: 4,
                    if_false: 5,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(2),
                    InstructionV2::LoadLocal(3),
                    InstructionV2::LoadLocal(0),
                    InstructionV2::LoadLocal(3),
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
                    InstructionV2::SliceSetAt {
                        slice_ty: u8_slice,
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
                terminator: TerminatorV2::Jump { target: 3 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(2),
                    InstructionV2::CastAt {
                        from: u8_slice,
                        to: str_id,
                        mode: CastMode::BytesToString,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );
}

pub(super) fn add_byte_to_str_builtins(ctx: &mut BuiltinsCtx<'_>) {
    let span = ctx.span.clone();
    let i8_id = ctx.i8_id;
    let u8_id = ctx.u8_id;
    let i64_id = ctx.i64_id;
    let str_id = ctx.str_id;
    let u8_slice = ctx.u8_slice;

    // 18. __utiny_cpp_byte_to_str(ch: i8) -> String
    add_simple(
        ctx,
        "__utiny_cpp_byte_to_str",
        vec![i8_id],
        vec![str_id],
        vec![
            InstructionV2::Local(1, u8_slice),
            InstructionV2::ConstInt {
                ty: i64_id,
                bits: 1,
            },
            InstructionV2::SliceMakeAt {
                slice_ty: u8_slice,
                has_cap: false,
                source: span.clone(),
            },
            InstructionV2::StoreLocal(1),
            InstructionV2::LoadLocal(1),
            InstructionV2::ConstInt {
                ty: i64_id,
                bits: 0,
            },
            InstructionV2::LoadLocal(0),
            InstructionV2::CastAt {
                from: i8_id,
                to: u8_id,
                mode: CastMode::IntToInt,
                source: span.clone(),
            },
            InstructionV2::SliceSetAt {
                slice_ty: u8_slice,
                source: span.clone(),
            },
            InstructionV2::LoadLocal(1),
            InstructionV2::CastAt {
                from: u8_slice,
                to: str_id,
                mode: CastMode::BytesToString,
                source: span,
            },
        ],
    );
}

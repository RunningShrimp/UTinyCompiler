//! IO and formatting builtins.
use super::context::{BuiltinsCtx, add_simple};
use super::*;

pub(super) fn add_io_builtins(ctx: &mut BuiltinsCtx<'_>) {
    let span = ctx.span.clone();
    let bool_id = ctx.bool_id;
    let i32_id = ctx.i32_id;
    let i64_id = ctx.i64_id;
    let u64_id = ctx.u64_id;
    let f64_id = ctx.f64_id;
    let str_id = ctx.str_id;

    // 1. IO builtins
    add_simple(
        ctx,
        "__utiny_cpp_write_stdout_str",
        vec![str_id],
        vec![i64_id],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::WriteStdoutStr,
                aux_ty: None,
                source: span.clone(),
            },
        ],
    );
    add_simple(
        ctx,
        "__utiny_cpp_write_stderr_str",
        vec![str_id],
        vec![i64_id],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::WriteStderrStr,
                aux_ty: None,
                source: span.clone(),
            },
        ],
    );
    add_simple(
        ctx,
        "putchar",
        vec![i32_id],
        vec![i32_id],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::WriteStdoutByte,
                aux_ty: None,
                source: span.clone(),
            },
        ],
    );

    // 2. Formatting & parsing builtins
    add_simple(
        ctx,
        "__utiny_cpp_format_i64",
        vec![i64_id],
        vec![str_id],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::FormatI64,
                aux_ty: None,
                source: span.clone(),
            },
        ],
    );
    add_simple(
        ctx,
        "__utiny_cpp_format_u64",
        vec![u64_id],
        vec![str_id],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::FormatU64,
                aux_ty: None,
                source: span.clone(),
            },
        ],
    );
    add_simple(
        ctx,
        "__utiny_cpp_format_f64",
        vec![f64_id],
        vec![str_id],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::FormatF64,
                aux_ty: None,
                source: span.clone(),
            },
        ],
    );
    add_simple(
        ctx,
        "__utiny_cpp_parse_i64",
        vec![str_id],
        vec![i64_id, bool_id],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::ParseI64,
                aux_ty: None,
                source: span.clone(),
            },
        ],
    );
    add_simple(
        ctx,
        "__utiny_cpp_parse_f64",
        vec![str_id],
        vec![f64_id, bool_id],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::ParseF64,
                aux_ty: None,
                source: span.clone(),
            },
        ],
    );
}

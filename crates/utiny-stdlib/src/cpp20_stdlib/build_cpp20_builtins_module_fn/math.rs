//! Math builtins.
use super::context::{BuiltinsCtx, add_simple};
use super::*;

pub(super) fn add_math_builtins(ctx: &mut BuiltinsCtx<'_>) {
    let span = ctx.span.clone();
    let bool_id = ctx.bool_id;
    let i32_id = ctx.i32_id;
    let f64_id = ctx.f64_id;

    // 3. Math builtins
    for (name, op) in [
        ("__utiny_cpp_sqrt", StdlibBuiltinOp::MathSqrt),
        ("__utiny_cpp_floor", StdlibBuiltinOp::MathFloor),
        ("__utiny_cpp_ceil", StdlibBuiltinOp::MathCeil),
        ("__utiny_cpp_fabs", StdlibBuiltinOp::MathFabs),
        ("__utiny_cpp_sin", StdlibBuiltinOp::MathSin),
        ("__utiny_cpp_cos", StdlibBuiltinOp::MathCos),
        ("__utiny_cpp_tan", StdlibBuiltinOp::MathTan),
        ("__utiny_cpp_log", StdlibBuiltinOp::MathLog),
        ("__utiny_cpp_exp", StdlibBuiltinOp::MathExp),
        ("__utiny_cpp_round", StdlibBuiltinOp::MathRound),
        ("__utiny_cpp_trunc", StdlibBuiltinOp::MathTrunc),
    ] {
        add_simple(
            ctx,
            name,
            vec![f64_id],
            vec![f64_id],
            vec![
                InstructionV2::LoadLocal(0),
                InstructionV2::BuiltinAt {
                    op,
                    aux_ty: None,
                    source: span.clone(),
                },
            ],
        );
    }
    for (name, op) in [
        ("__utiny_cpp_pow", StdlibBuiltinOp::MathPow),
        ("__utiny_cpp_fmod", StdlibBuiltinOp::MathFmod),
        ("__utiny_cpp_atan2", StdlibBuiltinOp::MathAtan2),
    ] {
        add_simple(
            ctx,
            name,
            vec![f64_id, f64_id],
            vec![f64_id],
            vec![
                InstructionV2::LoadLocal(0),
                InstructionV2::LoadLocal(1),
                InstructionV2::BuiltinAt {
                    op,
                    aux_ty: None,
                    source: span.clone(),
                },
            ],
        );
    }
    add_simple(
        ctx,
        "__utiny_cpp_isnan",
        vec![f64_id],
        vec![i32_id],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::LoadLocal(0),
            InstructionV2::CompareAt {
                ty: f64_id,
                op: CompareOpV2::Ne,
                source: span.clone(),
            },
            InstructionV2::CastAt {
                from: bool_id,
                to: i32_id,
                mode: CastMode::BoolToInt,
                source: span.clone(),
            },
        ],
    );
    add_simple(
        ctx,
        "__utiny_cpp_isinf",
        vec![f64_id],
        vec![i32_id],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::MathFabs,
                aux_ty: None,
                source: span.clone(),
            },
            InstructionV2::ConstFloat {
                ty: f64_id,
                bits: f64::MAX.to_bits(),
            },
            InstructionV2::CompareAt {
                ty: f64_id,
                op: CompareOpV2::Gt,
                source: span.clone(),
            },
            InstructionV2::CastAt {
                from: bool_id,
                to: i32_id,
                mode: CastMode::BoolToInt,
                source: span.clone(),
            },
        ],
    );
}

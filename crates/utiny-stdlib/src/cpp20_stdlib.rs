//! Deterministic virtual C++20/23 core STL headers and `.utlib` runtime archive (`SPEC-CPP-001`).

use std::collections::BTreeMap;
use std::sync::OnceLock;
use utiny_base::diagnostic::SourceSpan;
use utiny_base::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_base::workspace_model::TARGET_NATIVE;
const CPP20_PROFILE: &str = "cpp20/0.1";
use utiny_ir::v2::inst::{
    BlockIrV2, CastMode, CompareOpV2, FunctionIrV2, InstructionV2, IntOp, OverflowMode,
    StdlibBuiltinOp, TerminatorV2,
};
use utiny_ir::v2::module::{
    ExportFunc, LibraryArchive, ModuleIrV2, VerifiedLibraryArchive, verify_module_ir_v2,
};
use utiny_ir::v2::types::{Qualifiers, TypeId, TypeKind, TypeTable};

// --- build_cpp20_builtins_module_fn ---
fn build_cpp20_builtins_module() -> ModuleIrV2 {
    let mut table = TypeTable::new_v2();
    let unit_id = table.unit_id();
    let bool_id = table.bool_id();
    let i8_id = table.i8_id();
    let u8_id = table.u8_id();
    let i32_id = table.i32_id();
    let i64_id = table.i64_id();
    let u64_id = table.u64_id();
    let f64_id = table.f64_id();
    let str_id = table.string_id();

    let void_ptr = table.intern(TypeKind::Pointer {
        target: unit_id,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: false,
    });
    let const_void_ptr = table.intern(TypeKind::Pointer {
        target: unit_id,
        qualifiers: Qualifiers {
            is_const: true,
            ..Qualifiers::default()
        },
        allow_arithmetic: false,
    });
    let char_ptr = table.intern(TypeKind::Pointer {
        target: i8_id,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: true,
    });
    let const_char_ptr = table.intern(TypeKind::Pointer {
        target: i8_id,
        qualifiers: Qualifiers {
            is_const: true,
            ..Qualifiers::default()
        },
        allow_arithmetic: true,
    });
    let u8_ptr = table.intern(TypeKind::Pointer {
        target: u8_id,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: true,
    });
    let const_u8_ptr = table.intern(TypeKind::Pointer {
        target: u8_id,
        qualifiers: Qualifiers {
            is_const: true,
            ..Qualifiers::default()
        },
        allow_arithmetic: true,
    });
    let u8_slice = table.intern(TypeKind::Slice { elem: u8_id });

    let span = SourceSpan {
        file: "cpp20_stdlib.cpp".to_owned(),
        start: 0,
        end: 1,
    };

    let mut functions = Vec::new();
    let mut exports = Vec::new();

    let mut ctx = BuiltinsCtx {
        functions: &mut functions,
        exports: &mut exports,
        span,
        bool_id,
        i8_id,
        u8_id,
        i32_id,
        i64_id,
        u64_id,
        f64_id,
        str_id,
        void_ptr,
        const_void_ptr,
        char_ptr,
        const_char_ptr,
        u8_ptr,
        const_u8_ptr,
        u8_slice,
    };
    add_io_builtins(&mut ctx);
    add_math_builtins(&mut ctx);
    add_memory_builtins(&mut ctx);
    add_memcmp_builtins(&mut ctx);
    add_string_compare_builtins(&mut ctx);
    add_strncmp_builtins(&mut ctx);
    add_ctype_builtins(&mut ctx);
    add_numeric_conversion_builtins(&mut ctx);
    add_abs_builtins(&mut ctx);
    add_str_find_builtins(&mut ctx);
    add_str_rfind_builtins(&mut ctx);
    add_str_contains_builtins(&mut ctx);
    add_str_substr_builtins(&mut ctx);
    add_str_compare_builtins(&mut ctx);
    add_str_to_cstr_builtins(&mut ctx);
    add_cstr_to_str_builtins(&mut ctx);
    add_byte_to_str_builtins(&mut ctx);

    let mut module = ModuleIrV2 {
        module_id: "libcpp20.builtins".to_owned(),
        language_profile: CPP20_PROFILE.to_owned(),
        target: TARGET_NATIVE.to_owned(),
        snapshot_id: "sha256:libcpp20-utiny-v1".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: table,
        exports,
        imports: Vec::new(),
        functions,
        init_functions: Vec::new(),
        itables: Vec::new(),
    };
    module.interface_digest = module.compute_interface_digest();
    module
}

// --- abs ---
// Integer absolute-value builtins.

fn add_abs_builtins(ctx: &mut BuiltinsCtx<'_>) {
    let span = ctx.span.clone();
    let i32_id = ctx.i32_id;
    let i64_id = ctx.i64_id;

    add_blocks(
        ctx,
        "abs",
        vec![i32_id],
        vec![i32_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstInt {
                        ty: i32_id,
                        bits: 0,
                    },
                    InstructionV2::CompareAt {
                        ty: i32_id,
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
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::IntOpAt {
                        ty: i32_id,
                        op: IntOp::Neg,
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
    add_blocks(
        ctx,
        "labs",
        vec![i64_id],
        vec![i64_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 0,
                    },
                    InstructionV2::CompareAt {
                        ty: i64_id,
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
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::IntOpAt {
                        ty: i64_id,
                        op: IntOp::Neg,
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

// --- context ---
// Shared state and registration helpers for the C++20 builtin module.

/// State shared by the modules that build the C++20 standard library.
struct BuiltinsCtx<'a> {
    functions: &'a mut Vec<FunctionIrV2>,
    exports: &'a mut Vec<ExportFunc>,
    span: SourceSpan,
    bool_id: TypeId,
    i8_id: TypeId,
    u8_id: TypeId,
    i32_id: TypeId,
    i64_id: TypeId,
    u64_id: TypeId,
    f64_id: TypeId,
    str_id: TypeId,
    void_ptr: TypeId,
    const_void_ptr: TypeId,
    char_ptr: TypeId,
    const_char_ptr: TypeId,
    u8_ptr: TypeId,
    const_u8_ptr: TypeId,
    u8_slice: TypeId,
}

/// Registers a single-block builtin and its public export.
fn add_simple(
    ctx: &mut BuiltinsCtx<'_>,
    name: &str,
    params: Vec<TypeId>,
    results: Vec<TypeId>,
    insts: Vec<InstructionV2>,
) {
    let idx = ctx.functions.len();
    let ret_cnt = results.len();
    ctx.functions.push(FunctionIrV2 {
        name: name.to_owned(),
        params: params.clone(),
        results: results.clone(),
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: insts,
            terminator: TerminatorV2::Return { count: ret_cnt },
        }],
    });
    ctx.exports.push(ExportFunc {
        symbol: name.to_owned(),
        local_fn_idx: idx,
        params,
        results,
        is_public: true,
        is_hidden: false,
        source: Some(ctx.span.clone()),
    });
}

/// Registers a builtin from explicit IR blocks and its public export.
fn add_blocks(
    ctx: &mut BuiltinsCtx<'_>,
    name: &str,
    params: Vec<TypeId>,
    results: Vec<TypeId>,
    blocks: Vec<BlockIrV2>,
) {
    let idx = ctx.functions.len();
    ctx.functions.push(FunctionIrV2 {
        name: name.to_owned(),
        params: params.clone(),
        results: results.clone(),
        entry: 0,
        blocks,
    });
    ctx.exports.push(ExportFunc {
        symbol: name.to_owned(),
        local_fn_idx: idx,
        params,
        results,
        is_public: true,
        is_hidden: false,
        source: Some(ctx.span.clone()),
    });
}

// --- cstr_to_str ---
// C-string to string and byte to string builtins.

fn add_cstr_to_str_builtins(ctx: &mut BuiltinsCtx<'_>) {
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

fn add_byte_to_str_builtins(ctx: &mut BuiltinsCtx<'_>) {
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

// --- ctype ---
// C character classification builtins.

fn add_ctype_builtins(ctx: &mut BuiltinsCtx<'_>) {
    let span = ctx.span.clone();
    let bool_id = ctx.bool_id;
    let i32_id = ctx.i32_id;

    // 10. CType & abs helpers
    add_blocks(
        ctx,
        "isdigit",
        vec![i32_id],
        vec![i32_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstInt {
                        ty: i32_id,
                        bits: 48,
                    },
                    InstructionV2::CompareAt {
                        ty: i32_id,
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
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstInt {
                        ty: i32_id,
                        bits: 57,
                    },
                    InstructionV2::CompareAt {
                        ty: i32_id,
                        op: CompareOpV2::Le,
                        source: span.clone(),
                    },
                    InstructionV2::CastAt {
                        from: bool_id,
                        to: i32_id,
                        mode: CastMode::BoolToInt,
                        source: span.clone(),
                    },
                ],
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
    add_blocks(
        ctx,
        "isspace",
        vec![i32_id],
        vec![i32_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstInt {
                        ty: i32_id,
                        bits: 32,
                    },
                    InstructionV2::CompareAt {
                        ty: i32_id,
                        op: CompareOpV2::Eq,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 2,
                    if_false: 1,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstInt {
                        ty: i32_id,
                        bits: 9,
                    },
                    InstructionV2::CompareAt {
                        ty: i32_id,
                        op: CompareOpV2::Ge,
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
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstInt {
                        ty: i32_id,
                        bits: 13,
                    },
                    InstructionV2::CompareAt {
                        ty: i32_id,
                        op: CompareOpV2::Le,
                        source: span.clone(),
                    },
                    InstructionV2::CastAt {
                        from: bool_id,
                        to: i32_id,
                        mode: CastMode::BoolToInt,
                        source: span.clone(),
                    },
                ],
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

// --- io ---
// IO and formatting builtins.

fn add_io_builtins(ctx: &mut BuiltinsCtx<'_>) {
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

// --- math ---
// Math builtins.

fn add_math_builtins(ctx: &mut BuiltinsCtx<'_>) {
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

// --- memcmp ---
// memcmp builtin.

fn add_memcmp_builtins(ctx: &mut BuiltinsCtx<'_>) {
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

// --- memory ---
// Memory builtins.

fn add_memory_builtins(ctx: &mut BuiltinsCtx<'_>) {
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

// --- numeric_conv ---
// Numeric conversion builtins.

fn add_numeric_conversion_builtins(ctx: &mut BuiltinsCtx<'_>) {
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

// --- str_find ---
// Substring search builtin.

fn add_str_find_builtins(ctx: &mut BuiltinsCtx<'_>) {
    let span = ctx.span.clone();
    let i64_id = ctx.i64_id;
    let u64_id = ctx.u64_id;
    let str_id = ctx.str_id;

    // 11. __utiny_cpp_str_find(haystack: String, needle: String, start_pos: u64) -> u64 (u64::MAX == npos)
    add_blocks(
        ctx,
        "__utiny_cpp_str_find",
        vec![str_id, str_id, u64_id],
        vec![u64_id],
        vec![
            // b0: hlen = len(haystack), nlen = len(needle), pos = start_pos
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
                    InstructionV2::LoadLocal(2),
                    InstructionV2::CastAt {
                        from: u64_id,
                        to: i64_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(5),
                    InstructionV2::LoadLocal(4),
                    InstructionV2::LoadLocal(3),
                    InstructionV2::CompareAt {
                        ty: i64_id,
                        op: CompareOpV2::Gt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 5,
                    if_false: 1,
                },
            },
            // b1: limit = hlen - nlen; check i >= 0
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
                    InstructionV2::LoadLocal(5),
                    InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 0,
                    },
                    InstructionV2::CompareAt {
                        ty: i64_id,
                        op: CompareOpV2::Lt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 5,
                    if_false: 2,
                },
            },
            // b2: loop header i <= limit
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(5),
                    InstructionV2::LoadLocal(6),
                    InstructionV2::CompareAt {
                        ty: i64_id,
                        op: CompareOpV2::Le,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 3,
                    if_false: 5,
                },
            },
            // b3: compare slice(haystack, i, i + nlen) == needle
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
                    if_true: 6,
                    if_false: 4,
                },
            },
            // b4: i += 1
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(5),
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
                    InstructionV2::StoreLocal(5),
                ],
                terminator: TerminatorV2::Jump { target: 2 },
            },
            // b5: npos = u64::MAX
            BlockIrV2 {
                instructions: vec![InstructionV2::ConstInt {
                    ty: u64_id,
                    bits: u64::MAX,
                }],
                terminator: TerminatorV2::Return { count: 1 },
            },
            // b6: found at i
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

// --- str_rfind_contains ---
// Reverse substring search and containment builtins.

fn add_str_rfind_builtins(ctx: &mut BuiltinsCtx<'_>) {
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

fn add_str_contains_builtins(ctx: &mut BuiltinsCtx<'_>) {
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

// --- str_substr_compare ---
// Substring extraction and comparison builtins.

fn add_str_substr_builtins(ctx: &mut BuiltinsCtx<'_>) {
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

fn add_str_compare_builtins(ctx: &mut BuiltinsCtx<'_>) {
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

// --- str_to_cstr ---
// String to C-string builtin.

fn add_str_to_cstr_builtins(ctx: &mut BuiltinsCtx<'_>) {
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

// --- string_cmp ---
// String length and comparison builtins.

fn add_string_compare_builtins(ctx: &mut BuiltinsCtx<'_>) {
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

// --- strncmp ---
// strncmp builtin.

fn add_strncmp_builtins(ctx: &mut BuiltinsCtx<'_>) {
    let span = ctx.span.clone();
    let i8_id = ctx.i8_id;
    let u8_id = ctx.u8_id;
    let i32_id = ctx.i32_id;
    let u64_id = ctx.u64_id;
    let const_char_ptr = ctx.const_char_ptr;

    // 9. strncmp(const char* a, const char* b, u64 n) -> i32
    add_blocks(
        ctx,
        "strncmp",
        vec![const_char_ptr, const_char_ptr, u64_id],
        vec![i32_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::Local(3, u64_id),
                    InstructionV2::Local(4, u8_id),
                    InstructionV2::Local(5, u8_id),
                    InstructionV2::ConstInt {
                        ty: u64_id,
                        bits: 0,
                    },
                    InstructionV2::StoreLocal(3),
                ],
                terminator: TerminatorV2::Jump { target: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(3),
                    InstructionV2::LoadLocal(2),
                    InstructionV2::CompareAt {
                        ty: u64_id,
                        op: CompareOpV2::Lt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 2,
                    if_false: 6,
                },
            },
            BlockIrV2 {
                instructions: vec![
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
                    InstructionV2::StoreLocal(4),
                    InstructionV2::LoadLocal(1),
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
                    InstructionV2::StoreLocal(5),
                    InstructionV2::LoadLocal(4),
                    InstructionV2::LoadLocal(5),
                    InstructionV2::CompareAt {
                        ty: u8_id,
                        op: CompareOpV2::Ne,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 5,
                    if_false: 3,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(4),
                    InstructionV2::ConstInt { ty: u8_id, bits: 0 },
                    InstructionV2::CompareAt {
                        ty: u8_id,
                        op: CompareOpV2::Eq,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 5,
                    if_false: 4,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(3),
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
                    InstructionV2::StoreLocal(3),
                ],
                terminator: TerminatorV2::Jump { target: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(4),
                    InstructionV2::CastAt {
                        from: u8_id,
                        to: i32_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::LoadLocal(5),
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

// --- cpp20_stdlib_archive_fn ---
/// Marks every libcpp20-utiny export hidden (SPEC-ABI-001 6.4): the archive is
/// compiler support code. Its symbols stay linkable between utiny modules, but
/// they must not enter the program's C ABI surface -- a `putchar` wrapper would
/// redefine the host libc declaration that the internal body calls.
fn hide_stdlib_surface(mut module: ModuleIrV2) -> ModuleIrV2 {
    for export in &mut module.exports {
        export.is_hidden = true;
    }
    module
}

/// Returns the deterministic self-compiled `libcpp20-utiny` `.utlib` archive (compiled once per process).
pub fn cpp20_stdlib_archive() -> &'static VerifiedLibraryArchive {
    static ARCHIVE: OnceLock<VerifiedLibraryArchive> = OnceLock::new();
    ARCHIVE.get_or_init(|| {
        let m_bi = verify_module_ir_v2(hide_stdlib_surface(build_cpp20_builtins_module()))
            .expect("verify libcpp20.builtins");
        let archive = LibraryArchive::from_modules("libcpp20-utiny", "0.1.0", vec![m_bi])
            .expect("pack libcpp20-utiny");
        let bytes = archive.encode().expect("encode libcpp20-utiny");
        LibraryArchive::decode_and_verify(&bytes).expect("decode libcpp20-utiny")
    })
}

// --- is_unsupported_host_cpp_header_fn ---
/// Returns `true` for explicitly excluded host-dependent C++ / POSIX / Win32 headers (`SPEC-CPP-001 §4`).
pub fn is_unsupported_host_cpp_header(name: &str) -> bool {
    matches!(
        name,
        "thread"
            | "mutex"
            | "shared_mutex"
            | "condition_variable"
            | "future"
            | "atomic"
            | "latch"
            | "barrier"
            | "semaphore"
            | "stop_token"
            | "fstream"
           | "filesystem"
            // R2 decision 21/25: the <filesystem> virtual registrations are
            // gone; both spellings must be rejected at the profile boundary.
            | "experimental/filesystem"
           | "chrono"
            | "random"
            | "regex"
            | "unistd.h"
            | "fcntl.h"
            | "time.h"
            | "pthread.h"
            | "signal.h"
            | "sys/types.h"
            | "sys/stat.h"
            | "sys/socket.h"
            | "netinet/in.h"
            | "arpa/inet.h"
            | "windows.h"
    )
}

// --- virtual_cpp20_headers_fn ---
/// Deterministic offline virtual C++20/23 core STL headers.
pub fn virtual_cpp20_headers() -> BTreeMap<String, String> {
    let mut h = BTreeMap::new();

    h.insert(
        "<cstddef>".to_owned(),
        include_str!("../resources/cpp20_headers/cstddef.h").to_owned(),
    );
    h.insert(
        "<stddef.h>".to_owned(),
        "#pragma once\n#include <cstddef>\n".to_owned(),
    );

    h.insert(
        "<cstdint>".to_owned(),
        include_str!("../resources/cpp20_headers/cstdint.h").to_owned(),
    );
    h.insert(
        "<stdint.h>".to_owned(),
        "#pragma once\n#include <cstdint>\n".to_owned(),
    );

    h.insert(
        "<climits>".to_owned(),
        include_str!("../resources/cpp20_headers/climits.h").to_owned(),
    );
    h.insert(
        "<limits.h>".to_owned(),
        "#pragma once\n#include <climits>\n".to_owned(),
    );

    h.insert(
        "<cfloat>".to_owned(),
        include_str!("../resources/cpp20_headers/cfloat.h").to_owned(),
    );
    h.insert(
        "<float.h>".to_owned(),
        "#pragma once\n#include <cfloat>\n".to_owned(),
    );

    h.insert(
        "<limits>".to_owned(),
        include_str!("../resources/cpp20_headers/limits.h").to_owned(),
    );

    h.insert(
        "<cassert>".to_owned(),
        include_str!("../resources/cpp20_headers/cassert.h").to_owned(),
    );
    h.insert(
        "<assert.h>".to_owned(),
        "#pragma once\n#include <cassert>\n".to_owned(),
    );

    h.insert(
        "<cctype>".to_owned(),
        include_str!("../resources/cpp20_headers/cctype.h").to_owned(),
    );
    h.insert(
        "<ctype.h>".to_owned(),
        "#pragma once\n#include <cctype>\n".to_owned(),
    );

    h.insert(
        "<cstring>".to_owned(),
        include_str!("../resources/cpp20_headers/cstring.h").to_owned(),
    );
    h.insert(
        "<string.h>".to_owned(),
        "#pragma once\n#include <cstring>\n".to_owned(),
    );

    h.insert(
        "<cstdlib>".to_owned(),
        include_str!("../resources/cpp20_headers/cstdlib.h").to_owned(),
    );
    h.insert(
        "<stdlib.h>".to_owned(),
        "#pragma once\n#include <cstdlib>\n".to_owned(),
    );

    h.insert(
        "<cstdio>".to_owned(),
        include_str!("../resources/cpp20_headers/cstdio.h").to_owned(),
    );
    h.insert(
        "<stdio.h>".to_owned(),
        "#pragma once\n#include <cstdio>\n".to_owned(),
    );

    h.insert(
        "<cmath>".to_owned(),
        include_str!("../resources/cpp20_headers/cmath.h").to_owned(),
    );
    h.insert(
        "<math.h>".to_owned(),
        "#pragma once\n#include <cmath>\n".to_owned(),
    );

    h.insert(
        "<cerrno>".to_owned(),
        include_str!("../resources/cpp20_headers/cerrno.h").to_owned(),
    );

    h.insert(
        "<system_error>".to_owned(),
        include_str!("../resources/cpp20_headers/system_error.h").to_owned(),
    );

    h.insert(
        "<initializer_list>".to_owned(),
        include_str!("../resources/cpp20_headers/initializer_list.h").to_owned(),
    );

    h.insert(
        "<type_traits>".to_owned(),
        include_str!("../resources/cpp20_headers/type_traits.h").to_owned(),
    );

    h.insert(
        "<utility>".to_owned(),
        include_str!("../resources/cpp20_headers/utility.h").to_owned(),
    );

    h.insert(
        "<string>".to_owned(),
        include_str!("../resources/cpp20_headers/string.h").to_owned(),
    );

    h.insert(
        "<string_view>".to_owned(),
        include_str!("../resources/cpp20_headers/string_view.h").to_owned(),
    );

    h.insert(
        "<vector>".to_owned(),
        include_str!("../resources/cpp20_headers/vector.h").to_owned(),
    );

    h.insert(
        "<array>".to_owned(),
        include_str!("../resources/cpp20_headers/array.h").to_owned(),
    );

    h.insert(
        "<map>".to_owned(),
        include_str!("../resources/cpp20_headers/map.h").to_owned(),
    );

    h.insert(
        "<unordered_map>".to_owned(),
        include_str!("../resources/cpp20_headers/unordered_map.h").to_owned(),
    );

    h.insert(
        "<set>".to_owned(),
        include_str!("../resources/cpp20_headers/set.h").to_owned(),
    );

    h.insert(
        "<forward_list>".to_owned(),
        include_str!("../resources/cpp20_headers/forward_list.h").to_owned(),
    );

    h.insert(
        "<valarray>".to_owned(),
        include_str!("../resources/cpp20_headers/valarray.h").to_owned(),
    );

    h.insert(
        "<locale>".to_owned(),
        include_str!("../resources/cpp20_headers/locale.h").to_owned(),
    );

    h.insert(
        "<clocale>".to_owned(),
        include_str!("../resources/cpp20_headers/clocale.h").to_owned(),
    );

    h.insert(
        "<ios>".to_owned(),
        include_str!("../resources/cpp20_headers/ios.h").to_owned(),
    );

    h.insert(
        "<any>".to_owned(),
        include_str!("../resources/cpp20_headers/any.h").to_owned(),
    );

    h.insert(
        "<unordered_set>".to_owned(),
        include_str!("../resources/cpp20_headers/unordered_set.h").to_owned(),
    );

    h.insert(
        "<memory>".to_owned(),
        include_str!("../resources/cpp20_headers/memory.h").to_owned(),
    );

    h.insert(
        "<optional>".to_owned(),
        include_str!("../resources/cpp20_headers/optional.h").to_owned(),
    );

    h.insert(
        "<algorithm>".to_owned(),
        include_str!("../resources/cpp20_headers/algorithm.h").to_owned(),
    );

    h.insert(
        "<numeric>".to_owned(),
        include_str!("../resources/cpp20_headers/numeric.h").to_owned(),
    );

    h.insert(
        "<iterator>".to_owned(),
        include_str!("../resources/cpp20_headers/iterator.h").to_owned(),
    );

    h.insert(
        "<functional>".to_owned(),
        include_str!("../resources/cpp20_headers/functional.h").to_owned(),
    );

    h.insert(
        "<tuple>".to_owned(),
        include_str!("../resources/cpp20_headers/tuple.h").to_owned(),
    );

    h.insert(
        "<iostream>".to_owned(),
        include_str!("../resources/cpp20_headers/iostream.h").to_owned(),
    );

    h.insert(
        "<iosfwd>".to_owned(),
        include_str!("../resources/cpp20_headers/iosfwd.h").to_owned(),
    );

    h.insert(
        "<sstream>".to_owned(),
        include_str!("../resources/cpp20_headers/sstream.h").to_owned(),
    );

    h.insert(
        "<ostream>".to_owned(),
        "#pragma once\n#include <iostream>\n".to_owned(),
    );
    h.insert(
        "<istream>".to_owned(),
        "#pragma once\n#include <iostream>\n".to_owned(),
    );
    h.insert(
        "<iomanip>".to_owned(),
        "#pragma once\n#include <iostream>\n".to_owned(),
    );

    h.insert(
        "<exception>".to_owned(),
        "#pragma once\n#include <stdexcept>\n".to_owned(),
    );

    h.insert(
        "<stdexcept>".to_owned(),
        include_str!("../resources/cpp20_headers/stdexcept.h").to_owned(),
    );

    h.insert(
        "<new>".to_owned(),
        include_str!("../resources/cpp20_headers/new.h").to_owned(),
    );

    h
}

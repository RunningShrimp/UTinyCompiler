use super::*;

pub(super) fn build_cpp20_builtins_module() -> ModuleIrV2 {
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

    macro_rules! add_simple {
        ($name:expr, $params:expr, $results:expr, $insts:expr $(,)?) => {{
            let params: Vec<TypeId> = $params;
            let results: Vec<TypeId> = $results;
            let idx = functions.len();
            let ret_cnt = results.len();
            functions.push(FunctionIrV2 {
                name: $name.to_owned(),
                params: params.clone(),
                results: results.clone(),
                entry: 0,
                blocks: vec![BlockIrV2 {
                    instructions: $insts,
                    terminator: TerminatorV2::Return { count: ret_cnt },
                }],
            });
            exports.push(ExportFunc {
                symbol: $name.to_owned(),
                local_fn_idx: idx,
                params,
                results,
                is_public: true,
            });
        }};
    }

    macro_rules! add_blocks {
        ($name:expr, $params:expr, $results:expr, $blocks:expr $(,)?) => {{
            let params: Vec<TypeId> = $params;
            let results: Vec<TypeId> = $results;
            let idx = functions.len();
            functions.push(FunctionIrV2 {
                name: $name.to_owned(),
                params: params.clone(),
                results: results.clone(),
                entry: 0,
                blocks: $blocks,
            });
            exports.push(ExportFunc {
                symbol: $name.to_owned(),
                local_fn_idx: idx,
                params,
                results,
                is_public: true,
            });
        }};
    }

    // 1. IO builtins
    add_simple!(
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
    add_simple!(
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
    add_simple!(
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
    add_simple!(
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
    add_simple!(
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
    add_simple!(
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
    add_simple!(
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
    add_simple!(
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
        add_simple!(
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
        add_simple!(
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
    add_simple!(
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
    add_simple!(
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

    // 4. Memory builtins (malloc, calloc, realloc, free, memcpy, memmove)
    add_simple!(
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
    add_simple!(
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
    add_simple!(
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
    add_simple!(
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
        add_simple!(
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
    add_blocks!(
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
                        bits: 0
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
                        bits: 1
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

    // 6. memcmp(const void* a, const void* b, u64 n) -> i32
    add_blocks!(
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
                        bits: 0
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
                        bits: 1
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
                    bits: 0
                }],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );

    // 7. strlen(const char* s) -> u64
    add_blocks!(
        "strlen",
        vec![const_char_ptr],
        vec![u64_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::Local(1, u64_id),
                    InstructionV2::ConstInt {
                        ty: u64_id,
                        bits: 0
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
                        bits: 1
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
    add_blocks!(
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
                        bits: 0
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
                        bits: 1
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

    // 9. strncmp(const char* a, const char* b, u64 n) -> i32
    add_blocks!(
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
                        bits: 0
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
                        bits: 1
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
                    bits: 0
                }],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );

    // 10. CType & abs helpers
    add_blocks!(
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
                    bits: 0
                }],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );
    add_blocks!(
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
                        bits: 9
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
                    bits: 1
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
                    bits: 0
                }],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );
    for (name, lo, hi, delta) in [
        ("tolower", 65_u64, 90_u64, 32_u64),
        ("toupper", 97_u64, 122_u64, (-32_i32) as u32 as u64),
    ] {
        add_blocks!(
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
        add_blocks!(name, vec![i32_id], vec![i32_id], blocks);
    }
    add_blocks!(
        "abs",
        vec![i32_id],
        vec![i32_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstInt {
                        ty: i32_id,
                        bits: 0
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
    add_blocks!(
        "labs",
        vec![i64_id],
        vec![i64_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 0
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

    // 11. __utiny_cpp_str_find(haystack: String, needle: String, start_pos: u64) -> u64 (u64::MAX == npos)
    add_blocks!(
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
                        bits: 0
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
                        bits: 1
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

    // 12. __utiny_cpp_str_rfind(haystack: String, needle: String, max_pos: u64) -> u64
    add_blocks!(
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
                instructions: vec![InstructionV2::LoadLocal(6), InstructionV2::StoreLocal(5),],
                terminator: TerminatorV2::Jump { target: 4 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(5),
                    InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 0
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
                        bits: 1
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

    // 13. __utiny_cpp_str_contains(haystack: String, needle: String) -> bool
    let find_fn_idx = exports
        .iter()
        .find(|e| e.symbol == "__utiny_cpp_str_find")
        .expect("find")
        .local_fn_idx;
    add_simple!(
        "__utiny_cpp_str_contains",
        vec![str_id, str_id],
        vec![bool_id],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::LoadLocal(1),
            InstructionV2::ConstInt {
                ty: u64_id,
                bits: 0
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

    // 14. __utiny_cpp_str_substr(s: String, pos: u64, count: u64) -> String
    add_blocks!(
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
                instructions: vec![InstructionV2::LoadLocal(2), InstructionV2::StoreLocal(5),],
                terminator: TerminatorV2::Jump { target: 5 },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::LoadLocal(4), InstructionV2::StoreLocal(5),],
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

    // 15. __utiny_cpp_str_compare(a: String, b: String) -> i32
    add_blocks!(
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
                    bits: 1
                }],
                terminator: TerminatorV2::Return { count: 1 },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::ConstInt {
                    ty: i32_id,
                    bits: 0
                }],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );

    // 16. __utiny_cpp_str_to_cstr(s: String) -> const char*
    add_blocks!(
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
                        bits: 1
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
                        bits: 0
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
                        bits: 1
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

    // 17. __utiny_cpp_cstr_to_str(p: const char*) -> String
    let strlen_fn_idx = exports
        .iter()
        .find(|e| e.symbol == "strlen")
        .expect("strlen")
        .local_fn_idx;
    add_blocks!(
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
                        bits: 0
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
                        bits: 1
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

    // 18. __utiny_cpp_byte_to_str(ch: i8) -> String
    add_simple!(
        "__utiny_cpp_byte_to_str",
        vec![i8_id],
        vec![str_id],
        vec![
            InstructionV2::Local(1, u8_slice),
            InstructionV2::ConstInt {
                ty: i64_id,
                bits: 1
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
                bits: 0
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

    let mut module = ModuleIrV2 {
        module_id: "libcpp20.builtins".to_owned(),
        language_profile: CPP20_PROFILE.to_owned(),
        target: TARGET_VM64_V2.to_owned(),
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

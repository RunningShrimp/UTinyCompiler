use super::*;

pub fn build_libc_builtins_module() -> ModuleIrV2 {
    let mut table = TypeTable::new_v2();
    let unit_id = table.unit_id();
    let i32_id = table.i32_id();
    let u64_id = table.u64_id();
    let f64_id = table.f64_id();
    let bool_id = table.bool_id();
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
    let span = SourceSpan {
        file: "libc_builtins.c".to_owned(),
        start: 0,
        end: 1,
    };

    let mut functions = Vec::new();
    let mut exports = Vec::new();
    // ABI-SYM-02: compiler helpers keep the reserved utiny_ prefix and stay
    // hidden from the C ABI surface (SPEC-ABI-001 6.4).
    let is_compiler_helper = |name: &str| matches!(name, "utiny_isnan" | "utiny_isinf");
    let mut add_fn = |name: &str, params: Vec<_>, results: Vec<_>, insts: Vec<InstructionV2>| {
        let idx = functions.len();
        let ret_cnt = results.len();
        functions.push(FunctionIrV2 {
            name: name.to_owned(),
            params: params.clone(),
            results: results.clone(),
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions: insts,
                terminator: TerminatorV2::Return { count: ret_cnt },
            }],
        });
        exports.push(ExportFunc {
            symbol: name.to_owned(),
            local_fn_idx: idx,
            params,
            results,
            is_public: true,
            is_hidden: is_compiler_helper(name),
            source: Some(span.clone()),
        });
    };

    // malloc(size_t) -> void*
    add_fn(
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
    // calloc(size_t count, size_t size) -> void*
    add_fn(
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
    // realloc(void*, size_t) -> void*
    add_fn(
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
    // free(void*)
    add_fn(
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
    // memcpy / memmove: provenance-preserving memory copy (`MemoryStore::copy_within_or_between`)
    for name in ["memcpy", "memmove"] {
        add_fn(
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
    // putchar(int) -> int
    add_fn(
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
    // Unary math builtins
    for (name, op) in [
        ("fabs", StdlibBuiltinOp::MathFabs),
        ("floor", StdlibBuiltinOp::MathFloor),
        ("ceil", StdlibBuiltinOp::MathCeil),
        ("sqrt", StdlibBuiltinOp::MathSqrt),
        ("sin", StdlibBuiltinOp::MathSin),
        ("cos", StdlibBuiltinOp::MathCos),
    ] {
        add_fn(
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
    // Binary math builtins
    for (name, op) in [
        ("pow", StdlibBuiltinOp::MathPow),
        ("fmod", StdlibBuiltinOp::MathFmod),
    ] {
        add_fn(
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
    // utiny_isnan(double) -> int (x != x)
    add_fn(
        "utiny_isnan",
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
    // utiny_isinf(double) -> int (fabs(x) > DBL_MAX)
    add_fn(
        "utiny_isinf",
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

    let mut module = ModuleIrV2 {
        module_id: "libc.builtins".to_owned(),
        language_profile: C11_V3_PROFILE.to_owned(),
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:libc-utiny-v1".to_owned(),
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
        data_exports: Vec::new(),
        asm_units: Vec::new(),
    };
    module.interface_digest = module.compute_interface_digest();
    module
}

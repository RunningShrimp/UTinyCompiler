//! utiny_abi.h generation (SPEC-ABI-001 section 4.6, ABI-LAYOUT-08).

use utiny_backend::abi_header::{ABI_HEADER_NAME, emit_abi_header, emit_abi_header_for_modules};
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_VM64_V2, register_profile_descriptor,
};
use utiny_ir::v2::{
    BlockIrV2, ExportFunc, FunctionIrV2, InstructionV2, ModuleIrV2, NominalId, StructFieldDef,
    TerminatorV2, TypeId, TypeKind, TypeTable, VerifiedModuleIrV2, verify_module_ir_v2,
};

const PROFILE: &str = "minilang/0.1";

fn register_minilang() {
    register_profile_descriptor(ProfileDescriptor {
        profile: PROFILE.to_owned(),
        language_family: "minilang".to_owned(),
        target: TARGET_VM64_V2.to_owned(),
        ir_version: IrVersion::V2,
        supports_workspace_manifest: true,
        allow_inserted_lex_spans: false,
        header_extensions: Vec::new(),
        source_extensions: vec![".mlang".to_owned()],
        entry_policy: EntrySignaturePolicy::I32Return,
        supports_stdlib: false,
        supports_parallel_modules: true,
        supports_multi_error_recovery: true,
    });
}

struct FuncSpec {
    symbol: &'static str,
    params: Vec<TypeId>,
    results: Vec<TypeId>,
    public: bool,
    body: Vec<InstructionV2>,
}

fn spec(
    symbol: &'static str,
    params: Vec<TypeId>,
    results: Vec<TypeId>,
    body: Vec<InstructionV2>,
) -> FuncSpec {
    FuncSpec {
        symbol,
        params,
        results,
        public: true,
        body,
    }
}

fn i32_const(ty: TypeId) -> InstructionV2 {
    InstructionV2::ConstInt { ty, bits: 0 }
}

fn build_module_raw(table: TypeTable, specs: Vec<FuncSpec>) -> ModuleIrV2 {
    register_minilang();
    let functions = specs
        .iter()
        .enumerate()
        .map(|(index, spec)| FunctionIrV2 {
            name: format!("f{index}_{}", spec.symbol),
            params: spec.params.clone(),
            results: spec.results.clone(),
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions: spec.body.clone(),
                terminator: TerminatorV2::Return {
                    count: spec.results.len(),
                },
            }],
        })
        .collect();
    let exports = specs
        .iter()
        .enumerate()
        .map(|(index, spec)| ExportFunc {
            symbol: spec.symbol.to_owned(),
            local_fn_idx: index,
            params: spec.params.clone(),
            results: spec.results.clone(),
            is_public: spec.public,
            is_hidden: false,
            source: None,
        })
        .collect();
    let mut module = ModuleIrV2 {
        module_id: "abi".to_owned(),
        language_profile: PROFILE.to_owned(),
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:abi".to_owned(),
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

fn build_module(table: TypeTable, specs: Vec<FuncSpec>) -> VerifiedModuleIrV2 {
    verify_module_ir_v2(build_module_raw(table, specs)).expect("fixture module must verify")
}

#[test]
fn test_abi_header_01_golden_single_export() {
    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let module = build_module(
        table,
        vec![spec(
            "abi_add",
            vec![i32_ty, i32_ty],
            vec![i32_ty],
            vec![i32_const(i32_ty)],
        )],
    );
    let header = emit_abi_header(&module).expect("header generation must succeed");
    let expected = concat!(
        "/*\n",
        " * utiny_abi.h \u{2014} generated from a verified utiny module by utiny.abi.v1 (1.0).\n",
        " * Deterministic output (SPEC-ABI-001 ABI-LAYOUT-08); do not edit by hand.\n */\n",
        "#ifndef UTINY_ABI_H\n#define UTINY_ABI_H\n\n",
        "#include <stdbool.h>\n#include <stdint.h>\n\n",
        "#ifdef __cplusplus\nextern \"C\" {\n#endif\n\n",
        "typedef struct utiny_string { const char *ptr; uint64_t len; } utiny_string;\n",
        "typedef struct utiny_slice { void *ptr; uint64_t len; uint64_t cap; } utiny_slice;\n\n",
        "int32_t abi_add(int32_t arg0, int32_t arg1);\n",
        "\n",
        "#ifdef __cplusplus\n}\n#endif\n\n",
        "#endif /* UTINY_ABI_H */\n",
    );
    assert_eq!(header, expected, "the emitted header must stay byte-stable");
    assert_eq!(ABI_HEADER_NAME, "utiny_abi.h");
}

#[test]
fn test_abi_header_02_spells_the_abi_stable_surface() {
    let mut table = TypeTable::new_v2();
    let i8_ty = table.i8_id();
    let u8_ty = table.u8_id();
    let i16_ty = table.i16_id();
    let u16_ty = table.u16_id();
    let bool_ty = table.bool_id();
    let f32_ty = table.f32_id();
    let f64_ty = table.f64_id();
    let i32_ty = table.i32_id();
    let string_ty = table.string_id();
    let c64_ty = table.complex64_id();
    let ptr_ty = table.push_raw(TypeKind::Pointer {
        target: i32_ty,
        qualifiers: Default::default(),
        allow_arithmetic: false,
    });
    let fn_ty = table.push_raw(TypeKind::Func {
        params: vec![i32_ty, i32_ty],
        results: vec![i32_ty],
        is_closure: false,
    });
    let alpha = spec(
        "abi_alpha",
        vec![
            i8_ty, u8_ty, i16_ty, u16_ty, bool_ty, f32_ty, f64_ty, ptr_ty, string_ty, c64_ty,
        ],
        vec![i32_ty],
        vec![i32_const(i32_ty)],
    );
    let beta = spec(
        "abi_beta",
        Vec::new(),
        vec![string_ty],
        vec![InstructionV2::ConstString(Vec::new())],
    );
    let gamma = spec("abi_gamma", Vec::new(), Vec::new(), Vec::new());
    let delta = spec(
        "abi_delta",
        vec![fn_ty],
        vec![i32_ty],
        vec![i32_const(i32_ty)],
    );
    let module = build_module(table, vec![delta, gamma, beta, alpha]);
    let header = emit_abi_header(&module).expect("header generation must succeed");
    for needle in [
        "int32_t abi_alpha(int8_t arg0, uint8_t arg1, int16_t arg2, uint16_t arg3, bool arg4, float arg5, double arg6, void * arg7, utiny_string arg8, float _Complex arg9);",
        "utiny_string abi_beta(void);",
        "void abi_gamma(void);",
        "typedef int32_t (*utiny_fn_",
    ] {
        assert!(header.contains(needle), "missing {needle:?} in:\n{header}");
    }
    let typedef_line = header
        .lines()
        .find(|line| line.starts_with("typedef int32_t (*utiny_fn_"))
        .expect("a function-pointer typedef must be emitted");
    let name = typedef_line
        .split("(*")
        .nth(1)
        .and_then(|rest| rest.split(')').next())
        .expect("typedef name");
    assert!(
        typedef_line.ends_with(")(int32_t, int32_t);"),
        "{typedef_line}"
    );
    assert!(
        header.contains(&format!("int32_t abi_delta({name} arg0);")),
        "the export must reuse the typedef:\n{header}"
    );
    assert!(
        !header.contains("utiny_slice arg"),
        "no by-value slice may be spelled"
    );
    assert!(header.find("abi_alpha").unwrap() < header.find("abi_beta").unwrap());
}

#[test]
fn test_abi_header_03_byte_identical_across_export_order() {
    let first_table = TypeTable::new_v2();
    let first_i32 = first_table.i32_id();
    let first = build_module(
        first_table,
        vec![
            spec(
                "abi_a",
                Vec::new(),
                vec![first_i32],
                vec![i32_const(first_i32)],
            ),
            spec(
                "abi_b",
                Vec::new(),
                vec![first_i32],
                vec![i32_const(first_i32)],
            ),
        ],
    );
    let second_table = TypeTable::new_v2();
    let second_i32 = second_table.i32_id();
    let second = build_module(
        second_table,
        vec![
            spec(
                "abi_b",
                Vec::new(),
                vec![second_i32],
                vec![i32_const(second_i32)],
            ),
            spec(
                "abi_a",
                Vec::new(),
                vec![second_i32],
                vec![i32_const(second_i32)],
            ),
        ],
    );
    let first_header = emit_abi_header(&first).expect("first header");
    let second_header = emit_abi_header(&second).expect("second header");
    assert_eq!(first_header, second_header);
    assert!(first_header.contains("int32_t abi_a(void);\nint32_t abi_b(void);\n"));
}

#[test]
fn test_abi_header_04_private_exports_are_omitted() {
    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let mut private = spec("hidden", Vec::new(), vec![i32_ty], vec![i32_const(i32_ty)]);
    private.public = false;
    let module = build_module(
        table,
        vec![
            spec(
                "abi_shown",
                Vec::new(),
                vec![i32_ty],
                vec![i32_const(i32_ty)],
            ),
            private,
        ],
    );
    let header = emit_abi_header(&module).expect("header generation must succeed");
    assert!(header.contains("int32_t abi_shown(void);"));
    assert!(
        !header.contains("hidden"),
        "private exports must not leak:\n{header}"
    );
}

fn expect_code(table: TypeTable, specs: Vec<FuncSpec>, code: &str) -> String {
    let module = build_module(table, specs);
    let err = emit_abi_header(&module).expect_err("fixture must be rejected");
    assert_eq!(err.code, code, "{}", err.message);
    err.message
}

/// The C ABI surface rules now run during module verification (P3.1u), so a
/// fixture that violates them never reaches the header emitter.
fn expect_verify_code(table: TypeTable, specs: Vec<FuncSpec>, code: &str) -> String {
    let error = verify_module_ir_v2(build_module_raw(table, specs))
        .expect_err("fixture module must be rejected at check time");
    assert_eq!(error.code, code, "{}", error.message);
    error.message
}

#[test]
fn test_abi_header_05_by_value_slice_is_rejected() {
    let mut table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let slice_ty = table.push_raw(TypeKind::Slice { elem: i32_ty });
    let message = expect_verify_code(
        table,
        vec![spec(
            "abi_s",
            vec![slice_ty],
            vec![i32_ty],
            vec![i32_const(i32_ty)],
        )],
        "E-ABI-TYPE-UNSUPPORTED",
    );
    assert!(message.contains("slice"), "{message}");
}

#[test]
fn test_abi_header_06_handles_and_closures_are_rejected() {
    let mut table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let map_ty = table.push_raw(TypeKind::Map {
        key: i32_ty,
        value: i32_ty,
    });
    let message = expect_verify_code(
        table,
        vec![spec("abi_m", vec![map_ty], Vec::new(), Vec::new())],
        "E-ABI-HANDLE-ESCAPE",
    );
    assert!(message.contains("runtime handle"), "{message}");

    let mut table = TypeTable::new_v2();
    let closure_ty = table.push_raw(TypeKind::Func {
        params: Vec::new(),
        results: Vec::new(),
        is_closure: true,
    });
    let message = expect_verify_code(
        table,
        vec![spec("abi_c", vec![closure_ty], Vec::new(), Vec::new())],
        "E-ABI-HANDLE-ESCAPE",
    );
    assert!(message.contains("runtime handle"), "{message}");
}

#[test]
fn test_abi_header_07_aggregates_multi_results_and_symbols_are_rejected() {
    let mut table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let struct_ty = table.push_raw(TypeKind::Struct {
        nominal_id: NominalId {
            profile: PROFILE.to_owned(),
            file: "abi.mlang".to_owned(),
            name: "S".to_owned(),
            def_digest: "sha256:S".to_owned(),
        },
        fields: vec![StructFieldDef {
            name: "x".to_owned(),
            ty: i32_ty,
            byte_offset: 0,
            bitfield: None,
            embedded: false,
        }],
        size: 4,
        align: 4,
        has_flex_array: false,
        flex_member: None,
    });
    let message = expect_code(
        table,
        vec![spec("abi_g", vec![struct_ty], Vec::new(), Vec::new())],
        "E-ABI-CC-UNSUPPORTED",
    );
    assert!(message.contains("aggregate"), "{message}");

    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let message = expect_verify_code(
        table,
        vec![spec(
            "abi_two",
            Vec::new(),
            vec![i32_ty, i32_ty],
            vec![i32_const(i32_ty), i32_const(i32_ty)],
        )],
        "E-ABI-TYPE-UNSUPPORTED",
    );
    assert!(message.contains("2 values"), "{message}");

    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let module = build_module_raw(
        table,
        vec![spec(
            "9bad",
            Vec::new(),
            vec![i32_ty],
            vec![i32_const(i32_ty)],
        )],
    );
    let error = verify_module_ir_v2(module).expect_err("invalid export name must be rejected");
    assert_eq!(error.code, "E-ABI-SYMBOL-INVALID");
    assert!(error.message.contains("ABI-SYM-01"), "{error:?}");

    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let message = expect_code(
        table,
        vec![
            spec("abi_dup", Vec::new(), vec![i32_ty], vec![i32_const(i32_ty)]),
            spec("abi_dup", Vec::new(), vec![i32_ty], vec![i32_const(i32_ty)]),
        ],
        "E-ABI-SYMBOL-COLLISION",
    );
    assert!(message.contains("exported more than once"), "{message}");
}

#[test]
fn test_abi_header_08_c11_compiler_accepts_the_header() {
    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let string_ty = table.string_id();
    let module = build_module(
        table,
        vec![
            spec(
                "abi_add",
                vec![i32_ty, i32_ty],
                vec![i32_ty],
                vec![i32_const(i32_ty)],
            ),
            spec(
                "abi_echo",
                vec![string_ty],
                vec![string_ty],
                vec![InstructionV2::LoadLocal(0)],
            ),
        ],
    );
    let header = emit_abi_header(&module).expect("header generation must succeed");
    let dir = std::env::temp_dir().join(format!("utiny-abi-header-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    std::fs::write(dir.join(ABI_HEADER_NAME), &header).expect("write header");
    std::fs::write(
        dir.join("consumer.c"),
        "#include \"utiny_abi.h\"\nint main(void) { return 0; }\n",
    )
    .expect("write consumer");
    let output = std::process::Command::new("clang")
        .args(["-std=c11", "-fsyntax-only", "consumer.c"])
        .current_dir(&dir)
        .output();
    let _ = std::fs::remove_dir_all(&dir);
    match output {
        Ok(output) => assert!(
            output.status.success(),
            "clang rejected the header: {}",
            String::from_utf8_lossy(&output.stderr)
        ),
        Err(err) => eprintln!("skipping clang check: {err}"),
    }
}

#[test]
fn test_abi_header_04_merges_modules_in_symbol_order() {
    let table_b = TypeTable::new_v2();
    let ib = table_b.i32_id();
    let first = build_module(
        table_b,
        vec![spec("abi_b", Vec::new(), vec![ib], vec![i32_const(ib)])],
    );
    let table_a = TypeTable::new_v2();
    let ia = table_a.i32_id();
    let second = build_module(
        table_a,
        vec![spec("abi_a", Vec::new(), vec![ia], vec![i32_const(ia)])],
    );
    let header = emit_abi_header_for_modules(&[first, second]).expect("merged header");
    let a = header
        .find("int32_t abi_a(void);")
        .expect("abi_a prototype");
    let b = header
        .find("int32_t abi_b(void);")
        .expect("abi_b prototype");
    assert!(a < b, "public exports are ordered by symbol:\n{header}");
}

#[test]
fn test_abi_header_05_duplicate_export_across_modules_is_rejected() {
    let make = || {
        let table = TypeTable::new_v2();
        let ty = table.i32_id();
        build_module(
            table,
            vec![spec("abi_dup", Vec::new(), vec![ty], vec![i32_const(ty)])],
        )
    };
    let err = emit_abi_header_for_modules(&[make(), make()])
        .expect_err("a symbol exported by two modules must be rejected");
    assert_eq!(err.code, "E-ABI-SYMBOL-COLLISION", "{err:?}");
    assert!(err.message.contains("ABI-SYM-06"), "{err:?}");
}

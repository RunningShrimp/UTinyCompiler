//! utiny abi dump backend manifest (SPEC-ABI-001 ABI-SYM-09).
//!
//! TDD: these tests must fail before the manifest exists and pass after.

use utiny_backend::abi_manifest::emit_abi_manifest;
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_VM64_V2, register_profile_descriptor,
};
use utiny_core::serde_json::{Value, from_str};
use utiny_ir::v2::{
    BlockIrV2, ExportFunc, FunctionIrV2, InstructionV2, ModuleIrV2, TerminatorV2, TypeId, TypeKind,
    TypeTable, VerifiedModuleIrV2, verify_module_ir_v2,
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

/// One export under test: symbol, params, results and the function body.
type Export = (&'static str, Vec<TypeId>, Vec<TypeId>, Vec<InstructionV2>);

fn spec(
    symbol: &'static str,
    params: Vec<TypeId>,
    results: Vec<TypeId>,
    body: Vec<InstructionV2>,
) -> Export {
    (symbol, params, results, body)
}

fn i32_const(ty: TypeId) -> InstructionV2 {
    InstructionV2::ConstInt { ty, bits: 0 }
}

fn build_module_raw(table: TypeTable, specs: Vec<Export>) -> ModuleIrV2 {
    register_minilang();
    let functions = specs
        .iter()
        .enumerate()
        .map(|(index, spec)| FunctionIrV2 {
            name: format!("f{index}_{}", spec.0),
            params: spec.1.clone(),
            results: spec.2.clone(),
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions: spec.3.clone(),
                terminator: TerminatorV2::Return {
                    count: spec.2.len(),
                },
            }],
        })
        .collect();
    let exports = specs
        .iter()
        .enumerate()
        .map(|(index, spec)| ExportFunc {
            symbol: spec.0.to_owned(),
            local_fn_idx: index,
            params: spec.1.clone(),
            results: spec.2.clone(),
            is_public: true,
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

fn build_module(table: TypeTable, specs: Vec<Export>) -> VerifiedModuleIrV2 {
    verify_module_ir_v2(build_module_raw(table, specs)).expect("fixture module must verify")
}

fn parse(modules: &[VerifiedModuleIrV2]) -> Value {
    let text = emit_abi_manifest(modules).expect("manifest generation must succeed");
    from_str(&text).expect("manifest must be valid JSON")
}

fn names(value: &Value) -> Vec<String> {
    value["symbols"]
        .as_array()
        .expect("symbols array")
        .iter()
        .map(|symbol| symbol["symbol"].as_str().expect("symbol string").to_owned())
        .collect()
}

#[test]
fn test_abi_manifest_01_lists_public_exports_in_symbol_order() {
    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let module = build_module(
        table,
        vec![
            spec(
                "abi_b",
                vec![i32_ty, i32_ty],
                vec![i32_ty],
                vec![i32_const(i32_ty)],
            ),
            spec("abi_a", Vec::new(), vec![i32_ty], vec![i32_const(i32_ty)]),
        ],
    );
    let value = parse(&[module]);
    assert_eq!(value["abi"], "utiny.abi.v1");
    assert_eq!(value["abi_version"], "1.0");
    assert_eq!(names(&value), ["abi_a", "abi_b"]);
    let symbols = value["symbols"].as_array().expect("symbols");
    assert_eq!(symbols[0]["params"], Value::Array(Vec::new()));
    assert_eq!(
        symbols[0]["results"],
        Value::Array(vec![Value::from("i32")])
    );
    assert_eq!(
        symbols[1]["params"],
        Value::Array(vec![Value::from("i32"), Value::from("i32")])
    );
    let digest = symbols[0]["layout_digest"].as_str().expect("digest");
    assert!(
        digest.starts_with("sha256:") && digest.len() == 7 + 64,
        "unexpected layout digest {digest}"
    );
}

#[test]
fn test_abi_manifest_02_merges_modules_and_rejects_duplicate_symbols() {
    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let a = build_module(
        table,
        vec![spec(
            "abi_a",
            Vec::new(),
            vec![i32_ty],
            vec![i32_const(i32_ty)],
        )],
    );
    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let b = build_module(
        table,
        vec![spec(
            "abi_b",
            Vec::new(),
            vec![i32_ty],
            vec![i32_const(i32_ty)],
        )],
    );
    assert_eq!(names(&parse(&[a, b])), ["abi_a", "abi_b"]);

    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let a = build_module(
        table,
        vec![spec(
            "abi_a",
            Vec::new(),
            vec![i32_ty],
            vec![i32_const(i32_ty)],
        )],
    );
    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let duplicate = build_module(
        table,
        vec![spec(
            "abi_a",
            Vec::new(),
            vec![i32_ty],
            vec![i32_const(i32_ty)],
        )],
    );
    let error = emit_abi_manifest(&[a, duplicate]).expect_err("duplicate export must be rejected");
    assert_eq!(error.code, "E-ABI-SYMBOL-COLLISION");
    assert!(error.message.contains("ABI-SYM-06"), "{}", error.message);
}

#[test]
fn test_abi_manifest_03_is_byte_identical_across_export_order() {
    let build = |reverse: bool| {
        let table = TypeTable::new_v2();
        let i32_ty = table.i32_id();
        let mut specs = vec![
            spec("abi_a", Vec::new(), vec![i32_ty], vec![i32_const(i32_ty)]),
            spec(
                "abi_b",
                vec![i32_ty, i32_ty],
                vec![i32_ty],
                vec![i32_const(i32_ty)],
            ),
        ];
        if reverse {
            specs.reverse();
        }
        build_module(table, specs)
    };
    let first = emit_abi_manifest(&[build(false)]).expect("manifest");
    let second = emit_abi_manifest(&[build(true)]).expect("manifest");
    assert_eq!(first, second, "export order must not change the manifest");
    assert!(
        first.contains("\"abi_a\"") && first.contains("\"abi_b\""),
        "the manifest must list both exports: {first}"
    );
}

#[test]
fn test_abi_manifest_04_rejects_types_without_a_c_representation() {
    let mut table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let slice_ty = table.push_raw(TypeKind::Slice { elem: i32_ty });
    // The surface rule now rejects this module at check time (P3.1u); the
    // manifest never sees a verified module with a by-value slice.
    let error = verify_module_ir_v2(build_module_raw(
        table,
        vec![spec("abi_slice", vec![slice_ty], Vec::new(), Vec::new())],
    ))
    .expect_err("by-value slice must be rejected");
    assert_eq!(error.code, "E-ABI-TYPE-UNSUPPORTED");
}

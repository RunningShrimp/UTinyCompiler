//! ABI export surface: public module exports are validated against the C ABI
//! boundary rules at check time (ABI-BOUND-10, SLICE-02, ABI-LAYOUT-07,
//! ABI-CC-06, ABI-LAYOUT-05), before header, manifest or codegen work starts.
//!
//! The same type-face predicates guard native imports in the linker; these
//! tests pin the export direction and the hidden/private exemptions.

use std::sync::Once;

use utiny_core::diagnostic::Diagnostic;
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_VM64_V2, register_profile_descriptor,
};
use utiny_ir::v2::{
    BlockIrV2, ChanDir, ExportFunc, FunctionIrV2, ModuleIrV2, NominalId, Qualifiers,
    StructFieldDef, TaggedVariantDef, TerminatorV2, TypeId, TypeKind, TypeTable,
    verify_module_ir_v2,
};

const PROFILE: &str = "minilang/0.1";
const I32: TypeId = TypeId(6);
const I64: TypeId = TypeId(8);
const STRING: TypeId = TypeId(14);

static REGISTER: Once = Once::new();

fn ensure_profile() {
    REGISTER.call_once(|| {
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
    });
}

fn nominal(name: &str) -> NominalId {
    NominalId {
        profile: PROFILE.to_owned(),
        file: "decl.mlang".to_owned(),
        name: name.to_owned(),
        def_digest: format!("sha256:{name}"),
    }
}

fn table_with_map() -> (TypeTable, TypeId) {
    let mut table = TypeTable::new_v2();
    let map = table.intern(TypeKind::Map {
        key: I64,
        value: I64,
    });
    (table, map)
}

fn module_with(
    table: TypeTable,
    symbol: &str,
    params: Vec<TypeId>,
    results: Vec<TypeId>,
    is_public: bool,
    is_hidden: bool,
) -> ModuleIrV2 {
    ensure_profile();
    let function = FunctionIrV2 {
        name: "f0".to_owned(),
        params: params.clone(),
        results: results.clone(),
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Return {
                count: results.len(),
            },
        }],
    };
    let export = ExportFunc {
        symbol: symbol.to_owned(),
        local_fn_idx: 0,
        params,
        results,
        is_public,
        is_hidden,
        source: None,
    };
    let mut module = ModuleIrV2 {
        module_id: "m_export".to_owned(),
        language_profile: PROFILE.to_owned(),
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:export".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: table,
        exports: vec![export],
        imports: Vec::new(),
        functions: vec![function],
        init_functions: Vec::new(),
        itables: Vec::new(),
        data_exports: Vec::new(),
        asm_units: Vec::new(),
    };
    module.interface_digest = module.compute_interface_digest();
    module
}

fn expect_code(module: ModuleIrV2, code: &str) -> Box<Diagnostic> {
    let err = verify_module_ir_v2(module).expect_err("public export surface must be rejected");
    assert_eq!(err.code, code, "{err:?}");
    assert_eq!(err.category, "project_config", "{err:?}");
    assert_eq!(err.stage, "link", "{err:?}");
    err
}

#[test]
fn test_p31u_01_export_parameter_handle_escape() {
    let (mut table, map) = table_with_map();
    let chan = table.intern(TypeKind::Chan {
        elem: I64,
        dir: ChanDir::Both,
    });
    let err = expect_code(
        module_with(
            table,
            "abi_map_param",
            vec![map, chan],
            Vec::new(),
            true,
            false,
        ),
        "E-ABI-HANDLE-ESCAPE",
    );
    assert!(err.message.contains("ABI-BOUND-10"), "{}", err.message);
    assert!(err.message.contains("parameter 0"), "{}", err.message);
}

#[test]
fn test_p31u_02_export_result_closure_handle_escape() {
    let mut table = TypeTable::new_v2();
    let closure = table.intern(TypeKind::Func {
        params: vec![I32],
        results: vec![I32],
        is_closure: true,
    });
    let err = expect_code(
        module_with(
            table,
            "abi_closure_result",
            Vec::new(),
            vec![closure],
            true,
            false,
        ),
        "E-ABI-HANDLE-ESCAPE",
    );
    assert!(err.message.contains("ABI-BOUND-10"), "{}", err.message);
    assert!(err.message.contains("result 0"), "{}", err.message);
}

#[test]
fn test_p31u_03_export_slice_by_value() {
    let mut table = TypeTable::new_v2();
    let slice = table.intern(TypeKind::Slice { elem: I64 });
    let err = expect_code(
        module_with(
            table,
            "abi_slice_param",
            vec![slice],
            Vec::new(),
            true,
            false,
        ),
        "E-ABI-TYPE-UNSUPPORTED",
    );
    assert!(err.message.contains("SLICE-02"), "{}", err.message);
    assert!(err.message.contains("parameter 0"), "{}", err.message);
}

#[test]
fn test_p31u_04_export_tagged_enum_by_value() {
    let mut table = TypeTable::new_v2();
    let tagged = table.intern(TypeKind::TaggedEnum {
        nominal_id: nominal("Tagged"),
        variants: vec![TaggedVariantDef {
            name: "A".to_owned(),
            tag: 0,
            payload: vec![I64],
        }],
    });
    let err = expect_code(
        module_with(
            table,
            "abi_tagged_result",
            Vec::new(),
            vec![tagged],
            true,
            false,
        ),
        "E-ABI-TYPE-UNSUPPORTED",
    );
    assert!(err.message.contains("ABI-LAYOUT-07"), "{}", err.message);
    assert!(err.message.contains("result 0"), "{}", err.message);
}

#[test]
fn test_p31u_05_export_multi_value_return() {
    let table = TypeTable::new_v2();
    let err = expect_code(
        module_with(
            table,
            "abi_two_results",
            Vec::new(),
            vec![I32, I32],
            true,
            false,
        ),
        "E-ABI-TYPE-UNSUPPORTED",
    );
    assert!(err.message.contains("ABI-CC-06"), "{}", err.message);
    assert!(err.message.contains("multi-value"), "{}", err.message);
}

#[test]
fn test_p31u_06_nested_aggregate_handle_escape() {
    let (mut table, map) = table_with_map();
    let holder = table.intern(TypeKind::Struct {
        nominal_id: nominal("Holder"),
        fields: vec![StructFieldDef {
            name: "inner".to_owned(),
            ty: map,
            byte_offset: 0,
            bitfield: None,
            embedded: false,
        }],
        size: 8,
        align: 8,
        has_flex_array: false,
        flex_member: None,
    });
    let err = expect_code(
        module_with(
            table,
            "abi_holder_param",
            vec![holder],
            Vec::new(),
            true,
            false,
        ),
        "E-ABI-HANDLE-ESCAPE",
    );
    assert!(err.message.contains("ABI-BOUND-10"), "{}", err.message);
}

#[test]
fn test_p31u_07_pointer_and_string_and_hidden_pass() {
    let (mut table, _map) = table_with_map();
    let scalar_ptr = table.intern(TypeKind::Pointer {
        target: I64,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: true,
    });
    verify_module_ir_v2(module_with(
        table,
        "abi_scalar_ptr",
        vec![scalar_ptr, STRING],
        Vec::new(),
        true,
        false,
    ))
    .expect("a scalar pointer and a by-value String are ABI-stable");

    let (table, map) = table_with_map();
    verify_module_ir_v2(module_with(
        table,
        "abi_hidden_map",
        vec![map],
        Vec::new(),
        true,
        true,
    ))
    .expect("hidden compiler helpers stay off the C ABI surface");

    let (table, map) = table_with_map();
    verify_module_ir_v2(module_with(
        table,
        "abi_private_map",
        vec![map],
        Vec::new(),
        false,
        false,
    ))
    .expect("private exports never cross the C ABI boundary");
}

#[test]
fn test_p31u_08_over_aligned_export_still_reported() {
    let mut table = TypeTable::new_v2();
    let over = table.intern(TypeKind::Struct {
        nominal_id: nominal("Over16"),
        fields: vec![
            StructFieldDef {
                name: "a".to_owned(),
                ty: I64,
                byte_offset: 0,
                bitfield: None,
                embedded: false,
            },
            StructFieldDef {
                name: "b".to_owned(),
                ty: I64,
                byte_offset: 8,
                bitfield: None,
                embedded: false,
            },
        ],
        size: 16,
        align: 16,
        has_flex_array: false,
        flex_member: None,
    });
    let err = expect_code(
        module_with(table, "abi_over_param", vec![over], Vec::new(), true, false),
        "E-ABI-TYPE-UNSUPPORTED",
    );
    assert!(err.message.contains("ABI-LAYOUT-05"), "{}", err.message);
    assert!(err.message.contains("align 16 > 8"), "{}", err.message);
}

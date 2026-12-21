//! ABI-VER compatibility matrix (SPEC-ABI-001 8.2): eleven changes, each with
//! the verdict the linker must reach under utiny.abi.v1, plus the out-of-matrix
//! defaults (ABI-VER-03) exercised by tests 12 and 13.

use std::sync::Once;

use utiny_core::diagnostic::{Diagnostic, DiagnosticLimits, SourceSpan};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_VM64_V2, register_profile_descriptor,
};
use utiny_ir::v2::link_modules_v2_bag;
use utiny_ir::v2::module::{
    ExportFunc, ImportFunc, ModuleIrV2, VerifiedModuleIrV2, verify_module_ir_v2,
};
use utiny_ir::v2::types::{
    NominalId, Qualifiers, StructFieldDef, TaggedVariantDef, TypeId, TypeKind, TypeTable,
};
use utiny_ir::v2::{BlockIrV2, FunctionIrV2, InstructionV2, TerminatorV2, VerifiedIrV2};

const MINILANG: &str = "minilang/0.1";

fn ensure_profiles() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        register_profile_descriptor(ProfileDescriptor {
            profile: MINILANG.to_owned(),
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
        profile: MINILANG.to_owned(),
        file: "decl.mlang".to_owned(),
        name: name.to_owned(),
        def_digest: format!("sha256:{name}"),
    }
}

fn struct_ty(
    table: &mut TypeTable,
    name: &str,
    fields: Vec<(&str, TypeId, u64)>,
    size: u64,
    align: u64,
) -> TypeId {
    table.push_raw(TypeKind::Struct {
        nominal_id: nominal(name),
        fields: fields
            .into_iter()
            .map(|(field, ty, offset)| StructFieldDef {
                name: field.to_owned(),
                ty,
                byte_offset: offset,
                bitfield: None,
                embedded: false,
            })
            .collect(),
        size,
        align,
        has_flex_array: false,
        flex_member: None,
    })
}

fn pointer_to(table: &mut TypeTable, target: TypeId, is_const: bool) -> TypeId {
    table.intern(TypeKind::Pointer {
        target,
        qualifiers: Qualifiers {
            is_const,
            ..Qualifiers::default()
        },
        allow_arithmetic: false,
    })
}

fn raw_module(
    module_id: &str,
    table: TypeTable,
    specs: Vec<(&str, Vec<TypeId>, Vec<TypeId>, bool)>,
    imports: Vec<ImportFunc>,
) -> ModuleIrV2 {
    let functions: Vec<FunctionIrV2> = specs
        .iter()
        .enumerate()
        .map(|(index, (_, params, results, _))| FunctionIrV2 {
            name: format!("impl_{index}"),
            params: params.clone(),
            results: results.clone(),
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions: match results.first() {
                    Some(&ty) => vec![InstructionV2::ZeroInit(ty)],
                    None => Vec::new(),
                },
                terminator: TerminatorV2::Return {
                    count: results.len(),
                },
            }],
        })
        .collect();
    let exports: Vec<ExportFunc> = specs
        .iter()
        .enumerate()
        .map(|(index, (symbol, params, results, public))| ExportFunc {
            symbol: (*symbol).to_owned(),
            local_fn_idx: index,
            params: params.clone(),
            results: results.clone(),
            is_public: *public,
            is_hidden: false,
            source: None,
        })
        .collect();
    ModuleIrV2 {
        module_id: module_id.to_owned(),
        language_profile: MINILANG.to_owned(),
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:matrix".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: table,
        exports,
        imports,
        functions,
        init_functions: Vec::new(),
        itables: Vec::new(),
        data_exports: Vec::new(),
        asm_units: Vec::new(),
    }
}

fn verified_module(
    module_id: &str,
    table: TypeTable,
    specs: Vec<(&str, Vec<TypeId>, Vec<TypeId>, bool)>,
    imports: Vec<ImportFunc>,
) -> VerifiedModuleIrV2 {
    ensure_profiles();
    let mut module = raw_module(module_id, table, specs, imports);
    module.interface_digest = module.compute_interface_digest();
    verify_module_ir_v2(module).expect("fixture module must verify")
}

fn provider(
    module_id: &str,
    specs: Vec<(&str, Vec<TypeId>, Vec<TypeId>, bool)>,
    table: TypeTable,
) -> VerifiedModuleIrV2 {
    verified_module(module_id, table, specs, Vec::new())
}

fn single_export(
    symbol: &str,
    params: Vec<TypeId>,
    results: Vec<TypeId>,
) -> Vec<(&str, Vec<TypeId>, Vec<TypeId>, bool)> {
    vec![(symbol, params, results, true)]
}

fn consumer(
    symbol: &str,
    params: Vec<TypeId>,
    results: Vec<TypeId>,
    source: SourceSpan,
    table: TypeTable,
) -> VerifiedModuleIrV2 {
    let i32_ty = table.i32_id();
    let main = FunctionIrV2 {
        name: "main".to_owned(),
        params: Vec::new(),
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![InstructionV2::ConstInt {
                ty: i32_ty,
                bits: 0,
            }],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let mut probe_instructions: Vec<InstructionV2> =
        (0..params.len()).map(InstructionV2::LoadLocal).collect();
    probe_instructions.push(InstructionV2::CallExtern { import_idx: 0 });
    let probe = FunctionIrV2 {
        name: "probe".to_owned(),
        params: params.clone(),
        results: results.clone(),
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: probe_instructions,
            terminator: TerminatorV2::Return {
                count: results.len(),
            },
        }],
    };
    let exports = vec![ExportFunc {
        symbol: "main".to_owned(),
        local_fn_idx: 0,
        params: Vec::new(),
        results: vec![i32_ty],
        is_public: true,
        is_hidden: false,
        source: None,
    }];
    let imports = vec![ImportFunc {
        symbol: symbol.to_owned(),
        params,
        results,
        source,
    }];
    ensure_profiles();
    let mut module = raw_module("consumer", table, Vec::new(), imports);
    module.exports = exports;
    module.functions = vec![main, probe];
    module.interface_digest = module.compute_interface_digest();
    verify_module_ir_v2(module).expect("consumer module must verify")
}

fn link(modules: Vec<VerifiedModuleIrV2>) -> Result<VerifiedIrV2, DiagnosticBag> {
    ensure_profiles();
    link_modules_v2_bag(
        MINILANG,
        TARGET_VM64_V2,
        "sha256:matrix",
        "main",
        &modules,
        &[],
        DiagnosticLimits::default(),
    )
}

fn importer_span() -> SourceSpan {
    SourceSpan {
        file: "consumer.mlang".to_owned(),
        start: 10,
        end: 25,
    }
}

fn codes(bag: &DiagnosticBag) -> Vec<String> {
    bag.items().iter().map(|diag| diag.code.clone()).collect()
}

fn find(bag: &DiagnosticBag, code: &str) -> Diagnostic {
    bag.items()
        .iter()
        .find(|diag| diag.code == code)
        .cloned()
        .unwrap_or_else(|| panic!("missing {code}; got {:?}", codes(bag)))
}

#[test]
fn test_abi_ver_matrix_01_added_export_symbol_is_compatible() {
    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let provider_table = table.clone();
    let consumer_table = table;
    let provider_mod = provider(
        "provider-added",
        vec![
            ("abi_f", vec![i32_ty], vec![i32_ty], true),
            ("abi_g", vec![i32_ty], vec![i32_ty], true),
        ],
        provider_table,
    );
    let consumer_mod = consumer(
        "abi_f",
        vec![i32_ty],
        vec![i32_ty],
        importer_span(),
        consumer_table,
    );
    let program = link(vec![consumer_mod, provider_mod]).expect("adding an export is compatible");
    assert!(program.program().exports.contains_key("abi_f"));
    assert!(program.program().exports.contains_key("abi_g"));
}

#[test]
fn test_abi_ver_matrix_02_removed_export_is_reported() {
    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let provider_table = table.clone();
    let consumer_table = table;
    let provider_mod = provider(
        "provider-private",
        vec![("abi_gone", vec![i32_ty], vec![i32_ty], false)],
        provider_table,
    );
    let consumer_mod = consumer(
        "abi_gone",
        vec![i32_ty],
        vec![i32_ty],
        importer_span(),
        consumer_table,
    );
    let bag = link(vec![consumer_mod, provider_mod]).expect_err("a removed export must fail");
    assert_eq!(codes(&bag), vec!["E-ABI-SYMBOL-NOT-EXPORTED".to_owned()]);
    let diag = find(&bag, "E-ABI-SYMBOL-NOT-EXPORTED");
    assert!(diag.message.contains("ABI-SYM-07"), "{}", diag.message);
    assert!(
        diag.message.contains("provider-private"),
        "{}",
        diag.message
    );
}

#[test]
fn test_abi_ver_matrix_03_added_by_value_field_is_a_layout_mismatch() {
    let mut provider_table = TypeTable::new_v2();
    let i64_p = provider_table.i64_id();
    let small = struct_ty(&mut provider_table, "Grow", vec![("a", i64_p, 0)], 8, 8);
    let mut consumer_table = TypeTable::new_v2();
    let i64_c = consumer_table.i64_id();
    let big = struct_ty(
        &mut consumer_table,
        "Grow",
        vec![("a", i64_c, 0), ("b", i64_c, 8)],
        16,
        8,
    );
    let provider_mod = provider(
        "provider-grow",
        single_export("abi_grow", vec![small], vec![small]),
        provider_table,
    );
    let consumer_mod = consumer(
        "abi_grow",
        vec![big],
        vec![big],
        importer_span(),
        consumer_table,
    );
    let bag =
        link(vec![consumer_mod, provider_mod]).expect_err("a grown by-value struct must fail");
    assert_eq!(codes(&bag), vec!["E-ABI-LAYOUT-MISMATCH".to_owned()]);
    let diag = find(&bag, "E-ABI-LAYOUT-MISMATCH");
    assert!(diag.message.contains("ABI-BOUND-02"), "{}", diag.message);
}

#[test]
fn test_abi_ver_matrix_04_pointer_only_struct_change_is_compatible() {
    let mut provider_table = TypeTable::new_v2();
    let i64_p = provider_table.i64_id();
    let node = struct_ty(&mut provider_table, "Node", vec![("a", i64_p, 0)], 8, 8);
    let node_ptr = pointer_to(&mut provider_table, node, false);
    let mut consumer_table = TypeTable::new_v2();
    let unit = consumer_table.unit_id();
    let opaque_ptr = pointer_to(&mut consumer_table, unit, false);
    let provider_mod = provider(
        "provider-node",
        single_export("abi_node", vec![node_ptr], vec![node_ptr]),
        provider_table,
    );
    let consumer_mod = consumer(
        "abi_node",
        vec![opaque_ptr],
        vec![opaque_ptr],
        importer_span(),
        consumer_table,
    );
    link(vec![consumer_mod, provider_mod]).expect("a pointer-only struct change is compatible");
}

#[test]
fn test_abi_ver_matrix_05_reordered_fields_are_a_layout_mismatch() {
    let mut provider_table = TypeTable::new_v2();
    let i64_p = provider_table.i64_id();
    let i32_p = provider_table.i32_id();
    let ordered = struct_ty(
        &mut provider_table,
        "Order",
        vec![("x", i64_p, 0), ("y", i32_p, 8)],
        16,
        8,
    );
    let mut consumer_table = TypeTable::new_v2();
    let i64_c = consumer_table.i64_id();
    let i32_c = consumer_table.i32_id();
    let reordered = struct_ty(
        &mut consumer_table,
        "Order",
        vec![("y", i32_c, 0), ("x", i64_c, 8)],
        16,
        8,
    );
    let provider_mod = provider(
        "provider-order",
        single_export("abi_order", vec![ordered], vec![ordered]),
        provider_table,
    );
    let consumer_mod = consumer(
        "abi_order",
        vec![reordered],
        vec![reordered],
        importer_span(),
        consumer_table,
    );
    let bag = link(vec![consumer_mod, provider_mod]).expect_err("reordered fields must fail");
    assert_eq!(codes(&bag), vec!["E-ABI-LAYOUT-MISMATCH".to_owned()]);
}

#[test]
fn test_abi_ver_matrix_06_scalar_width_change_is_a_signature_mismatch() {
    let provider_table = TypeTable::new_v2();
    let i32_p = provider_table.i32_id();
    let consumer_table = TypeTable::new_v2();
    let i64_c = consumer_table.i64_id();
    let provider_mod = provider(
        "provider-width",
        single_export("abi_width", vec![i32_p], vec![i32_p]),
        provider_table,
    );
    let consumer_mod = consumer(
        "abi_width",
        vec![i64_c],
        vec![i64_c],
        importer_span(),
        consumer_table,
    );
    let bag = link(vec![consumer_mod, provider_mod]).expect_err("a width change must fail");
    assert_eq!(codes(&bag), vec!["E-LINK-SIGNATURE-MISMATCH".to_owned()]);
}

#[test]
fn test_abi_ver_matrix_07_tagged_enum_by_value_is_rejected_at_verification() {
    let mut table = TypeTable::new_v2();
    let i64_ty = table.i64_id();
    let tagged = table.intern(TypeKind::TaggedEnum {
        nominal_id: nominal("Tagged"),
        variants: vec![TaggedVariantDef {
            name: "A".to_owned(),
            tag: 0,
            payload: vec![i64_ty],
        }],
    });
    let mut module = raw_module(
        "provider-tagged",
        table,
        vec![("abi_tagged", Vec::new(), vec![tagged], true)],
        Vec::new(),
    );
    module.interface_digest = module.compute_interface_digest();
    let err = verify_module_ir_v2(module).expect_err("tagged enum by value must not verify");
    assert_eq!(err.code, "E-ABI-TYPE-UNSUPPORTED", "{err:?}");
    assert!(err.message.contains("ABI-LAYOUT-07"), "{}", err.message);
}

#[test]
fn test_abi_ver_matrix_08_function_overloading_is_forbidden() {
    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let i64_ty = table.i64_id();
    let provider_a_table = table.clone();
    let provider_b_table = table.clone();
    let consumer_table = table;
    let provider_a = provider(
        "provider-a",
        single_export("abi_dup", vec![i32_ty], vec![i32_ty]),
        provider_a_table,
    );
    let provider_b = provider(
        "provider-b",
        single_export("abi_dup", vec![i64_ty], vec![i64_ty]),
        provider_b_table,
    );
    let consumer_mod = consumer(
        "abi_dup",
        vec![i32_ty],
        vec![i32_ty],
        importer_span(),
        consumer_table,
    );
    let bag = link(vec![consumer_mod, provider_a, provider_b])
        .expect_err("two signatures for one symbol must fail");
    let diag = find(&bag, "E-LINK-DUPLICATE-SYMBOL");
    assert!(diag.message.contains("ABI-VER-08"), "{}", diag.message);
}

#[test]
fn test_abi_ver_matrix_09_pointer_const_is_abi_compatible() {
    let mut table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let provider_ptr = pointer_to(&mut table, i32_ty, false);
    let consumer_ptr = pointer_to(&mut table, i32_ty, true);
    let provider_table = table.clone();
    let consumer_table = table;
    let provider_mod = provider(
        "provider-const",
        single_export("abi_const", vec![provider_ptr], vec![provider_ptr]),
        provider_table,
    );
    let consumer_mod = consumer(
        "abi_const",
        vec![consumer_ptr],
        vec![consumer_ptr],
        importer_span(),
        consumer_table,
    );
    link(vec![consumer_mod, provider_mod]).expect("const and mut pointers are ABI compatible");
}

#[test]
fn test_abi_ver_matrix_10_renamed_function_is_unresolved() {
    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let provider_table = table.clone();
    let consumer_table = table;
    let provider_mod = provider(
        "provider-renamed",
        single_export("abi_new", vec![i32_ty], vec![i32_ty]),
        provider_table,
    );
    let consumer_mod = consumer(
        "abi_old",
        vec![i32_ty],
        vec![i32_ty],
        importer_span(),
        consumer_table,
    );
    let bag = link(vec![consumer_mod, provider_mod]).expect_err("a renamed function must fail");
    assert_eq!(codes(&bag), vec!["E-LINK-UNRESOLVED-SYMBOL".to_owned()]);
}

#[test]
fn test_abi_ver_matrix_11_sret_threshold_change_is_a_layout_mismatch() {
    let mut provider_table = TypeTable::new_v2();
    let i64_p = provider_table.i64_id();
    let big = struct_ty(
        &mut provider_table,
        "Pair",
        vec![("a", i64_p, 0), ("b", i64_p, 8), ("c", i64_p, 16)],
        24,
        8,
    );
    let mut consumer_table = TypeTable::new_v2();
    let i64_c = consumer_table.i64_id();
    let small = struct_ty(
        &mut consumer_table,
        "Pair",
        vec![("a", i64_c, 0), ("b", i64_c, 8)],
        16,
        8,
    );
    let provider_mod = provider(
        "provider-sret",
        single_export("abi_pair", vec![big], vec![big]),
        provider_table,
    );
    let consumer_mod = consumer(
        "abi_pair",
        vec![small],
        vec![small],
        importer_span(),
        consumer_table,
    );
    let bag =
        link(vec![consumer_mod, provider_mod]).expect_err("an sret threshold change must fail");
    assert_eq!(codes(&bag), vec!["E-ABI-LAYOUT-MISMATCH".to_owned()]);
}

#[test]
fn test_abi_ver_matrix_12_out_of_matrix_class_change_defaults_incompatible() {
    // ABI-VER-03: a change with no row in the SPEC-ABI-001 8.2 matrix defaults
    // to incompatible. Flipping a field from i64 to f64 keeps the byte layout
    // identical, so no layout row applies either; the linker must still refuse
    // the link and the diagnostic must cite the governing rule.
    let mut provider_table = TypeTable::new_v2();
    let i64_p = provider_table.i64_id();
    let int_cell = struct_ty(&mut provider_table, "Cell", vec![("a", i64_p, 0)], 8, 8);
    let mut consumer_table = TypeTable::new_v2();
    let f64_c = consumer_table.f64_id();
    let float_cell = struct_ty(&mut consumer_table, "Cell", vec![("a", f64_c, 0)], 8, 8);
    let provider_mod = provider(
        "provider-class",
        single_export("abi_cell", vec![int_cell], vec![int_cell]),
        provider_table,
    );
    let consumer_mod = consumer(
        "abi_cell",
        vec![float_cell],
        vec![float_cell],
        importer_span(),
        consumer_table,
    );
    let bag =
        link(vec![consumer_mod, provider_mod]).expect_err("an out-of-matrix change must fail");
    assert_eq!(codes(&bag), vec!["E-LINK-SIGNATURE-MISMATCH".to_owned()]);
    let diag = find(&bag, "E-LINK-SIGNATURE-MISMATCH");
    assert!(diag.message.contains("ABI-VER-03"), "{}", diag.message);
}

#[test]
fn test_abi_ver_matrix_13_out_of_matrix_tagged_payload_change_defaults_incompatible() {
    // ABI-VER-03: the matrix has no row for changing a tagged enum payload's
    // scalar class, and the enum reaches the import path through the pointer
    // field of a by-value struct. The link must fail with a signature mismatch.
    let mut provider_table = TypeTable::new_v2();
    let i64_p = provider_table.i64_id();
    let tagged_p = provider_table.intern(TypeKind::TaggedEnum {
        nominal_id: nominal("Box"),
        variants: vec![TaggedVariantDef {
            name: "A".to_owned(),
            tag: 0,
            payload: vec![i64_p],
        }],
    });
    let box_ptr_p = pointer_to(&mut provider_table, tagged_p, false);
    let cell_p = struct_ty(&mut provider_table, "Held", vec![("v", box_ptr_p, 0)], 8, 8);
    let mut consumer_table = TypeTable::new_v2();
    let f64_c = consumer_table.f64_id();
    let tagged_c = consumer_table.intern(TypeKind::TaggedEnum {
        nominal_id: nominal("Box"),
        variants: vec![TaggedVariantDef {
            name: "A".to_owned(),
            tag: 0,
            payload: vec![f64_c],
        }],
    });
    let box_ptr_c = pointer_to(&mut consumer_table, tagged_c, false);
    let cell_c = struct_ty(&mut consumer_table, "Held", vec![("v", box_ptr_c, 0)], 8, 8);
    let provider_mod = provider(
        "provider-tagged",
        single_export("abi_held", vec![cell_p], vec![cell_p]),
        provider_table,
    );
    let consumer_mod = consumer(
        "abi_held",
        vec![cell_c],
        vec![cell_c],
        importer_span(),
        consumer_table,
    );
    let bag = link(vec![consumer_mod, provider_mod])
        .expect_err("an out-of-matrix tagged payload change must fail");
    assert_eq!(codes(&bag), vec!["E-LINK-SIGNATURE-MISMATCH".to_owned()]);
    let diag = find(&bag, "E-LINK-SIGNATURE-MISMATCH");
    assert!(diag.message.contains("ABI-VER-03"), "{}", diag.message);
}

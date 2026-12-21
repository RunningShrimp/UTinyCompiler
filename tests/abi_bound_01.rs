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
use utiny_ir::v2::types::{NominalId, Qualifiers, StructFieldDef, TypeId, TypeKind, TypeTable};
use utiny_ir::v2::{BlockIrV2, FunctionIrV2, InstructionV2, TerminatorV2, VerifiedIrV2};

const MINILANG: &str = "minilang/0.1";
const OTHERLANG: &str = "otherlang/0.1";

fn ensure_profiles() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        for (profile, family, extension) in [
            (MINILANG, "minilang", ".mlang"),
            (OTHERLANG, "otherlang", ".olang"),
        ] {
            register_profile_descriptor(ProfileDescriptor {
                profile: profile.to_owned(),
                language_family: family.to_owned(),
                target: TARGET_VM64_V2.to_owned(),
                ir_version: IrVersion::V2,
                supports_workspace_manifest: true,
                allow_inserted_lex_spans: false,
                header_extensions: Vec::new(),
                source_extensions: vec![extension.to_owned()],
                entry_policy: EntrySignaturePolicy::I32Return,
                supports_stdlib: false,
                supports_parallel_modules: true,
                supports_multi_error_recovery: true,
            });
        }
    });
}

fn nominal(profile: &str, name: &str) -> NominalId {
    NominalId {
        profile: profile.to_owned(),
        file: "decl.mlang".to_owned(),
        name: name.to_owned(),
        def_digest: format!("sha256:{name}"),
    }
}

fn struct_ty(
    table: &mut TypeTable,
    profile: &str,
    name: &str,
    fields: Vec<(&str, TypeId, u64)>,
    size: u64,
    align: u64,
) -> TypeId {
    table.push_raw(TypeKind::Struct {
        nominal_id: nominal(profile, name),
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

fn base_module(
    module_id: &str,
    profile: &str,
    table: TypeTable,
    exports: Vec<ExportFunc>,
    imports: Vec<ImportFunc>,
    functions: Vec<FunctionIrV2>,
) -> VerifiedModuleIrV2 {
    let mut module = ModuleIrV2 {
        module_id: module_id.to_owned(),
        language_profile: profile.to_owned(),
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:bound".to_owned(),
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
    };
    module.interface_digest = module.compute_interface_digest();
    verify_module_ir_v2(module).expect("fixture module must verify")
}

/// Exporter module: one public function carrying the promised ABI shape.
fn provider(
    profile: &str,
    symbol: &str,
    params: Vec<TypeId>,
    results: Vec<TypeId>,
    source: Option<SourceSpan>,
    table: TypeTable,
) -> VerifiedModuleIrV2 {
    let body = match results.first() {
        Some(&ty) => vec![InstructionV2::ConstInt { ty, bits: 0 }],
        None => Vec::new(),
    };
    let func = FunctionIrV2 {
        name: "provider_impl".to_owned(),
        params: params.clone(),
        results: results.clone(),
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: body,
            terminator: TerminatorV2::Return {
                count: results.len(),
            },
        }],
    };
    base_module(
        &format!("provider-{}", profile.replace('/', "-")),
        profile,
        table,
        vec![ExportFunc {
            symbol: symbol.to_owned(),
            local_fn_idx: 0,
            params,
            results,
            is_public: true,
            is_hidden: false,
            source,
        }],
        Vec::new(),
        vec![func],
    )
}

/// Consumer module: an i32 entry plus a probe that calls the single import.
fn consumer(
    profile: &str,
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
    base_module(
        "consumer",
        profile,
        table,
        vec![ExportFunc {
            symbol: "main".to_owned(),
            local_fn_idx: 0,
            params: Vec::new(),
            results: vec![i32_ty],
            is_public: true,
            is_hidden: false,
            source: None,
        }],
        vec![ImportFunc {
            symbol: symbol.to_owned(),
            params,
            results,
            source,
        }],
        vec![main, probe],
    )
}

fn link(modules: Vec<VerifiedModuleIrV2>) -> Result<VerifiedIrV2, DiagnosticBag> {
    ensure_profiles();
    link_modules_v2_bag(
        MINILANG,
        TARGET_VM64_V2,
        "sha256:bound",
        "main",
        &modules,
        &[],
        DiagnosticLimits::default(),
    )
}

fn codes(bag: &DiagnosticBag) -> Vec<String> {
    bag.items().iter().map(|diag| diag.code.clone()).collect()
}

fn find<'a>(bag: &'a DiagnosticBag, code: &str) -> &'a Diagnostic {
    bag.items()
        .iter()
        .find(|diag| diag.code == code)
        .unwrap_or_else(|| panic!("missing {code}; got {:?}", codes(bag)))
}

fn importer_span() -> SourceSpan {
    SourceSpan {
        file: "consumer.mlang".to_owned(),
        start: 10,
        end: 25,
    }
}

fn exporter_span() -> SourceSpan {
    SourceSpan {
        file: "provider.olang".to_owned(),
        start: 40,
        end: 55,
    }
}

#[test]
fn test_bound_01_cross_language_mismatch_reports_both_spans() {
    ensure_profiles();
    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let i64_ty = table.i64_id();
    let consumer_table = table.clone();
    let provider_table = table;
    let provider_mod = provider(
        OTHERLANG,
        "abi_shared",
        vec![i32_ty],
        vec![i32_ty],
        Some(exporter_span()),
        provider_table,
    );
    let consumer_mod = consumer(
        MINILANG,
        "abi_shared",
        vec![i64_ty],
        vec![i64_ty],
        importer_span(),
        consumer_table,
    );
    let bag =
        link(vec![consumer_mod, provider_mod]).expect_err("cross-language mismatch must fail");
    assert_eq!(codes(&bag), vec!["E-ABI-SIGNATURE-MISMATCH".to_owned()]);
    let diag = find(&bag, "E-ABI-SIGNATURE-MISMATCH");
    assert_eq!(diag.stage, "link");
    assert!(diag.message.contains("ABI-BOUND-01"), "{}", diag.message);
    assert!(diag.message.contains("consumer"), "{}", diag.message);
    assert!(
        diag.message.contains("provider-otherlang-0.1"),
        "{}",
        diag.message
    );
    let primary = diag.primary.as_ref().expect("primary span");
    assert_eq!(primary.file, "consumer.mlang");
    assert_eq!((primary.start, primary.end), (10, 25));
    assert_eq!(diag.related.len(), 1, "exporter span must be attached");
    assert_eq!(diag.related[0].file, "provider.olang");
    assert_eq!((diag.related[0].start, diag.related[0].end), (40, 55));
    assert!(
        diag.related[0].label.contains("definition"),
        "{}",
        diag.related[0].label
    );
    let json = serde_json::to_value(diag).expect("diagnostic serializes");
    assert_eq!(json["related"].as_array().map(Vec::len), Some(1));
}

#[test]
fn test_bound_01_same_language_mismatch_keeps_link_code_and_exporter_span() {
    ensure_profiles();
    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let i64_ty = table.i64_id();
    let consumer_table = table.clone();
    let provider_table = table;
    let provider_mod = provider(
        MINILANG,
        "abi_shared",
        vec![i32_ty],
        vec![i32_ty],
        Some(exporter_span()),
        provider_table,
    );
    let consumer_mod = consumer(
        MINILANG,
        "abi_shared",
        vec![i64_ty],
        vec![i64_ty],
        importer_span(),
        consumer_table,
    );
    let bag = link(vec![consumer_mod, provider_mod]).expect_err("mismatch must fail");
    assert_eq!(codes(&bag), vec!["E-LINK-SIGNATURE-MISMATCH".to_owned()]);
    let diag = find(&bag, "E-LINK-SIGNATURE-MISMATCH");
    assert_eq!(diag.related.len(), 1);
    assert_eq!(diag.related[0].file, "provider.olang");
    assert!(
        diag.message.contains("provider-minilang-0.1"),
        "{}",
        diag.message
    );
}

#[test]
fn test_bound_02_layout_only_mismatch_is_classified() {
    ensure_profiles();
    let base = TypeTable::new_v2();
    let i32_ty = base.i32_id();
    let i64_ty = base.i64_id();
    let mut provider_table = base.clone();
    let pair_provider = struct_ty(
        &mut provider_table,
        MINILANG,
        "Pair",
        vec![("a", i64_ty, 0), ("b", i64_ty, 8)],
        16,
        8,
    );
    let mut consumer_table = base;
    let pair_consumer = struct_ty(
        &mut consumer_table,
        MINILANG,
        "Pair",
        vec![("a", i64_ty, 0), ("b", i64_ty, 16)],
        24,
        8,
    );
    let provider_mod = provider(
        MINILANG,
        "abi_pair",
        vec![pair_provider],
        vec![i32_ty],
        Some(exporter_span()),
        provider_table,
    );
    let consumer_mod = consumer(
        MINILANG,
        "abi_pair",
        vec![pair_consumer],
        vec![i32_ty],
        importer_span(),
        consumer_table,
    );
    let bag = link(vec![consumer_mod, provider_mod]).expect_err("layout mismatch must fail");
    assert_eq!(codes(&bag), vec!["E-ABI-LAYOUT-MISMATCH".to_owned()]);
    let diag = find(&bag, "E-ABI-LAYOUT-MISMATCH");
    let anchor = diag.anchor.as_deref().unwrap_or("");
    assert!(anchor.starts_with("link:abi:layout:"), "{anchor}");
    assert!(diag.message.contains("ABI-BOUND-02"), "{}", diag.message);
    assert_eq!(diag.related.len(), 1, "exporter span must be attached");
}

#[test]
fn test_bound_01_pointer_const_qualifier_difference_links() {
    ensure_profiles();
    let mut table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let ptr_const = pointer_to(&mut table, i32_ty, true);
    let ptr_mut = pointer_to(&mut table, i32_ty, false);
    let consumer_table = table.clone();
    let provider_table = table;
    let provider_mod = provider(
        MINILANG,
        "abi_touch",
        vec![ptr_mut],
        Vec::new(),
        None,
        provider_table,
    );
    let consumer_mod = consumer(
        MINILANG,
        "abi_touch",
        vec![ptr_const],
        Vec::new(),
        importer_span(),
        consumer_table,
    );
    let program = link(vec![consumer_mod, provider_mod]).expect("const/mut pointer must link");
    assert!(program.program().extern_imports.is_empty());
    assert_eq!(program.program().functions.len(), 3);
}

#[test]
fn test_bound_01_matching_cross_language_scalar_links() {
    ensure_profiles();
    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let consumer_table = table.clone();
    let provider_table = table;
    let provider_mod = provider(
        OTHERLANG,
        "abi_shared",
        vec![i32_ty],
        vec![i32_ty],
        None,
        provider_table,
    );
    let consumer_mod = consumer(
        MINILANG,
        "abi_shared",
        vec![i32_ty],
        vec![i32_ty],
        importer_span(),
        consumer_table,
    );
    let program = link(vec![consumer_mod, provider_mod]).expect("matching scalars must link");
    assert!(program.program().extern_imports.is_empty());
    assert_eq!(program.program().functions.len(), 3);
    assert!(program.program().exports.contains_key("main"));
}

#[test]
fn test_bound_01_missing_exporter_span_keeps_module_ids() {
    ensure_profiles();
    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let i64_ty = table.i64_id();
    let consumer_table = table.clone();
    let provider_table = table;
    let provider_mod = provider(
        MINILANG,
        "abi_shared",
        vec![i32_ty],
        vec![i32_ty],
        None,
        provider_table,
    );
    let consumer_mod = consumer(
        MINILANG,
        "abi_shared",
        vec![i64_ty],
        vec![i64_ty],
        importer_span(),
        consumer_table,
    );
    let bag = link(vec![consumer_mod, provider_mod]).expect_err("mismatch must fail");
    let diag = find(&bag, "E-LINK-SIGNATURE-MISMATCH");
    assert_eq!(diag.related.len(), 0, "no exporter span is available");
    assert!(diag.message.contains("consumer"), "{}", diag.message);
    assert!(
        diag.message.contains("provider-minilang-0.1"),
        "{}",
        diag.message
    );
}

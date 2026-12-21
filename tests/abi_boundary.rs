use std::sync::Once;

use utiny_core::diagnostic::{Diagnostic, DiagnosticLimits, SourceSpan};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_VM64_V2, register_profile_descriptor,
};
use utiny_ir::v2::link_modules_v2_bag_extern;
use utiny_ir::v2::module::{ExportFunc, ImportFunc, ModuleIrV2, verify_module_ir_v2};
use utiny_ir::v2::types::{
    NominalId, Qualifiers, StructFieldDef, TaggedVariantDef, TypeId, TypeKind, TypeTable,
};
use utiny_ir::v2::{BlockIrV2, FunctionIrV2, InstructionV2, TerminatorV2, VerifiedIrV2};

const PROFILE: &str = "minilang/0.1";

fn ensure_profile_registered() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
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

fn span() -> SourceSpan {
    SourceSpan {
        file: "m.mlang".to_owned(),
        start: 0,
        end: 1,
    }
}

fn nominal(name: &str) -> NominalId {
    NominalId {
        profile: PROFILE.to_owned(),
        file: "m.mlang".to_owned(),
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

/// Builds one minilang module: an i32 entry function plus a probe that calls
/// the single extern import with its own parameters and returns its results.
fn link_case(
    symbol: &str,
    params: Vec<TypeId>,
    results: Vec<TypeId>,
    table: TypeTable,
) -> Result<VerifiedIrV2, DiagnosticBag> {
    ensure_profile_registered();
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
    let mut module = ModuleIrV2 {
        module_id: "main".to_owned(),
        language_profile: PROFILE.to_owned(),
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:abi".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: table,
        exports: vec![ExportFunc {
            symbol: "main".to_owned(),
            local_fn_idx: 0,
            params: Vec::new(),
            results: vec![i32_ty],
            is_public: true,
            is_hidden: false,
            source: None,
        }],
        imports: vec![ImportFunc {
            symbol: symbol.to_owned(),
            params,
            results,
            source: span(),
        }],
        functions: vec![main, probe],
        init_functions: Vec::new(),
        itables: Vec::new(),
        data_exports: Vec::new(),
        asm_units: Vec::new(),
    };
    module.interface_digest = module.compute_interface_digest();
    let verified = verify_module_ir_v2(module).expect("fixture module must verify");
    link_modules_v2_bag_extern(
        PROFILE,
        TARGET_VM64_V2,
        "sha256:abi",
        "main",
        &[verified],
        &[],
        DiagnosticLimits::default(),
        true,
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

fn expect_failure(
    symbol: &str,
    params: Vec<TypeId>,
    results: Vec<TypeId>,
    table: TypeTable,
) -> DiagnosticBag {
    match link_case(symbol, params, results, table) {
        Ok(_) => panic!("fixture {symbol} must be rejected by the utiny.abi.v1 boundary"),
        Err(bag) => bag,
    }
}

#[test]
fn test_abi_boundary_01_plain_c_signature_links() {
    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let verified = link_case("utiny_ext_add", vec![i32_ty, i32_ty], vec![i32_ty], table)
        .expect("a plain C signature must link");
    let program = verified.program();
    assert_eq!(program.extern_imports.len(), 1);
    assert_eq!(program.extern_imports[0].symbol, "utiny_ext_add");
    assert_eq!(program.functions.len(), 2);
}

#[test]
fn test_abi_boundary_02_string_is_abi_text_and_links() {
    // SPEC-ABI-001 4.2: String is a 16-byte {const char *, uint64_t} value and
    // ABI-BOUND-10 does not list it as a handle.
    let table = TypeTable::new_v2();
    let string_ty = table.string_id();
    let verified = link_case("utiny_ext_str", vec![string_ty], vec![string_ty], table)
        .expect("String is ABI-stable and must cross the native boundary");
    assert_eq!(verified.program().extern_imports[0].params, vec![string_ty]);
}

#[test]
fn test_abi_boundary_03_slice_by_value_is_rejected_by_slice_02() {
    // SLICE-02: the 24-byte utiny_slice must not cross a non-utiny boundary
    // until the 16-byte {ptr,len} shim exists. A slice is not a BOUND-10
    // handle, so the code is E-ABI-TYPE-UNSUPPORTED, not HANDLE-ESCAPE.
    let mut table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let slice_ty = table.intern(TypeKind::Slice { elem: i32_ty });
    let bag = expect_failure("utiny_ext_slice", Vec::new(), vec![slice_ty], table);
    assert_eq!(codes(&bag), vec!["E-ABI-TYPE-UNSUPPORTED".to_owned()]);
    let diag = find(&bag, "E-ABI-TYPE-UNSUPPORTED");
    assert_eq!(
        diag.anchor.as_deref(),
        Some("link:abi:slice:utiny_ext_slice:r0")
    );
    assert!(diag.message.contains("slice by value"), "{}", diag.message);
    assert_eq!(diag.stage, "link");
}

#[test]
fn test_abi_boundary_04_tagged_enum_param_is_rejected() {
    let mut table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let tagged_ty = table.push_raw(TypeKind::TaggedEnum {
        nominal_id: nominal("Opt"),
        variants: vec![TaggedVariantDef {
            name: "Some".to_owned(),
            tag: 0,
            payload: vec![i32_ty],
        }],
    });
    let bag = expect_failure("utiny_ext_opt", vec![tagged_ty], Vec::new(), table);
    assert_eq!(codes(&bag), vec!["E-ABI-TYPE-UNSUPPORTED".to_owned()]);
    let diag = find(&bag, "E-ABI-TYPE-UNSUPPORTED");
    assert_eq!(
        diag.anchor.as_deref(),
        Some("link:abi:tagged:utiny_ext_opt:p0")
    );
    assert!(diag.message.contains("tagged enum"), "{}", diag.message);
}

#[test]
fn test_abi_boundary_05_multi_value_result_is_rejected() {
    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let bag = expect_failure("utiny_ext_pair", Vec::new(), vec![i32_ty, i32_ty], table);
    assert_eq!(codes(&bag), vec!["E-ABI-TYPE-UNSUPPORTED".to_owned()]);
    assert_eq!(
        find(&bag, "E-ABI-TYPE-UNSUPPORTED").anchor.as_deref(),
        Some("link:abi:multi:utiny_ext_pair")
    );
}

#[test]
fn test_abi_boundary_06_large_aggregate_result_links() {
    // ABI-CC-03/05: a result above 16 bytes is legal at the boundary; the
    // native backend lowers it through a hidden sret pointer (P3.1e).
    let mut table = TypeTable::new_v2();
    let i64_ty = table.i64_id();
    let big = struct_ty(
        &mut table,
        "Big",
        vec![("a", i64_ty, 0), ("b", i64_ty, 8), ("c", i64_ty, 16)],
        24,
        8,
    );
    let verified = link_case("utiny_ext_big", Vec::new(), vec![big], table)
        .expect("a large aggregate result is sret-lowered, not rejected");
    assert_eq!(verified.program().extern_imports[0].results, vec![big]);
}

#[test]
fn test_abi_boundary_07_symbol_grammar_is_enforced() {
    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let bag = expect_failure("foo@GLIBC_2.2.5", Vec::new(), vec![i32_ty], table);
    assert_eq!(codes(&bag), vec!["E-ABI-SYMBOL-INVALID".to_owned()]);
    assert_eq!(
        find(&bag, "E-ABI-SYMBOL-INVALID").anchor.as_deref(),
        Some("link:abi:symbol:foo@GLIBC_2.2.5")
    );
}

#[test]
fn test_abi_boundary_08_pointer_to_string_links() {
    let mut table = TypeTable::new_v2();
    let string_ty = table.string_id();
    let ptr_ty = table.intern(TypeKind::Pointer {
        target: string_ty,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: false,
    });
    let verified = link_case("utiny_ext_ptr", vec![ptr_ty], Vec::new(), table)
        .expect("a pointer to ABI-stable String is an opaque pointer and must link");
    assert_eq!(verified.program().extern_imports[0].params, vec![ptr_ty]);
}

#[test]
fn test_abi_boundary_09_aggregate_holding_handle_is_rejected() {
    // String is no longer a handle; a Map field still is, and the scan must
    // recurse into struct fields.
    let mut table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let map_ty = table.intern(TypeKind::Map {
        key: i32_ty,
        value: i32_ty,
    });
    let holder = struct_ty(&mut table, "Holder", vec![("m", map_ty, 0)], 8, 8);
    let bag = expect_failure("utiny_ext_holder", Vec::new(), vec![holder], table);
    assert_eq!(codes(&bag), vec!["E-ABI-HANDLE-ESCAPE".to_owned()]);
    assert_eq!(
        find(&bag, "E-ABI-HANDLE-ESCAPE").anchor.as_deref(),
        Some("link:abi:handle:utiny_ext_holder:r0")
    );
}

#[test]
fn test_abi_boundary_10_tagged_enum_behind_pointer_links() {
    let mut table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let tagged_ty = table.push_raw(TypeKind::TaggedEnum {
        nominal_id: nominal("PtrOpt"),
        variants: vec![TaggedVariantDef {
            name: "Some".to_owned(),
            tag: 0,
            payload: vec![i32_ty],
        }],
    });
    let ptr_ty = table.intern(TypeKind::Pointer {
        target: tagged_ty,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: false,
    });
    let verified = link_case("utiny_ext_opt_ptr", vec![ptr_ty], Vec::new(), table)
        .expect("a pointer to a tagged enum is an opaque pointer and must link");
    assert_eq!(verified.program().extern_imports.len(), 1);
}

//! ABI-LAYOUT-05: over-aligned by-value aggregates never cross the boundary.
//!
//! SPEC-ABI-001 ABI-LAYOUT-05 keeps a conservative v1 restriction: an
//! aggregate whose alignment exceeds 8 bytes may only cross the native
//! boundary behind a pointer. The validator must reject the by-value shape in
//! both directions (extern import and public export) with
//! E-ABI-TYPE-UNSUPPORTED, while pointers, hidden compiler helpers and
//! ordinary aggregates stay accepted.

use std::sync::Once;

use utiny_core::diagnostic::DiagnosticResult;
use utiny_core::diagnostic::{DiagnosticLimits, SourceSpan};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_VM64_V2, register_profile_descriptor,
};
use utiny_ir::v2::link_modules_v2_bag_extern;
use utiny_ir::v2::module::{ExportFunc, ImportFunc, ModuleIrV2, verify_module_ir_v2};
use utiny_ir::v2::types::{NominalId, Qualifiers, StructFieldDef, TypeId, TypeKind, TypeTable};
use utiny_ir::v2::{
    BlockIrV2, FunctionIrV2, InstructionV2, TerminatorV2, VerifiedIrV2, VerifiedModuleIrV2,
};

const PROFILE: &str = "minilang/0.1";

fn register_minilang() {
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

/// A 16-byte struct with an align(16) attribute: clang accepts it by value,
/// but utiny.abi.v1 refuses the by-value form (ABI-LAYOUT-05) and asks for a
/// pointer.
fn over_aligned(table: &mut TypeTable) -> TypeId {
    let i64_ty = table.i64_id();
    table.push_raw(TypeKind::Struct {
        nominal_id: nominal("Over16"),
        fields: vec![
            StructFieldDef {
                name: "a".to_owned(),
                ty: i64_ty,
                byte_offset: 0,
                bitfield: None,
                embedded: false,
            },
            StructFieldDef {
                name: "b".to_owned(),
                ty: i64_ty,
                byte_offset: 8,
                bitfield: None,
                embedded: false,
            },
        ],
        size: 16,
        align: 16,
        has_flex_array: false,
        flex_member: None,
    })
}

fn pointer_to(table: &mut TypeTable, target: TypeId) -> TypeId {
    table.intern(TypeKind::Pointer {
        target,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: false,
    })
}

/// One extern import probe: main keeps the entry shape and probe forwards its
/// parameters to the imported symbol.
fn link_case(
    symbol: &str,
    params: Vec<TypeId>,
    results: Vec<TypeId>,
    table: TypeTable,
) -> Result<VerifiedIrV2, DiagnosticBag> {
    register_minilang();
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
/// A single-export module whose function never runs: module verification must
/// reject the ABI signature before function verification.
fn export_module(
    symbol: &str,
    params: Vec<TypeId>,
    results: Vec<TypeId>,
    hidden: bool,
    table: TypeTable,
) -> DiagnosticResult<VerifiedModuleIrV2> {
    register_minilang();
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
        exports: vec![ExportFunc {
            symbol: symbol.to_owned(),
            local_fn_idx: 0,
            params,
            results,
            is_public: true,
            is_hidden: hidden,
            source: None,
        }],
        imports: Vec::new(),
        functions: vec![function],
        init_functions: Vec::new(),
        itables: Vec::new(),
        data_exports: Vec::new(),
        asm_units: Vec::new(),
    };
    module.interface_digest = module.compute_interface_digest();
    verify_module_ir_v2(module)
}

fn find<'a>(bag: &'a DiagnosticBag, code: &str) -> &'a utiny_core::diagnostic::Diagnostic {
    let codes: Vec<&str> = bag.items().iter().map(|diag| diag.code.as_str()).collect();
    bag.items()
        .iter()
        .find(|diag| diag.code == code)
        .unwrap_or_else(|| panic!("missing {code}; got {codes:?}"))
}
#[test]
fn test_abi_layout_05_01_rejects_over_aligned_import_param() {
    let mut table = TypeTable::new_v2();
    let over = over_aligned(&mut table);
    let bag = match link_case("ext_over", vec![over], Vec::new(), table) {
        Ok(_) => panic!("an over-aligned parameter must be rejected"),
        Err(bag) => bag,
    };
    let diag = find(&bag, "E-ABI-TYPE-UNSUPPORTED");
    assert_eq!(diag.anchor.as_deref(), Some("link:abi:align:ext_over:p0"));
    assert_eq!(diag.stage, "link");
    assert!(
        diag.message.contains("align 16 > 8") && diag.message.contains("ABI-LAYOUT-05"),
        "{}",
        diag.message
    );
}

#[test]
fn test_abi_layout_05_02_rejects_over_aligned_import_result() {
    let mut table = TypeTable::new_v2();
    let over = over_aligned(&mut table);
    let bag = match link_case("ext_over", Vec::new(), vec![over], table) {
        Ok(_) => panic!("an over-aligned result must be rejected"),
        Err(bag) => bag,
    };
    let diag = find(&bag, "E-ABI-TYPE-UNSUPPORTED");
    assert_eq!(diag.anchor.as_deref(), Some("link:abi:align:ext_over:r0"));
    assert!(diag.message.contains("return value 0"), "{}", diag.message);
    assert!(diag.message.contains("ABI-LAYOUT-05"), "{}", diag.message);
}

#[test]
fn test_abi_layout_05_03_pointer_to_over_aligned_still_links() {
    let mut table = TypeTable::new_v2();
    let over = over_aligned(&mut table);
    let ptr = pointer_to(&mut table, over);
    let verified = link_case("ext_over_ptr", vec![ptr], Vec::new(), table)
        .expect("a pointer to an over-aligned aggregate is opaque and must link");
    assert_eq!(verified.program().extern_imports[0].params, vec![ptr]);
}

#[test]
fn test_abi_layout_05_04_rejects_over_aligned_export_param() {
    let mut table = TypeTable::new_v2();
    let over = over_aligned(&mut table);
    let err = match export_module("abi_over_param", vec![over], Vec::new(), false, table) {
        Ok(_) => panic!("an over-aligned exported parameter must be rejected"),
        Err(err) => err,
    };
    assert_eq!(err.code, "E-ABI-TYPE-UNSUPPORTED");
    assert!(
        err.message.contains("parameter 0") && err.message.contains("ABI-LAYOUT-05"),
        "{}",
        err.message
    );
}

#[test]
fn test_abi_layout_05_05_rejects_over_aligned_export_result() {
    let mut table = TypeTable::new_v2();
    let over = over_aligned(&mut table);
    let err = match export_module("abi_over_result", Vec::new(), vec![over], false, table) {
        Ok(_) => panic!("an over-aligned exported result must be rejected"),
        Err(err) => err,
    };
    assert_eq!(err.code, "E-ABI-TYPE-UNSUPPORTED");
    assert!(
        err.message.contains("result 0") && err.message.contains("ABI-LAYOUT-05"),
        "{}",
        err.message
    );
}

#[test]
fn test_abi_layout_05_06_hidden_and_pointer_exports_stay_accepted() {
    // A compiler helper is outside the C ABI surface, and a pointer is opaque:
    // both shapes remain legal even when they mention an over-aligned type.
    let mut table = TypeTable::new_v2();
    let over = over_aligned(&mut table);
    let hidden = export_module("abi_over_hidden", vec![over], Vec::new(), true, table)
        .expect("a hidden compiler helper is not a C ABI export");
    assert!(hidden.module().exports[0].is_hidden);

    let mut table = TypeTable::new_v2();
    let over = over_aligned(&mut table);
    let ptr = pointer_to(&mut table, over);
    let pointer_export = export_module("abi_over_ptr", vec![ptr], Vec::new(), false, table)
        .expect("a pointer to an over-aligned aggregate is opaque");
    assert_eq!(pointer_export.module().exports[0].params, vec![ptr]);
}

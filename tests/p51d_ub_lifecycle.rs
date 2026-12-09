// P5.1d --miri lifecycle tracing: definite-only use-after-free and
// double-free detection over module IR v2 (ADR-018 Phase 5 pillar 2).
// Red tests for utiny_ir::v2::check_module_undefined_behavior.
use std::sync::Once;

use utiny_core::diagnostic::SourceSpan;
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_VM64_V2, register_profile_descriptor,
};
use utiny_ir::v2::types::{Qualifiers, TypeId, TypeKind, TypeTable};
use utiny_ir::v2::{
    BlockIrV2, ExportFunc, FunctionIrV2, InstructionV2, ModuleIrV2, TerminatorV2,
    VerifiedModuleIrV2, check_module_undefined_behavior, verify_module_ir_v2,
};

const PROFILE: &str = "minilang/0.1";
const FILE: &str = "ub.mlang";

static REGISTER: Once = Once::new();

fn register_minilang() {
    REGISTER.call_once(|| {
        register_profile_descriptor(ProfileDescriptor {
            profile: PROFILE.to_owned(),
            language_family: "minilang".to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: vec![],
            source_extensions: vec![".mlang".to_owned()],
            entry_policy: EntrySignaturePolicy::I32Return,
            supports_stdlib: false,
            supports_parallel_modules: true,
            supports_multi_error_recovery: true,
        });
    });
}

fn span(start: usize, end: usize) -> SourceSpan {
    SourceSpan {
        file: FILE.to_owned(),
        start,
        end,
    }
}

fn pointer_ty(table: &mut TypeTable) -> TypeId {
    table.intern(TypeKind::Pointer {
        target: table.i64_id(),
        qualifiers: Qualifiers::default(),
        allow_arithmetic: false,
    })
}

fn build_module(
    module_id: &str,
    fn_name: &str,
    results: Vec<TypeId>,
    instructions: Vec<InstructionV2>,
    return_count: usize,
    table: TypeTable,
) -> ModuleIrV2 {
    let export = ExportFunc {
        symbol: fn_name.to_owned(),
        local_fn_idx: 0,
        params: vec![],
        results: results.clone(),
        is_public: true,
        is_hidden: false,
        source: Some(span(0, 16)),
    };
    let func = FunctionIrV2 {
        name: fn_name.to_owned(),
        params: vec![],
        results,
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions,
            terminator: TerminatorV2::Return {
                count: return_count,
            },
        }],
    };
    let mut module = ModuleIrV2 {
        module_id: module_id.to_owned(),
        language_profile: PROFILE.to_owned(),
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:abi".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: table,
        exports: vec![export],
        imports: vec![],
        functions: vec![func],
        init_functions: vec![],
        itables: vec![],
    };
    module.interface_digest = module.compute_interface_digest();
    module
}

fn verified(module: ModuleIrV2) -> VerifiedModuleIrV2 {
    register_minilang();
    verify_module_ir_v2(module).expect("fixture module must verify")
}

fn first_finding_code(module: ModuleIrV2) -> String {
    let verified = verified(module);
    check_module_undefined_behavior(&verified)
        .expect_err("expected a definite UB finding")
        .code
}

#[test]
fn t01_use_after_free_after_heap_free_is_rejected() {
    let mut table = TypeTable::new_v2();
    let i64_ty = table.i64_id();
    let ptr_ty = pointer_ty(&mut table);
    let instructions = vec![
        InstructionV2::Local(0, ptr_ty),
        InstructionV2::HeapAllocAt {
            ptr_ty,
            count_on_stack: false,
            source: span(0, 40),
        },
        InstructionV2::StoreLocal(0),
        InstructionV2::LoadLocal(0),
        InstructionV2::HeapFreeAt {
            ptr_ty,
            source: span(41, 80),
        },
        InstructionV2::LoadLocal(0),
        InstructionV2::LoadPtrAt {
            ptr_ty,
            volatile: false,
            atomic: false,
            source: span(81, 120),
        },
    ];
    let module = build_module("ub01", "uaf_probe", vec![i64_ty], instructions, 1, table);
    let code = first_finding_code(module);
    assert_eq!(code, "E-UB-USE-AFTER-FREE");
}

#[test]
fn t02_double_free_is_rejected() {
    let mut table = TypeTable::new_v2();
    let ptr_ty = pointer_ty(&mut table);
    let instructions = vec![
        InstructionV2::Local(0, ptr_ty),
        InstructionV2::HeapAllocAt {
            ptr_ty,
            count_on_stack: false,
            source: span(0, 40),
        },
        InstructionV2::StoreLocal(0),
        InstructionV2::LoadLocal(0),
        InstructionV2::HeapFreeAt {
            ptr_ty,
            source: span(41, 80),
        },
        InstructionV2::LoadLocal(0),
        InstructionV2::HeapFreeAt {
            ptr_ty,
            source: span(81, 120),
        },
    ];
    let module = build_module("ub02", "df_probe", vec![], instructions, 0, table);
    let code = first_finding_code(module);
    assert_eq!(code, "E-UB-DOUBLE-FREE");
}

#[test]
fn t03_clean_alloc_use_free_passes() {
    let mut table = TypeTable::new_v2();
    let ptr_ty = pointer_ty(&mut table);
    let instructions = vec![
        InstructionV2::Local(0, ptr_ty),
        InstructionV2::HeapAllocAt {
            ptr_ty,
            count_on_stack: false,
            source: span(0, 40),
        },
        InstructionV2::StoreLocal(0),
        InstructionV2::LoadLocal(0),
        InstructionV2::HeapFreeAt {
            ptr_ty,
            source: span(41, 80),
        },
    ];
    let module = build_module("ub03", "clean_probe", vec![], instructions, 0, table);
    let verified = verified(module);
    check_module_undefined_behavior(&verified).expect("clean alloc/free cycle must not be flagged");
}

//! ABI lifetime and allocator-ownership negatives (ABI-BOUND-06, ABI-BOUND-09).
//!
//! The module validator replays public exports over a provenance model: stack
//! allocations may not be returned, and allocation/free must stay inside one
//! allocator family. Hidden and private exports stay utiny-internal and are
//! exempt.

use std::sync::Once;

use utiny_core::diagnostic::{Diagnostic, SourceSpan};
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_VM64_V2, register_profile_descriptor,
};
use utiny_ir::v2::module::{ExportFunc, ImportFunc, ModuleIrV2, verify_module_ir_v2};
use utiny_ir::v2::{
    BlockIrV2, FunctionIrV2, InstructionV2, Qualifiers, TerminatorV2, TypeId, TypeKind, TypeTable,
};

const PROFILE: &str = "minilang/0.1";
const I32: TypeId = TypeId(6);
const I64: TypeId = TypeId(8);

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

fn span() -> SourceSpan {
    SourceSpan {
        file: "m.mlang".to_owned(),
        start: 12,
        end: 24,
    }
}

fn ptr_ty(table: &mut TypeTable) -> TypeId {
    table.intern(TypeKind::Pointer {
        target: I64,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: false,
    })
}

#[allow(clippy::too_many_arguments)]
fn module(
    table: TypeTable,
    symbol: &str,
    results: Vec<TypeId>,
    block_insts: Vec<Vec<InstructionV2>>,
    imports: Vec<ImportFunc>,
    is_public: bool,
    is_hidden: bool,
) -> ModuleIrV2 {
    ensure_profile();
    let last = block_insts.len() - 1;
    let blocks: Vec<BlockIrV2> = block_insts
        .into_iter()
        .enumerate()
        .map(|(idx, instructions)| BlockIrV2 {
            instructions,
            terminator: if idx == last {
                TerminatorV2::Return {
                    count: results.len(),
                }
            } else {
                TerminatorV2::Jump { target: idx + 1 }
            },
        })
        .collect();
    let function = FunctionIrV2 {
        name: "f0".to_owned(),
        params: Vec::new(),
        results: results.clone(),
        entry: 0,
        blocks,
    };
    let export = ExportFunc {
        symbol: symbol.to_owned(),
        local_fn_idx: 0,
        params: Vec::new(),
        results,
        is_public,
        is_hidden,
        source: None,
    };
    let mut module = ModuleIrV2 {
        module_id: "m_bound_neg".to_owned(),
        language_profile: PROFILE.to_owned(),
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:bound-neg".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: table,
        exports: vec![export],
        imports,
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
    let err = verify_module_ir_v2(module).expect_err("module must be rejected");
    assert_eq!(err.code, code, "{err:?}");
    assert_eq!(err.category, "project_config", "{err:?}");
    assert_eq!(err.stage, "link", "{err:?}");
    err
}

#[test]
fn test_bound06_01_returns_stack_pointer() {
    let mut table = TypeTable::new_v2();
    let ptr = ptr_ty(&mut table);
    let ptr_for_shape = ptr;
    let err = expect_code(
        module(
            table,
            "abi_leak",
            vec![ptr],
            vec![vec![
                InstructionV2::Local(0, ptr_for_shape),
                InstructionV2::StackAllocAt {
                    ptr_ty: ptr_for_shape,
                    count_on_stack: false,
                    readonly: false,
                    source: span(),
                },
                InstructionV2::StoreLocal(0),
                InstructionV2::LoadLocal(0),
            ]],
            Vec::new(),
            true,
            false,
        ),
        "E-ABI-LIFETIME-ESCAPE",
    );
    assert!(err.message.contains("ABI-BOUND-06"), "{}", err.message);
    assert!(err.message.contains("abi_leak"), "{}", err.message);
    assert_eq!(err.anchor.as_deref(), Some("link:abi:lifetime:abi_leak:0"));
}

#[test]
fn test_bound06_02_detects_leak_across_blocks() {
    let mut table = TypeTable::new_v2();
    let ptr = ptr_ty(&mut table);
    let err = expect_code(
        module(
            table,
            "abi_leak_cross",
            vec![ptr],
            vec![
                vec![
                    InstructionV2::Local(0, ptr),
                    InstructionV2::StackAllocAt {
                        ptr_ty: ptr,
                        count_on_stack: false,
                        readonly: false,
                        source: span(),
                    },
                    InstructionV2::StoreLocal(0),
                ],
                vec![InstructionV2::LoadLocal(0)],
            ],
            Vec::new(),
            true,
            false,
        ),
        "E-ABI-LIFETIME-ESCAPE",
    );
    assert!(err.message.contains("ABI-BOUND-06"), "{}", err.message);
}

#[test]
fn test_bound06_03_heap_pointer_return_passes() {
    let mut table = TypeTable::new_v2();
    let ptr = ptr_ty(&mut table);
    let imports = vec![ImportFunc {
        symbol: "malloc".to_owned(),
        params: vec![I64],
        results: vec![ptr],
        source: span(),
    }];
    verify_module_ir_v2(module(
        table,
        "abi_malloc_return",
        vec![ptr],
        vec![vec![
            InstructionV2::ConstInt { ty: I64, bits: 8 },
            InstructionV2::CallExtern { import_idx: 0 },
        ]],
        imports,
        true,
        false,
    ))
    .expect("returning malloc memory is caller-owned and ABI-stable");
}

#[test]
fn test_bound09_04_runtime_alloc_and_runtime_free_pass() {
    let mut table = TypeTable::new_v2();
    let ptr = ptr_ty(&mut table);
    verify_module_ir_v2(module(
        table,
        "abi_runtime_roundtrip",
        vec![I32],
        vec![vec![
            InstructionV2::ConstInt { ty: I64, bits: 16 },
            InstructionV2::HeapAllocAt {
                ptr_ty: ptr,
                count_on_stack: true,
                source: span(),
            },
            InstructionV2::HeapFreeAt {
                ptr_ty: ptr,
                source: span(),
            },
            InstructionV2::ConstInt { ty: I32, bits: 0 },
        ]],
        Vec::new(),
        true,
        false,
    ))
    .expect("utiny runtime allocation released by the same runtime is valid");
}

#[test]
fn test_bound09_05_malloc_and_c_free_pass() {
    let mut table = TypeTable::new_v2();
    let ptr = ptr_ty(&mut table);
    let imports = vec![
        ImportFunc {
            symbol: "malloc".to_owned(),
            params: vec![I64],
            results: vec![ptr],
            source: span(),
        },
        ImportFunc {
            symbol: "free".to_owned(),
            params: vec![ptr],
            results: Vec::new(),
            source: span(),
        },
    ];
    verify_module_ir_v2(module(
        table,
        "abi_c_roundtrip",
        vec![I32],
        vec![vec![
            InstructionV2::ConstInt { ty: I64, bits: 8 },
            InstructionV2::CallExtern { import_idx: 0 },
            InstructionV2::CallExtern { import_idx: 1 },
            InstructionV2::ConstInt { ty: I32, bits: 0 },
        ]],
        imports,
        true,
        false,
    ))
    .expect("malloc memory released with free is valid");
}

#[test]
fn test_bound09_06_runtime_free_on_malloc_memory() {
    let mut table = TypeTable::new_v2();
    let ptr = ptr_ty(&mut table);
    let imports = vec![ImportFunc {
        symbol: "malloc".to_owned(),
        params: vec![I64],
        results: vec![ptr],
        source: span(),
    }];
    let err = expect_code(
        module(
            table,
            "abi_mixed_free",
            vec![I32],
            vec![vec![
                InstructionV2::ConstInt { ty: I64, bits: 8 },
                InstructionV2::CallExtern { import_idx: 0 },
                InstructionV2::HeapFreeAt {
                    ptr_ty: ptr,
                    source: span(),
                },
                InstructionV2::ConstInt { ty: I32, bits: 0 },
            ]],
            imports,
            true,
            false,
        ),
        "E-ABI-OWNERSHIP-VIOLATION",
    );
    assert!(err.message.contains("ABI-BOUND-09"), "{}", err.message);
    assert!(
        err.message.contains("utiny-runtime free"),
        "{}",
        err.message
    );
}

#[test]
fn test_bound09_07_c_free_on_runtime_memory() {
    let mut table = TypeTable::new_v2();
    let ptr = ptr_ty(&mut table);
    let imports = vec![
        ImportFunc {
            symbol: "utiny_rt_alloc".to_owned(),
            params: vec![I64],
            results: vec![ptr],
            source: span(),
        },
        ImportFunc {
            symbol: "free".to_owned(),
            params: vec![ptr],
            results: Vec::new(),
            source: span(),
        },
    ];
    let err = expect_code(
        module(
            table,
            "abi_c_free_on_runtime",
            vec![I32],
            vec![vec![
                InstructionV2::ConstInt { ty: I64, bits: 8 },
                InstructionV2::CallExtern { import_idx: 0 },
                InstructionV2::CallExtern { import_idx: 1 },
                InstructionV2::ConstInt { ty: I32, bits: 0 },
            ]],
            imports,
            true,
            false,
        ),
        "E-ABI-OWNERSHIP-VIOLATION",
    );
    assert!(err.message.contains("C free"), "{}", err.message);
}

fn leak_blocks(table: &mut TypeTable) -> (TypeId, Vec<Vec<InstructionV2>>) {
    let ptr = ptr_ty(table);
    let blocks = vec![vec![
        InstructionV2::Local(0, ptr),
        InstructionV2::StackAllocAt {
            ptr_ty: ptr,
            count_on_stack: false,
            readonly: false,
            source: span(),
        },
        InstructionV2::StoreLocal(0),
        InstructionV2::LoadLocal(0),
    ]];
    (ptr, blocks)
}

#[test]
fn test_bound06_08_hidden_and_private_exports_are_exempt() {
    let mut hidden_table = TypeTable::new_v2();
    let (hidden_ptr, hidden_blocks) = leak_blocks(&mut hidden_table);
    verify_module_ir_v2(module(
        hidden_table,
        "abi_hidden_leak",
        vec![hidden_ptr],
        hidden_blocks,
        Vec::new(),
        true,
        true,
    ))
    .expect("hidden compiler helpers stay utiny-internal");

    let mut private_table = TypeTable::new_v2();
    let (private_ptr, private_blocks) = leak_blocks(&mut private_table);
    verify_module_ir_v2(module(
        private_table,
        "abi_private_leak",
        vec![private_ptr],
        private_blocks,
        Vec::new(),
        false,
        false,
    ))
    .expect("private exports stay utiny-internal");
}

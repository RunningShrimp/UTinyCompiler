// P5.1d/P5.1e --miri lifecycle tracing: definite-only use-after-free,
// double-free and uninitialized-read detection over module IR v2
// (ADR-018 Phase 5 pillar 2). Red tests for
// utiny_ir::v2::check_module_undefined_behavior.
use std::sync::Once;

use utiny_core::diagnostic::SourceSpan;
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_VM64_V2, register_profile_descriptor,
};
use utiny_ir::v2::types::{NominalId, Qualifiers, StructFieldDef, TypeId, TypeKind, TypeTable};
use utiny_ir::v2::{
    BlockIrV2, CastMode, ExportFunc, FunctionIrV2, ImportFunc, InstructionV2, ModuleIrV2,
    TerminatorV2, VerifiedModuleIrV2, check_module_undefined_behavior, verify_module_ir_v2,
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

fn build_module_raw(
    module_id: &str,
    fn_name: &str,
    results: Vec<TypeId>,
    blocks: Vec<BlockIrV2>,
    imports: Vec<ImportFunc>,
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
        blocks,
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
        imports,
        functions: vec![func],
        init_functions: vec![],
        itables: vec![],
        data_exports: Vec::new(),
        asm_units: Vec::new(),
    };
    module.interface_digest = module.compute_interface_digest();
    module
}

fn single_block(instructions: Vec<InstructionV2>, return_count: usize) -> Vec<BlockIrV2> {
    vec![BlockIrV2 {
        instructions,
        terminator: TerminatorV2::Return {
            count: return_count,
        },
    }]
}

fn build_module(
    module_id: &str,
    fn_name: &str,
    results: Vec<TypeId>,
    instructions: Vec<InstructionV2>,
    return_count: usize,
    table: TypeTable,
) -> ModuleIrV2 {
    build_module_raw(
        module_id,
        fn_name,
        results,
        single_block(instructions, return_count),
        vec![],
        table,
    )
}

fn build_module_with_imports(
    module_id: &str,
    fn_name: &str,
    results: Vec<TypeId>,
    instructions: Vec<InstructionV2>,
    imports: Vec<ImportFunc>,
    return_count: usize,
    table: TypeTable,
) -> ModuleIrV2 {
    build_module_raw(
        module_id,
        fn_name,
        results,
        single_block(instructions, return_count),
        imports,
        table,
    )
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

#[test]
fn t04_uninitialized_heap_read_is_rejected() {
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
        InstructionV2::LoadPtrAt {
            ptr_ty,
            volatile: false,
            atomic: false,
            source: span(41, 80),
        },
    ];
    let module = build_module("ub04", "uninit_probe", vec![i64_ty], instructions, 1, table);
    let code = first_finding_code(module);
    assert_eq!(code, "E-UB-UNINITIALIZED-READ");
}

#[test]
fn t05_store_through_pointer_before_read_passes() {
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
        InstructionV2::ConstInt {
            ty: i64_ty,
            bits: 7,
        },
        InstructionV2::StorePtrAt {
            ptr_ty,
            volatile: false,
            atomic: false,
            source: span(41, 80),
        },
        InstructionV2::LoadLocal(0),
        InstructionV2::LoadPtrAt {
            ptr_ty,
            volatile: false,
            atomic: false,
            source: span(81, 120),
        },
        // 993c617 added definite-leak reporting; the probe allocation is
        // freed here so this test keeps asserting only initialization.
        InstructionV2::LoadLocal(0),
        InstructionV2::HeapFreeAt {
            ptr_ty,
            source: span(121, 160),
        },
    ];
    let module = build_module("ub05", "store_probe", vec![i64_ty], instructions, 1, table);
    let verified = verified(module);
    check_module_undefined_behavior(&verified)
        .expect("a definite store must count as initialization");
}

#[test]
fn t06_calloc_memory_reads_as_initialized() {
    let mut table = TypeTable::new_v2();
    let i64_ty = table.i64_id();
    let ptr_ty = pointer_ty(&mut table);
    let imports = vec![
        ImportFunc {
            symbol: "calloc".to_owned(),
            params: vec![i64_ty],
            results: vec![ptr_ty],
            source: span(0, 24),
        },
        ImportFunc {
            symbol: "free".to_owned(),
            params: vec![ptr_ty],
            results: vec![],
            source: span(25, 49),
        },
    ];
    let instructions = vec![
        InstructionV2::Local(0, ptr_ty),
        InstructionV2::ConstInt {
            ty: i64_ty,
            bits: 8,
        },
        InstructionV2::CallExtern { import_idx: 0 },
        InstructionV2::StoreLocal(0),
        InstructionV2::LoadLocal(0),
        InstructionV2::LoadPtrAt {
            ptr_ty,
            volatile: false,
            atomic: false,
            source: span(41, 80),
        },
        // 993c617 added definite-leak reporting; the probe allocation is
        // freed through the calloc allocator family (ABI-BOUND-09 keeps
        // HeapFreeAt and extern calloc apart) so this test keeps asserting
        // only initialization.
        InstructionV2::LoadLocal(0),
        InstructionV2::CallExtern { import_idx: 1 },
    ];
    let module = build_module_with_imports(
        "ub06",
        "calloc_probe",
        vec![i64_ty],
        instructions,
        imports,
        1,
        table,
    );
    let verified = verified(module);
    check_module_undefined_behavior(&verified)
        .expect("calloc zeroes its memory, so reading it is defined");
}

#[test]
fn t07_branchy_join_never_reports_paths_that_still_own_the_allocation() {
    let mut table = TypeTable::new_v2();
    let i64_ty = table.i64_id();
    let ptr_ty = pointer_ty(&mut table);
    let blocks = vec![
        // 0: entry - allocate, initialize once, park the pointer in local 0.
        BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(0, ptr_ty),
                InstructionV2::HeapAllocAt {
                    ptr_ty,
                    count_on_stack: false,
                    source: span(0, 40),
                },
                InstructionV2::StoreLocal(0),
                InstructionV2::LoadLocal(0),
                InstructionV2::ConstInt {
                    ty: i64_ty,
                    bits: 7,
                },
                InstructionV2::StorePtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span(41, 80),
                },
                // Constant condition: the shape verifier explores both
                // successors regardless of the condition's value.
                InstructionV2::ConstBool(true),
            ],
            terminator: TerminatorV2::Branch {
                if_true: 1,
                if_false: 2,
            },
        },
        // 1: frees on this branch only, then jumps to the join.
        BlockIrV2 {
            instructions: vec![
                InstructionV2::LoadLocal(0),
                InstructionV2::HeapFreeAt {
                    ptr_ty,
                    source: span(81, 120),
                },
            ],
            terminator: TerminatorV2::Jump { target: 4 },
        },
        // 2: pass-through, enqueued before the join is first replayed.
        BlockIrV2 {
            instructions: vec![],
            terminator: TerminatorV2::Jump { target: 3 },
        },
        // 3: second pass-through; merges into the join AFTER it was first
        // seeded wholesale by block 1, so the pre-merge state must not fire.
        BlockIrV2 {
            instructions: vec![],
            terminator: TerminatorV2::Jump { target: 4 },
        },
        // 4: join - the freeing path does not dominate, so a load here is
        // not a definite use-after-free.
        BlockIrV2 {
            instructions: vec![
                InstructionV2::LoadLocal(0),
                InstructionV2::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span(121, 160),
                },
                // 993c617 added definite-leak reporting; the non-freeing
                // paths keep ownership, so the join frees before returning.
                InstructionV2::LoadLocal(0),
                InstructionV2::HeapFreeAt {
                    ptr_ty,
                    source: span(161, 200),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        },
    ];
    let module = build_module_raw("ub07", "diamond_probe", vec![i64_ty], blocks, vec![], table);
    let verified_module = verified(module);
    check_module_undefined_behavior(&verified_module)
        .expect("paths that never free the allocation must not be reported as use-after-free");
}

/// Two-function module: the last function is the exported entry probe, the
/// earlier ones are internal callees reachable through CallDirect.
fn build_module_functions(
    module_id: &str,
    export_name: &str,
    functions: Vec<FunctionIrV2>,
    table: TypeTable,
) -> ModuleIrV2 {
    let export_idx = functions.len() - 1;
    let export = ExportFunc {
        symbol: export_name.to_owned(),
        local_fn_idx: export_idx,
        params: functions[export_idx].params.clone(),
        results: functions[export_idx].results.clone(),
        is_public: true,
        is_hidden: false,
        source: Some(span(0, 16)),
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
        functions,
        init_functions: vec![],
        itables: vec![],
        data_exports: Vec::new(),
        asm_units: Vec::new(),
    };
    module.interface_digest = module.compute_interface_digest();
    module
}

#[test]
fn t08_callee_free_effect_marks_caller_local_freed() {
    let mut table = TypeTable::new_v2();
    let i64_ty = table.i64_id();
    let ptr_ty = pointer_ty(&mut table);
    let release = FunctionIrV2 {
        name: "release".to_owned(),
        params: vec![ptr_ty],
        results: vec![],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::LoadLocal(0),
                InstructionV2::HeapFreeAt {
                    ptr_ty,
                    source: span(1, 8),
                },
            ],
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };
    let caller = FunctionIrV2 {
        name: "caller_probe".to_owned(),
        params: vec![],
        results: vec![i64_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(0, ptr_ty),
                InstructionV2::HeapAllocAt {
                    ptr_ty,
                    count_on_stack: false,
                    source: span(0, 40),
                },
                InstructionV2::StoreLocal(0),
                InstructionV2::LoadLocal(0),
                InstructionV2::CallDirect { function: 0 },
                InstructionV2::LoadLocal(0),
                InstructionV2::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span(81, 120),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let module = build_module_functions("ub08", "caller_probe", vec![release, caller], table);
    let code = first_finding_code(module);
    assert_eq!(code, "E-UB-USE-AFTER-FREE");
}

#[test]
fn t09_callee_using_freed_parameter_is_rejected() {
    let mut table = TypeTable::new_v2();
    let ptr_ty = pointer_ty(&mut table);
    let i64_ty = table.i64_id();
    let own = FunctionIrV2 {
        name: "own".to_owned(),
        params: vec![ptr_ty],
        results: vec![],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(1, i64_ty),
                InstructionV2::LoadLocal(0),
                InstructionV2::HeapFreeAt {
                    ptr_ty,
                    source: span(1, 8),
                },
                InstructionV2::LoadLocal(0),
                InstructionV2::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span(9, 16),
                },
                InstructionV2::StoreLocal(1),
            ],
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };
    let main = FunctionIrV2 {
        name: "entry_probe".to_owned(),
        params: vec![],
        results: vec![],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![],
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };
    let module = build_module_functions("ub09", "entry_probe", vec![own, main], table);
    let code = first_finding_code(module);
    assert_eq!(code, "E-UB-USE-AFTER-FREE");
}

#[test]
fn t10_passing_pointer_to_clean_callee_keeps_caller_alive() {
    let mut table = TypeTable::new_v2();
    let i64_ty = table.i64_id();
    let ptr_ty = table.intern(TypeKind::Pointer {
        target: i64_ty,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: true,
    });
    // The callee touches the pointer value but never frees it.
    let observe = FunctionIrV2 {
        name: "observe".to_owned(),
        params: vec![ptr_ty],
        results: vec![],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(1, ptr_ty),
                InstructionV2::LoadLocal(0),
                InstructionV2::ConstInt {
                    ty: i64_ty,
                    bits: 1,
                },
                InstructionV2::PtrAddAt {
                    ptr_ty,
                    source: span(1, 8),
                },
                InstructionV2::StoreLocal(1),
            ],
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };
    let caller = FunctionIrV2 {
        name: "alive_probe".to_owned(),
        params: vec![],
        results: vec![i64_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(0, ptr_ty),
                InstructionV2::HeapAllocAt {
                    ptr_ty,
                    count_on_stack: false,
                    source: span(0, 40),
                },
                InstructionV2::StoreLocal(0),
                InstructionV2::LoadLocal(0),
                InstructionV2::ConstInt {
                    ty: i64_ty,
                    bits: 7,
                },
                InstructionV2::StorePtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span(41, 80),
                },
                InstructionV2::LoadLocal(0),
                InstructionV2::CallDirect { function: 0 },
                InstructionV2::LoadLocal(0),
                InstructionV2::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span(121, 160),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let module = build_module_functions("ub10", "alive_probe", vec![observe, caller], table);
    let verified = verified(module);
    check_module_undefined_behavior(&verified)
        .expect("a callee that never frees must keep the caller's allocation alive");
}

// ---------------------------------------------------------------------------
// Interprocedural null-pointer dereference (P5.1f sibling summary).
//
// The callee summary gains a second slot set: parameter indexes dereferenced
// on every path. A caller that passes a proven-null constant (ConstNull,
// possibly through a ptr-to-ptr cast that keeps pointer provenance) into such
// a parameter is rejected at the call site, and an in-function dereference of
// a proven-null constant is rejected directly.
// ---------------------------------------------------------------------------

fn deref_callee(name: &str, table: &mut TypeTable) -> FunctionIrV2 {
    let i64_ty = table.i64_id();
    let ptr_ty = pointer_ty(table);
    FunctionIrV2 {
        name: name.to_owned(),
        params: vec![ptr_ty],
        results: vec![i64_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::LoadLocal(0),
                InstructionV2::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span(21, 60),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    }
}

#[test]
fn t11_in_function_const_null_deref_is_rejected() {
    let mut table = TypeTable::new_v2();
    let i64_ty = table.i64_id();
    let ptr_ty = pointer_ty(&mut table);
    let func = FunctionIrV2 {
        name: "null_probe".to_owned(),
        params: vec![],
        results: vec![i64_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::ConstNull(ptr_ty),
                InstructionV2::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span(41, 80),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let module = build_module_functions("ub11", "null_probe", vec![func], table);
    assert_eq!(first_finding_code(module), "E-UB-NULL-DEREF");
}

#[test]
fn t12_null_argument_to_dereferencing_callee_is_rejected() {
    let mut table = TypeTable::new_v2();
    let i64_ty = table.i64_id();
    let ptr_ty = pointer_ty(&mut table);
    let callee = deref_callee("load_at", &mut table);
    let caller = FunctionIrV2 {
        name: "caller_probe".to_owned(),
        params: vec![],
        results: vec![i64_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::ConstNull(ptr_ty),
                InstructionV2::CallDirect { function: 0 },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let module = build_module_functions("ub12", "caller_probe", vec![callee, caller], table);
    assert_eq!(first_finding_code(module), "E-UB-NULL-ARG");
}

#[test]
fn t13_cast_null_keeps_provenance_into_call() {
    let mut table = TypeTable::new_v2();
    let i64_ty = table.i64_id();
    let ptr_ty = pointer_ty(&mut table);
    let callee = deref_callee("load_at", &mut table);
    let caller = FunctionIrV2 {
        name: "caller_probe".to_owned(),
        params: vec![],
        results: vec![i64_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::ConstNull(ptr_ty),
                InstructionV2::CastAt {
                    from: ptr_ty,
                    to: ptr_ty,
                    mode: CastMode::PtrToPtr,
                    source: span(11, 20),
                },
                InstructionV2::CallDirect { function: 0 },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let module = build_module_functions("ub13", "caller_probe", vec![callee, caller], table);
    assert_eq!(first_finding_code(module), "E-UB-NULL-ARG");
}

#[test]
fn t14_heap_argument_to_dereferencing_callee_is_accepted() {
    let mut table = TypeTable::new_v2();
    let i64_ty = table.i64_id();
    let ptr_ty = pointer_ty(&mut table);
    let callee = deref_callee("load_at", &mut table);
    let caller = FunctionIrV2 {
        name: "caller_probe".to_owned(),
        params: vec![],
        results: vec![i64_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::HeapAllocAt {
                    ptr_ty,
                    count_on_stack: false,
                    source: span(1, 40),
                },
                InstructionV2::CallDirect { function: 0 },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let module = build_module_functions("ub14", "caller_probe", vec![callee, caller], table);
    let verified = verified(module);
    check_module_undefined_behavior(&verified)
        .expect("a proven non-null argument must not be reported");
}

#[test]
fn t15_partially_dereferenced_parameter_is_not_summarized() {
    let mut table = TypeTable::new_v2();
    let i64_ty = table.i64_id();
    let ptr_ty = pointer_ty(&mut table);
    // The callee dereferences its parameter only on one of two paths; the
    // definite-only summary must stay empty, so a null caller is not reported.
    let callee = FunctionIrV2 {
        name: "maybe_load".to_owned(),
        params: vec![ptr_ty],
        results: vec![i64_ty],
        entry: 0,
        blocks: vec![
            // Branch before any dereference: each successor is a full path.
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::Local(1, i64_ty),
                    // Constant condition: the shape verifier explores both
                    // successors regardless of the condition's value.
                    InstructionV2::ConstBool(true),
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 1,
                    if_false: 2,
                },
            },
            // Path 1 dereferences the parameter...
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::LoadPtrAt {
                        ptr_ty,
                        volatile: false,
                        atomic: false,
                        source: span(21, 60),
                    },
                    InstructionV2::StoreLocal(1),
                    InstructionV2::LoadLocal(1),
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
            // ...path 2 never touches it.
            BlockIrV2 {
                instructions: vec![InstructionV2::ConstInt {
                    ty: i64_ty,
                    bits: 7,
                }],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    };
    let caller = FunctionIrV2 {
        name: "caller_probe".to_owned(),
        params: vec![],
        results: vec![i64_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::ConstNull(ptr_ty),
                InstructionV2::CallDirect { function: 0 },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let module = build_module_functions("ub15", "caller_probe", vec![callee, caller], table);
    let verified = verified(module);
    check_module_undefined_behavior(&verified)
        .expect("a parameter dereferenced on only some paths must not join the summary");
}

// ---------------------------------------------------------------------------
// Null-tracking surface completion (T28, sibling of the deref summary):
// taking a field address through a proven-null base is rejected, and a
// callee that returns the proven-null constant on every path propagates
// that provenance to the caller, whose dereference is then rejected.
// ---------------------------------------------------------------------------

#[test]
fn t16_field_pointer_through_null_base_is_rejected() {
    let mut table = TypeTable::new_v2();
    let i64_ty = table.i64_id();
    let holder = table.intern(TypeKind::Struct {
        nominal_id: NominalId {
            profile: PROFILE.to_owned(),
            file: FILE.to_owned(),
            name: "Holder".to_owned(),
            def_digest: "sha256:nullprobe".to_owned(),
        },
        fields: vec![StructFieldDef {
            name: "value".to_owned(),
            ty: i64_ty,
            byte_offset: 0,
            bitfield: None,
            embedded: false,
        }],
        size: 8,
        align: 8,
        has_flex_array: false,
        flex_member: None,
    });
    let ptr_ty = table.intern(TypeKind::Pointer {
        target: holder,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: false,
    });
    // FieldPtr yields a pointer to the field type (i64), not to the holder.
    let field_ptr_ty = table.intern(TypeKind::Pointer {
        target: i64_ty,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: false,
    });
    let func = FunctionIrV2 {
        name: "null_probe".to_owned(),
        params: vec![],
        results: vec![field_ptr_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::ConstNull(ptr_ty),
                InstructionV2::FieldPtr {
                    ptr_ty,
                    field_idx: 0,
                    out_ptr_ty: field_ptr_ty,
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let module = build_module_functions("ub16", "null_probe", vec![func], table);
    assert_eq!(first_finding_code(module), "E-UB-NULL-DEREF");
}

#[test]
fn t17_callee_returning_null_on_every_path_poisons_caller_deref() {
    let mut table = TypeTable::new_v2();
    let i64_ty = table.i64_id();
    let ptr_ty = pointer_ty(&mut table);
    let callee = FunctionIrV2 {
        name: "always_null".to_owned(),
        params: vec![],
        results: vec![ptr_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![InstructionV2::ConstNull(ptr_ty)],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let caller = FunctionIrV2 {
        name: "caller_probe".to_owned(),
        params: vec![],
        results: vec![i64_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::CallDirect { function: 0 },
                InstructionV2::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span(41, 80),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let module = build_module_functions("ub17", "caller_probe", vec![callee, caller], table);
    assert_eq!(first_finding_code(module), "E-UB-NULL-DEREF");
}

#[test]
fn t18_callee_returning_heap_is_accepted() {
    let mut table = TypeTable::new_v2();
    let i64_ty = table.i64_id();
    let ptr_ty = pointer_ty(&mut table);
    let callee = FunctionIrV2 {
        name: "fresh_alloc".to_owned(),
        params: vec![],
        results: vec![ptr_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![InstructionV2::HeapAllocAt {
                ptr_ty,
                count_on_stack: false,
                source: span(1, 40),
            }],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let caller = FunctionIrV2 {
        name: "caller_probe".to_owned(),
        params: vec![],
        results: vec![i64_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::CallDirect { function: 0 },
                InstructionV2::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span(41, 80),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let module = build_module_functions("ub18", "caller_probe", vec![callee, caller], table);
    let verified = verified(module);
    check_module_undefined_behavior(&verified)
        .expect("a callee returning a real allocation must not poison the caller");
}

#[test]
fn t19_null_provenance_survives_local_roundtrip_is_rejected() {
    // Regression guard for the local-slot provenance path: a proven-null
    // constant stored into a local keeps its origin, so the later load and
    // dereference still reports (no separate "dangling stack" pass needed
    // for locals; heap aliases remain a value-flow extension).
    let mut table = TypeTable::new_v2();
    let i64_ty = table.i64_id();
    let ptr_ty = pointer_ty(&mut table);
    let func = FunctionIrV2 {
        name: "null_probe".to_owned(),
        params: vec![],
        results: vec![i64_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(1, ptr_ty),
                InstructionV2::ConstNull(ptr_ty),
                InstructionV2::StoreLocal(1),
                InstructionV2::LoadLocal(1),
                InstructionV2::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span(41, 80),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let module = build_module_functions("ub19", "null_probe", vec![func], table);
    assert_eq!(first_finding_code(module), "E-UB-NULL-DEREF");
}

// ---------------------------------------------------------------------------
// Heap-alias null value flow (T30 ruling, per-site content summary): a null
// constant stored into a heap allocation is recovered when the allocation is
// loaded through the same site, so the chained dereference reports.
// ---------------------------------------------------------------------------

#[test]
fn t20_null_stored_into_heap_is_recovered_on_load_chain() {
    let mut table = TypeTable::new_v2();
    let i64_ty = table.i64_id();
    // A pointer-to-pointer slot: the heap cell holds a pointer value, and
    // the null constant stored into it has the cell's pointee type.
    let ptr_ty = pointer_ty(&mut table); // Pointer<i64>
    let slot_ptr_ty = table.intern(TypeKind::Pointer {
        target: ptr_ty,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: false,
    }); // Pointer<Pointer<i64>>
    let func = FunctionIrV2 {
        name: "heap_null_probe".to_owned(),
        params: vec![],
        results: vec![i64_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(0, slot_ptr_ty),
                InstructionV2::HeapAllocAt {
                    ptr_ty: slot_ptr_ty,
                    count_on_stack: false,
                    source: span(1, 40),
                },
                InstructionV2::StoreLocal(0),
                // *p = null;  (null has the cell's pointee type; the base
                // is pushed first so the value sits on top of the stack)
                InstructionV2::LoadLocal(0),
                InstructionV2::ConstNull(ptr_ty),
                InstructionV2::StorePtrAt {
                    ptr_ty: slot_ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span(41, 80),
                },
                // x = *p;  y = *x;  -- the second dereference sees null.
                InstructionV2::LoadLocal(0),
                InstructionV2::LoadPtrAt {
                    ptr_ty: slot_ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span(81, 120),
                },
                InstructionV2::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span(121, 160),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let module = build_module_functions("ub20", "heap_null_probe", vec![func], table);
    assert_eq!(first_finding_code(module), "E-UB-NULL-DEREF");
}

// TEST-UB-ALIAS-SENTINEL: a pointer recovered through a heap cell inherits
// the stored allocation's origin, so freeing the target and then using the
// recovered alias is still a definite use-after-free (site_content chain).
#[test]
fn t21_alias_recovered_through_heap_cell_uaf_is_rejected() {
    let mut table = TypeTable::new_v2();
    let i64_ty = table.i64_id();
    let ptr_ty = pointer_ty(&mut table); // Pointer<i64>
    let slot_ptr_ty = table.intern(TypeKind::Pointer {
        target: ptr_ty,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: false,
    }); // Pointer<Pointer<i64>>
    let func = FunctionIrV2 {
        name: "alias_uaf_probe".to_owned(),
        params: vec![],
        results: vec![i64_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(0, slot_ptr_ty),
                InstructionV2::Local(1, ptr_ty),
                // cell = alloc A
                InstructionV2::HeapAllocAt {
                    ptr_ty: slot_ptr_ty,
                    count_on_stack: false,
                    source: span(1, 40),
                },
                InstructionV2::StoreLocal(0),
                // target = alloc B
                InstructionV2::HeapAllocAt {
                    ptr_ty,
                    count_on_stack: false,
                    source: span(41, 80),
                },
                InstructionV2::StoreLocal(1),
                // *cell = target  (site_content[A] = origin(B))
                InstructionV2::LoadLocal(0),
                InstructionV2::LoadLocal(1),
                InstructionV2::StorePtrAt {
                    ptr_ty: slot_ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span(81, 120),
                },
                // free(target)
                InstructionV2::LoadLocal(1),
                InstructionV2::HeapFreeAt {
                    ptr_ty,
                    source: span(121, 160),
                },
                // alias = *cell  (inherits origin(B)); *alias -> freed B
                InstructionV2::LoadLocal(0),
                InstructionV2::LoadPtrAt {
                    ptr_ty: slot_ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span(161, 200),
                },
                InstructionV2::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span(201, 240),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let module = build_module_functions("ub21", "alias_uaf_probe", vec![func], table);
    assert_eq!(first_finding_code(module), "E-UB-USE-AFTER-FREE");
}

// TEST-UB-OOB-01: pointer arithmetic past a constant-size allocation is a
// static out-of-bounds when the offset is a known constant.
#[test]
fn t22_const_offset_past_alloc_len_is_rejected() {
    let mut table = TypeTable::new_v2();
    let i64_ty = table.i64_id();
    let ptr_ty = table.intern(TypeKind::Pointer {
        target: i64_ty,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: true, // PtrAddAt requires an arithmetic pointer
    });
    let instructions = vec![
        InstructionV2::Local(0, ptr_ty),
        InstructionV2::HeapAllocAt {
            ptr_ty,
            count_on_stack: false, // one i64 -> 8 bytes
            source: span(0, 40),
        },
        InstructionV2::StoreLocal(0),
        // initialize the cell so the later load is not an uninitialized read
        InstructionV2::LoadLocal(0),
        InstructionV2::ConstInt {
            ty: i64_ty,
            bits: 7,
        },
        InstructionV2::StorePtrAt {
            ptr_ty,
            volatile: false,
            atomic: false,
            source: span(20, 30),
        },
        InstructionV2::LoadLocal(0),
        InstructionV2::ConstInt {
            ty: i64_ty,
            bits: 16, // element offset 2 -> 16 bytes >= 8
        },
        InstructionV2::PtrAddAt {
            ptr_ty,
            source: span(41, 80),
        },
        InstructionV2::LoadPtrAt {
            ptr_ty,
            volatile: false,
            atomic: false,
            source: span(81, 120),
        },
    ];
    let module = build_module("ub22", "oob_probe", vec![i64_ty], instructions, 1, table);
    assert_eq!(first_finding_code(module), "E-UB-PTR-OUT-OF-BOUNDS");
}

// TEST-UB-OOB-02: an offset inside the allocation stays clean.
#[test]
fn t24_const_offset_inside_alloc_len_is_clean() {
    let mut table = TypeTable::new_v2();
    let i64_ty = table.i64_id();
    let ptr_ty = table.intern(TypeKind::Pointer {
        target: i64_ty,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: true,
    });
    let instructions = vec![
        InstructionV2::Local(0, ptr_ty),
        InstructionV2::HeapAllocAt {
            ptr_ty,
            count_on_stack: false,
            source: span(0, 40),
        },
        InstructionV2::StoreLocal(0),
        InstructionV2::LoadLocal(0),
        InstructionV2::ConstInt {
            ty: i64_ty,
            bits: 7,
        },
        InstructionV2::StorePtrAt {
            ptr_ty,
            volatile: false,
            atomic: false,
            source: span(20, 30),
        },
        InstructionV2::LoadLocal(0),
        InstructionV2::ConstInt {
            ty: i64_ty,
            bits: 0,
        },
        InstructionV2::PtrAddAt {
            ptr_ty,
            source: span(41, 80),
        },
        InstructionV2::LoadPtrAt {
            ptr_ty,
            volatile: false,
            atomic: false,
            source: span(81, 120),
        },
        // free the allocation so the clean probe is not a leak finding
        InstructionV2::LoadLocal(0),
        InstructionV2::HeapFreeAt {
            ptr_ty,
            source: span(241, 280),
        },
    ];
    let module = build_module(
        "ub24",
        "inbounds_probe",
        vec![i64_ty],
        instructions,
        1,
        table,
    );
    let finding = check_module_undefined_behavior(&verified(module))
        .err()
        .map(|d| d.code);
    assert!(finding.is_none(), "finding: {finding:?}");
}

// TEST-UB-OOB-03: interprocedural reach — the callee offsets its parameter
// by 16 bytes on every path, so passing an 8-byte allocation crashes before
// the callee is even entered.
#[test]
fn t23_callee_reach_exceeds_caller_alloc_len_is_rejected() {
    let mut table = TypeTable::new_v2();
    let i64_ty = table.i64_id();
    let ptr_ty = table.intern(TypeKind::Pointer {
        target: i64_ty,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: true,
    });
    // callee: dereferences param 0 at +16 bytes (probe fn, returns nothing)
    let callee = FunctionIrV2 {
        name: "reach_target".to_owned(),
        params: vec![ptr_ty],
        results: vec![],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                // *p = 0 through a +16 element offset: the arithmetic itself
                // already steps past the caller's 8-byte allocation.
                InstructionV2::LoadLocal(0),
                InstructionV2::ConstInt {
                    ty: i64_ty,
                    bits: 16,
                },
                InstructionV2::PtrAddAt {
                    ptr_ty,
                    source: span(1, 40),
                },
                InstructionV2::ConstInt {
                    ty: i64_ty,
                    bits: 0,
                },
                InstructionV2::StorePtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span(41, 80),
                },
            ],
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };
    // caller: alloc 8 bytes, pass it to the callee
    let caller = FunctionIrV2 {
        name: "reach_caller".to_owned(),
        params: vec![],
        results: vec![],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(0, ptr_ty),
                InstructionV2::HeapAllocAt {
                    ptr_ty,
                    count_on_stack: false,
                    source: span(100, 140),
                },
                InstructionV2::StoreLocal(0),
                InstructionV2::LoadLocal(0),
                InstructionV2::CallDirect { function: 0 },
            ],
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };
    let module = build_module_functions("ub23", "reach_caller", vec![callee, caller], table);
    assert_eq!(first_finding_code(module), "E-UB-PTR-OUT-OF-BOUNDS");
}

#[test]
fn t25_callee_freeing_the_pointee_of_a_param_invalidates_the_callers_object() {
    // TEST-UB-INTERPROC-ALIAS-FREE: the callee only dereferences its
    // parameter and frees whatever it finds there. The caller's allocation
    // is therefore released behind its back; any later load through the
    // same pointer must still report use-after-free.
    let mut table = TypeTable::new_v2();
    let i64_ty = table.i64_id();
    let ptr_ty = pointer_ty(&mut table);
    let cell_ty = table.intern(TypeKind::Pointer {
        target: ptr_ty,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: true,
    });
    // callee: frees whatever dereferencing its param yields (*q), without
    // ever freeing q itself.
    let callee = FunctionIrV2 {
        name: "ub25_callee".to_owned(),
        params: vec![cell_ty],
        results: vec![],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::LoadLocal(0),
                InstructionV2::LoadPtrAt {
                    ptr_ty: cell_ty,
                    volatile: false,
                    atomic: false,
                    source: span(200, 210),
                },
                InstructionV2::HeapFreeAt {
                    ptr_ty,
                    source: span(220, 232),
                },
            ],
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };
    // caller: allocates a cell and an object, stores the object pointer
    // into the cell, passes the cell pointer to the callee, then reads
    // through the object pointer afterwards.
    let caller = FunctionIrV2 {
        name: "alias_free_caller".to_owned(),
        params: vec![],
        results: vec![i64_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(0, cell_ty),
                InstructionV2::Local(1, ptr_ty),
                InstructionV2::HeapAllocAt {
                    ptr_ty: cell_ty,
                    count_on_stack: false,
                    source: span(300, 340),
                },
                InstructionV2::StoreLocal(0),
                InstructionV2::HeapAllocAt {
                    ptr_ty,
                    count_on_stack: false,
                    source: span(342, 382),
                },
                InstructionV2::StoreLocal(1),
                InstructionV2::LoadLocal(0),
                InstructionV2::LoadLocal(1),
                InstructionV2::StorePtrAt {
                    ptr_ty: cell_ty,
                    volatile: false,
                    atomic: false,
                    source: span(384, 396),
                },
                InstructionV2::LoadLocal(0),
                InstructionV2::CallDirect { function: 0 },
                InstructionV2::LoadLocal(1),
                InstructionV2::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span(400, 410),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let module = build_module_functions("ub25", "alias_free_caller", vec![callee, caller], table);
    assert_eq!(first_finding_code(module), "E-UB-USE-AFTER-FREE");
}

#[test]
fn t26_callee_freeing_via_a_heap_stash_still_invalidates_the_callers_object() {
    let mut table = TypeTable::new_v2();
    let i64_ty = table.i64_id();
    let ptr_ty = pointer_ty(&mut table);
    let cell_ty = table.intern(TypeKind::Pointer {
        target: ptr_ty,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: true,
    });
    // callee: stashes the parameter pointer into a heap cell, frees the
    // stashed pointer through the cell, and returns.
    let stash_free = FunctionIrV2 {
        name: "stash_free".to_owned(),
        params: vec![ptr_ty],
        results: vec![],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(1, cell_ty),
                InstructionV2::HeapAllocAt {
                    ptr_ty: cell_ty,
                    count_on_stack: false,
                    source: span(0, 40),
                },
                InstructionV2::StoreLocal(1),
                InstructionV2::LoadLocal(1),
                InstructionV2::LoadLocal(0),
                InstructionV2::StorePtrAt {
                    ptr_ty: cell_ty,
                    volatile: false,
                    atomic: false,
                    source: span(41, 80),
                },
                InstructionV2::LoadLocal(1),
                InstructionV2::LoadPtrAt {
                    ptr_ty: cell_ty,
                    volatile: false,
                    atomic: false,
                    source: span(81, 120),
                },
                InstructionV2::HeapFreeAt {
                    ptr_ty,
                    source: span(121, 160),
                },
                InstructionV2::LoadLocal(1),
                InstructionV2::HeapFreeAt {
                    ptr_ty: cell_ty,
                    source: span(161, 200),
                },
            ],
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };
    // caller: identical to the direct-free case, but the callee only
    // reaches the object through its own heap stash.
    let caller = FunctionIrV2 {
        name: "stash_caller".to_owned(),
        params: vec![],
        results: vec![i64_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(0, ptr_ty),
                InstructionV2::HeapAllocAt {
                    ptr_ty,
                    count_on_stack: false,
                    source: span(200, 240),
                },
                InstructionV2::StoreLocal(0),
                InstructionV2::LoadLocal(0),
                InstructionV2::CallDirect { function: 0 },
                InstructionV2::LoadLocal(0),
                InstructionV2::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span(241, 280),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let module = build_module_functions("ub11", "stash_caller", vec![stash_free, caller], table);
    let code = first_finding_code(module);
    assert_eq!(code, "E-UB-USE-AFTER-FREE");
}

#[test]
fn t27_callee_returning_freed_param_poisons_caller_deref() {
    // T30: a callee that releases its parameter on the sole path and hands
    // the dangling origin back poisons the caller's dereference of the
    // returned pointer (the freed twin of t17's proven-null return).
    let mut table = TypeTable::new_v2();
    let i64_ty = table.i64_id();
    let ptr_ty = pointer_ty(&mut table);
    let callee = FunctionIrV2 {
        name: "free_and_return".to_owned(),
        params: vec![ptr_ty],
        results: vec![ptr_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::LoadLocal(0),
                InstructionV2::HeapFreeAt {
                    ptr_ty,
                    source: span(1, 8),
                },
                InstructionV2::LoadLocal(0),
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let caller = FunctionIrV2 {
        name: "caller_probe".to_owned(),
        params: vec![],
        results: vec![i64_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(0, ptr_ty),
                InstructionV2::HeapAllocAt {
                    ptr_ty,
                    count_on_stack: false,
                    source: span(0, 40),
                },
                InstructionV2::CallDirect { function: 0 },
                InstructionV2::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span(41, 80),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let module = build_module_functions("ub27", "caller_probe", vec![callee, caller], table);
    assert_eq!(first_finding_code(module), "E-UB-USE-AFTER-FREE");
}

#[test]
fn t28_partially_freed_return_stays_clean() {
    // T30 definite-only guard: only one of two paths frees the parameter
    // before returning it, so the merge retracts the fact and the caller's
    // dereference stays clean.
    let mut table = TypeTable::new_v2();
    let i64_ty = table.i64_id();
    let ptr_ty = pointer_ty(&mut table);
    let callee = FunctionIrV2 {
        name: "sometimes_free".to_owned(),
        params: vec![ptr_ty],
        results: vec![ptr_ty],
        entry: 0,
        blocks: vec![
            // 0: entry -- fork on a constant condition; the shape verifier
            // explores both successors regardless of the value.
            BlockIrV2 {
                instructions: vec![InstructionV2::ConstBool(true)],
                terminator: TerminatorV2::Branch {
                    if_true: 1,
                    if_false: 2,
                },
            },
            // 1: frees the parameter on this branch only.
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::HeapFreeAt {
                        ptr_ty,
                        source: span(1, 8),
                    },
                ],
                terminator: TerminatorV2::Jump { target: 3 },
            },
            // 2: pass-through.
            BlockIrV2 {
                instructions: vec![],
                terminator: TerminatorV2::Jump { target: 3 },
            },
            // 3: join -- the free does not dominate, so returning the
            // parameter is not a definite dangling return.
            BlockIrV2 {
                instructions: vec![InstructionV2::LoadLocal(0)],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    };
    let caller = FunctionIrV2 {
        name: "caller_probe".to_owned(),
        params: vec![],
        results: vec![i64_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(0, ptr_ty),
                InstructionV2::HeapAllocAt {
                    ptr_ty,
                    count_on_stack: false,
                    source: span(0, 40),
                },
                InstructionV2::CallDirect { function: 0 },
                InstructionV2::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span(41, 80),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let module = build_module_functions("ub28", "caller_probe", vec![callee, caller], table);
    let verified = verified(module);
    check_module_undefined_behavior(&verified)
        .expect("a return freed on only some paths must not poison the caller");
}

#[test]
fn t29_callee_returning_self_freed_heap_site_poisons_caller_deref() {
    // T30: the dangling return does not need a parameter -- a heap site the
    // callee allocated and released on the sole path poisons the caller too.
    let mut table = TypeTable::new_v2();
    let i64_ty = table.i64_id();
    let ptr_ty = pointer_ty(&mut table);
    let callee = FunctionIrV2 {
        name: "alloc_free_return".to_owned(),
        params: vec![],
        results: vec![ptr_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(0, ptr_ty),
                InstructionV2::HeapAllocAt {
                    ptr_ty,
                    count_on_stack: false,
                    source: span(1, 8),
                },
                InstructionV2::StoreLocal(0),
                InstructionV2::LoadLocal(0),
                InstructionV2::HeapFreeAt {
                    ptr_ty,
                    source: span(9, 16),
                },
                InstructionV2::LoadLocal(0),
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let caller = FunctionIrV2 {
        name: "caller_probe".to_owned(),
        params: vec![],
        results: vec![i64_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::CallDirect { function: 0 },
                InstructionV2::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span(41, 80),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let module = build_module_functions("ub29", "caller_probe", vec![callee, caller], table);
    assert_eq!(first_finding_code(module), "E-UB-USE-AFTER-FREE");
}

#[test]
fn t30_callee_double_freeing_its_param_directly_is_rejected() {
    // T31: a callee that releases the same parameter twice with direct
    // HeapFreeAt ops is a double free inside the callee itself — the param
    // arm must consult `freed` exactly like the heap-site arm does.
    let mut table = TypeTable::new_v2();
    let ptr_ty = pointer_ty(&mut table);
    let callee = FunctionIrV2 {
        name: "free_param_twice".to_owned(),
        params: vec![ptr_ty],
        results: vec![],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::LoadLocal(0),
                InstructionV2::HeapFreeAt {
                    ptr_ty,
                    source: span(1, 8),
                },
                InstructionV2::LoadLocal(0),
                InstructionV2::HeapFreeAt {
                    ptr_ty,
                    source: span(2, 8),
                },
            ],
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };
    let caller = FunctionIrV2 {
        name: "caller_probe".to_owned(),
        params: vec![],
        results: vec![],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(0, ptr_ty),
                InstructionV2::HeapAllocAt {
                    ptr_ty,
                    count_on_stack: false,
                    source: span(0, 40),
                },
                InstructionV2::CallDirect { function: 0 },
            ],
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };
    let module = build_module_functions("ub30", "caller_probe", vec![callee, caller], table);
    assert_eq!(first_finding_code(module), "E-UB-DOUBLE-FREE");
}

#[test]
fn t31_freed_return_sentinel_propagates_through_chained_callers() {
    // T32: B frees its param and returns it; A forwards its own param to B
    // and returns B's result unchanged; C allocates, calls A and
    // dereferences the result. The FREED_RETURN_ORIGIN sentinel must ride
    // through A's summary (returns_freed(A) has to become true even though
    // A never freed anything itself), otherwise the hop-2 caller misses
    // the dangling return.
    let mut table = TypeTable::new_v2();
    let ptr_ty = pointer_ty(&mut table);
    let callee = FunctionIrV2 {
        name: "free_and_return".to_owned(),
        params: vec![ptr_ty],
        results: vec![ptr_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::LoadLocal(0),
                InstructionV2::HeapFreeAt {
                    ptr_ty,
                    source: span(1, 8),
                },
                InstructionV2::LoadLocal(0),
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let middle = FunctionIrV2 {
        name: "passthrough".to_owned(),
        params: vec![ptr_ty],
        results: vec![ptr_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::LoadLocal(0),
                InstructionV2::CallDirect { function: 0 },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let i64_ty = table.i64_id();
    let caller = FunctionIrV2 {
        name: "caller_probe".to_owned(),
        params: vec![],
        results: vec![i64_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(0, ptr_ty),
                InstructionV2::HeapAllocAt {
                    ptr_ty,
                    count_on_stack: false,
                    source: span(0, 40),
                },
                InstructionV2::StoreLocal(0),
                InstructionV2::LoadLocal(0),
                InstructionV2::CallDirect { function: 1 },
                InstructionV2::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span(41, 80),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let module =
        build_module_functions("ub31", "caller_probe", vec![callee, middle, caller], table);
    assert_eq!(first_finding_code(module), "E-UB-USE-AFTER-FREE");
}

#[test]
fn t32_freed_return_chain_stays_definite_only() {
    // T32 guard: A hands back the chained sentinel on one path and a fresh
    // allocation on the other, so its summary must stay returns_freed=false
    // (definite-only) and C's dereference must stay clean.
    let mut table = TypeTable::new_v2();
    let ptr_ty = pointer_ty(&mut table);
    let callee = FunctionIrV2 {
        name: "free_and_return".to_owned(),
        params: vec![ptr_ty],
        results: vec![ptr_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::LoadLocal(0),
                InstructionV2::HeapFreeAt {
                    ptr_ty,
                    source: span(1, 8),
                },
                InstructionV2::LoadLocal(0),
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let middle = FunctionIrV2 {
        name: "mixed_passthrough".to_owned(),
        params: vec![ptr_ty],
        results: vec![ptr_ty],
        entry: 0,
        blocks: vec![
            BlockIrV2 {
                instructions: vec![InstructionV2::ConstBool(true)],
                terminator: TerminatorV2::Branch {
                    if_true: 1,
                    if_false: 2,
                },
            },
            // 1: the chained path — param flows into B and the (freed)
            // result comes straight back.
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::CallDirect { function: 0 },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
            // 2: the clean path — a fresh allocation nobody released.
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::Local(1, ptr_ty),
                    InstructionV2::HeapAllocAt {
                        ptr_ty,
                        count_on_stack: false,
                        source: span(21, 40),
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    };
    let i64_ty = table.i64_id();
    let caller = FunctionIrV2 {
        name: "caller_probe".to_owned(),
        params: vec![],
        results: vec![i64_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(0, ptr_ty),
                InstructionV2::HeapAllocAt {
                    ptr_ty,
                    count_on_stack: false,
                    source: span(0, 40),
                },
                InstructionV2::StoreLocal(0),
                InstructionV2::LoadLocal(0),
                InstructionV2::CallDirect { function: 1 },
                InstructionV2::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span(41, 80),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let module =
        build_module_functions("ub32", "caller_probe", vec![callee, middle, caller], table);
    check_module_undefined_behavior(&verified(module))
        .expect("partial-path chain must stay clean (definite-only)");
}

#[test]
fn t33_pointee_free_rides_through_passthrough_callers() {
    // T33: the leaf releases the pointee of its cell parameter (p51e
    // single hop); a passthrough middle that forwards the cell without
    // dereferencing it must re-export the effect, or the chain drops the
    // release at the second hop and the caller's dereference goes silent.
    let mut table = TypeTable::new_v2();
    let ptr_ty = pointer_ty(&mut table);
    let cell_ty = table.intern(TypeKind::Pointer {
        target: ptr_ty,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: false,
    });
    let i64_ty = table.i64_id();
    let leaf = FunctionIrV2 {
        name: "release_pointee".to_owned(),
        params: vec![cell_ty],
        results: vec![],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::LoadLocal(0),
                InstructionV2::LoadPtrAt {
                    ptr_ty: cell_ty,
                    volatile: false,
                    atomic: false,
                    source: span(1, 8),
                },
                InstructionV2::HeapFreeAt {
                    ptr_ty,
                    source: span(2, 8),
                },
            ],
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };
    let middle = FunctionIrV2 {
        name: "passthrough".to_owned(),
        params: vec![cell_ty],
        results: vec![],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::LoadLocal(0),
                InstructionV2::CallDirect { function: 0 },
            ],
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };
    let caller = FunctionIrV2 {
        name: "caller_probe".to_owned(),
        params: vec![],
        results: vec![i64_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(0, ptr_ty),
                InstructionV2::HeapAllocAt {
                    ptr_ty,
                    count_on_stack: false,
                    source: span(0, 20),
                },
                InstructionV2::StoreLocal(0),
                InstructionV2::Local(1, cell_ty),
                InstructionV2::HeapAllocAt {
                    ptr_ty: cell_ty,
                    count_on_stack: false,
                    source: span(21, 40),
                },
                InstructionV2::StoreLocal(1),
                InstructionV2::LoadLocal(1),
                InstructionV2::LoadLocal(0),
                InstructionV2::StorePtrAt {
                    ptr_ty: cell_ty,
                    volatile: false,
                    atomic: false,
                    source: span(41, 60),
                },
                InstructionV2::LoadLocal(1),
                InstructionV2::CallDirect { function: 1 },
                InstructionV2::LoadLocal(0),
                InstructionV2::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span(61, 80),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let module = build_module_functions("ub33", "caller_probe", vec![leaf, middle, caller], table);
    assert_eq!(first_finding_code(module), "E-UB-USE-AFTER-FREE");
}

#[test]
fn t34_single_hop_pointee_free_still_resolves_cell_content() {
    // T33 guard: without a passthrough middle, the p51e single hop must
    // keep resolving the caller-side content record; the chain re-export
    // must not weaken it.
    let mut table = TypeTable::new_v2();
    let ptr_ty = pointer_ty(&mut table);
    let cell_ty = table.intern(TypeKind::Pointer {
        target: ptr_ty,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: false,
    });
    let i64_ty = table.i64_id();
    let leaf = FunctionIrV2 {
        name: "release_pointee".to_owned(),
        params: vec![cell_ty],
        results: vec![],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::LoadLocal(0),
                InstructionV2::LoadPtrAt {
                    ptr_ty: cell_ty,
                    volatile: false,
                    atomic: false,
                    source: span(1, 8),
                },
                InstructionV2::HeapFreeAt {
                    ptr_ty,
                    source: span(2, 8),
                },
            ],
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };
    let caller = FunctionIrV2 {
        name: "caller_probe".to_owned(),
        params: vec![],
        results: vec![i64_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(0, ptr_ty),
                InstructionV2::HeapAllocAt {
                    ptr_ty,
                    count_on_stack: false,
                    source: span(0, 20),
                },
                InstructionV2::StoreLocal(0),
                InstructionV2::Local(1, cell_ty),
                InstructionV2::HeapAllocAt {
                    ptr_ty: cell_ty,
                    count_on_stack: false,
                    source: span(21, 40),
                },
                InstructionV2::StoreLocal(1),
                InstructionV2::LoadLocal(1),
                InstructionV2::LoadLocal(0),
                InstructionV2::StorePtrAt {
                    ptr_ty: cell_ty,
                    volatile: false,
                    atomic: false,
                    source: span(41, 60),
                },
                InstructionV2::LoadLocal(1),
                InstructionV2::CallDirect { function: 0 },
                InstructionV2::LoadLocal(0),
                InstructionV2::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: span(61, 80),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let module = build_module_functions("ub34", "caller_probe", vec![leaf, caller], table);
    assert_eq!(first_finding_code(module), "E-UB-USE-AFTER-FREE");
}

#[test]
fn t35_callee_cell_overwrite_must_not_resurrect_stale_record() {
    // T34: the callee stores its own fresh allocation through the cell
    // parameter and releases it. The caller's content record for that cell
    // is stale after the call; freeing "through the cell" afterwards must
    // stay clean instead of reporting a phantom double free.
    let mut table = TypeTable::new_v2();
    let ptr_ty = pointer_ty(&mut table);
    let cell_ty = table.intern(TypeKind::Pointer {
        target: ptr_ty,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: false,
    });
    let overwrite = FunctionIrV2 {
        name: "overwrite_cell".to_owned(),
        params: vec![cell_ty],
        results: vec![],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(1, ptr_ty),
                InstructionV2::HeapAllocAt {
                    ptr_ty,
                    count_on_stack: false,
                    source: span(1, 8),
                },
                InstructionV2::StoreLocal(1),
                InstructionV2::LoadLocal(0),
                InstructionV2::LoadLocal(1),
                InstructionV2::StorePtrAt {
                    ptr_ty: cell_ty,
                    volatile: false,
                    atomic: false,
                    source: span(9, 16),
                },
                InstructionV2::LoadLocal(1),
                InstructionV2::HeapFreeAt {
                    ptr_ty,
                    source: span(17, 24),
                },
            ],
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };
    let caller = FunctionIrV2 {
        name: "caller_probe".to_owned(),
        params: vec![],
        results: vec![],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::Local(0, ptr_ty),
                InstructionV2::HeapAllocAt {
                    ptr_ty,
                    count_on_stack: false,
                    source: span(0, 20),
                },
                InstructionV2::StoreLocal(0),
                InstructionV2::Local(1, cell_ty),
                InstructionV2::HeapAllocAt {
                    ptr_ty: cell_ty,
                    count_on_stack: false,
                    source: span(21, 40),
                },
                InstructionV2::StoreLocal(1),
                InstructionV2::LoadLocal(1),
                InstructionV2::LoadLocal(0),
                InstructionV2::StorePtrAt {
                    ptr_ty: cell_ty,
                    volatile: false,
                    atomic: false,
                    source: span(41, 60),
                },
                InstructionV2::LoadLocal(0),
                InstructionV2::HeapFreeAt {
                    ptr_ty,
                    source: span(61, 68),
                },
                InstructionV2::LoadLocal(1),
                InstructionV2::CallDirect { function: 0 },
                InstructionV2::LoadLocal(1),
                InstructionV2::LoadPtrAt {
                    ptr_ty: cell_ty,
                    volatile: false,
                    atomic: false,
                    source: span(69, 76),
                },
                InstructionV2::HeapFreeAt {
                    ptr_ty,
                    source: span(77, 84),
                },
            ],
            terminator: TerminatorV2::Return { count: 0 },
        }],
    };
    let module = build_module_functions("ub35", "caller_probe", vec![overwrite, caller], table);
    let verified = verified(module);
    check_module_undefined_behavior(&verified)
        .expect("a callee cell overwrite must not resurrect the caller's stale record");
}

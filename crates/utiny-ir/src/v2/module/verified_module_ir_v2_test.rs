use super::*;
use crate::v2::inst::{BlockIrV2, FunctionIrV2, TerminatorV2};
use crate::v2::types::TypeId;

fn void_fn(name: &str) -> FunctionIrV2 {
    FunctionIrV2 {
        name: name.to_owned(),
        params: Vec::new(),
        results: Vec::new(),
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Return { count: 0 },
        }],
    }
}

fn sig_fn(name: &str, params: Vec<TypeId>, results: Vec<TypeId>) -> FunctionIrV2 {
    FunctionIrV2 {
        name: name.to_owned(),
        params,
        results,
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Return { count: 0 },
        }],
    }
}

fn empty_module(functions: Vec<FunctionIrV2>, init_functions: Vec<usize>) -> ModuleIrV2 {
    let table = TypeTable::new_v2();
    let _ = table.i32_id();
    let mut module = ModuleIrV2 {
        module_id: "m".to_owned(),
        language_profile: "c11/0.3".to_owned(),
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:test".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: table,
        exports: Vec::new(),
        imports: Vec::new(),
        functions,
        init_functions,
        itables: Vec::new(),
        data_exports: Vec::new(),
        asm_units: Vec::new(),
    };
    module.interface_digest = module.compute_interface_digest();
    module
}

fn assert_reserved_error(tag: &str, err: &utiny_core::diagnostic::Diagnostic, name: &str) {
    assert_eq!(err.code, "E-MOD-FORMAT", "{tag}: code");
    assert!(
        err.message.contains(name),
        "{tag}: message must name {name:?}: {}",
        err.message
    );
    assert!(
        err.message
            .contains("reserved synthetic globals initializer name"),
        "{tag}: message must explain the reserved namespace: {}",
        err.message
    );
    assert!(
        err.message.contains("user code may not define it"),
        "{tag}: message must forbid user definitions: {}",
        err.message
    );
}

/// D1: a strict synthetic init name outside `init_functions` is rejected.
#[test]
fn module_rejects_unlisted_unprefixed_init_name() {
    let m = empty_module(
        vec![void_fn("main"), void_fn("__utiny_globals_init")],
        Vec::new(),
    );
    let err = verify_module_ir_v2(m).expect_err("unlisted strict name must fail");
    assert_reserved_error("unprefixed", &err, "__utiny_globals_init");
}

/// D1: the linker prefix form (`__m<digits>_`) is also reserved and cannot be
/// defined as a user function outside `init_functions`.
#[test]
fn module_rejects_unlisted_prefixed_init_name() {
    let m = empty_module(
        vec![void_fn("main"), void_fn("__m2___utiny_globals_init_1")],
        Vec::new(),
    );
    let err = verify_module_ir_v2(m).expect_err("unlisted prefix name must fail");
    assert_reserved_error("prefixed", &err, "__m2___utiny_globals_init_1");
}

/// D1: every `init_functions` entry must be a reserved synthetic name.
#[test]
fn module_rejects_init_function_with_non_reserved_name() {
    let m = empty_module(vec![void_fn("main"), void_fn("init0")], vec![1]);
    let err = verify_module_ir_v2(m).expect_err("non-reserved init name must fail");
    assert_reserved_error("init0", &err, "init0");
}

/// D1: an `init_functions` entry must have no parameters or results.
#[test]
fn module_rejects_init_function_with_parameters_or_results() {
    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let mut params = empty_module(Vec::new(), Vec::new());
    params.local_type_table = table;
    params.functions = vec![
        void_fn("main"),
        sig_fn("__utiny_globals_init", vec![i32_ty], Vec::new()),
    ];
    params.init_functions = vec![1];
    params.interface_digest = params.compute_interface_digest();
    let err = verify_module_ir_v2(params).expect_err("init params must fail");
    assert_reserved_error("init-params", &err, "__utiny_globals_init");

    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let mut results = empty_module(Vec::new(), Vec::new());
    results.local_type_table = table;
    results.functions = vec![
        void_fn("main"),
        sig_fn("__utiny_globals_init_1", Vec::new(), vec![i32_ty]),
    ];
    results.init_functions = vec![1];
    results.interface_digest = results.compute_interface_digest();
    let err = verify_module_ir_v2(results).expect_err("init results must fail");
    assert_reserved_error("init-results", &err, "__utiny_globals_init_1");
}

/// D1: a valid module with a reserved strict init function (and its chunk
/// suffix) listed in `init_functions` passes; ordinary marker-like names that
/// are not strict reserved names also pass.
#[test]
fn module_accepts_declared_init_functions_and_ordinary_marker_names() {
    let m = empty_module(
        vec![
            void_fn("main"),
            void_fn("__utiny_globals_init"),
            void_fn("__utiny_globals_init_1"),
            void_fn("__utiny_globals_init_evil"),
        ],
        vec![1, 2],
    );
    verify_module_ir_v2(m).expect("declared init functions must verify");

    let m = empty_module(
        vec![void_fn("main"), void_fn("__utiny_globals_init_evil")],
        Vec::new(),
    );
    verify_module_ir_v2(m).expect("non-strict marker-like name stays ordinary");
}

/// D1: a module that already carries a linker-prefixed init function listed in
/// `init_functions` verifies (the linked-name form is allowed).
#[test]
fn module_accepts_prefixed_linked_init_function() {
    let m = empty_module(
        vec![void_fn("main"), void_fn("__m2___utiny_globals_init")],
        vec![1],
    );
    verify_module_ir_v2(m).expect("listed prefixed init must verify");
}

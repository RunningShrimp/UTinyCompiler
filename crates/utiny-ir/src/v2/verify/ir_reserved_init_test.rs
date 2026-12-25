use std::collections::BTreeMap;

use super::*;
use crate::v2::inst::{BlockIrV2, FunctionIrV2, InstructionV2, ProgramIrV2, TerminatorV2};
use crate::v2::{TypeId, TypeTable, VerifiedIrV2};
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::TARGET_VM64_V2;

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

fn i32_main(instructions: Vec<InstructionV2>, i32_ty: TypeId) -> FunctionIrV2 {
    let mut insts = instructions;
    insts.push(InstructionV2::ConstInt {
        ty: i32_ty,
        bits: 0,
    });
    FunctionIrV2 {
        name: "main".to_owned(),
        params: Vec::new(),
        results: vec![i32_ty],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: insts,
            terminator: TerminatorV2::Return { count: 1 },
        }],
    }
}

fn program(
    functions: Vec<FunctionIrV2>,
    exports: BTreeMap<String, usize>,
) -> Result<VerifiedIrV2, Box<utiny_core::diagnostic::Diagnostic>> {
    let table = TypeTable::new_v2();
    let program = ProgramIrV2 {
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:test".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest: table.digest(),
        aggregate_layout_digest: table.aggregate_layout_digest(),
        type_table: table,
        functions,
        itables: Vec::new(),
        extern_imports: Vec::new(),
        exports,
        lazy_functions: BTreeMap::new(),
        asm_units: Vec::new(),
    };
    verify_ir_v2(program, "c11/0.3")
}

fn assert_reserved_error(tag: &str, err: &utiny_core::diagnostic::Diagnostic, name: &str) {
    assert_eq!(err.code, "E-IR-FUNCTIONS", "{tag}: code");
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

/// Whole-project verifier: a raw unprefixed reserved name cannot be defined
/// (Go1/0.2 and other WholeProjectV2 frontends bypass module verification).
#[test]
fn whole_program_rejects_unreserved_init_name() {
    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let err = program(
        vec![
            i32_main(Vec::new(), i32_ty),
            void_fn("__utiny_globals_init"),
        ],
        BTreeMap::new(),
    )
    .expect_err("whole-program strict name must fail");
    assert_reserved_error("whole-strict", &err, "__utiny_globals_init");
}

/// Whole-project verifier: the linker prefix form is reserved unless the
/// program has the link entry export shape.
#[test]
fn whole_program_rejects_prefix_init_name_without_link_exports() {
    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let err = program(
        vec![
            i32_main(Vec::new(), i32_ty),
            void_fn("__m2___utiny_globals_init"),
        ],
        BTreeMap::new(),
    )
    .expect_err("whole-program prefixed name must fail without link exports");
    assert_reserved_error("whole-prefixed", &err, "__m2___utiny_globals_init");
}

/// Linked programs legitimately carry prefixed synthetic init functions, are
/// exported through `main` at index 0, and call them from the entry block.
#[test]
fn linked_program_accepts_prefixed_init_function() {
    let table = TypeTable::new_v2();
    let i32_ty = table.i32_id();
    let exports = BTreeMap::from([("main".to_owned(), 0usize)]);
    program(
        vec![
            i32_main(vec![InstructionV2::CallDirect { function: 1 }], i32_ty),
            void_fn("__m0___utiny_globals_init"),
        ],
        exports,
    )
    .expect("linked program with prefixed init must verify");
}

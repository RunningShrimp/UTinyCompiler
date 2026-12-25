//! W12-A · IR v2 variadic CALLS (ABI-CC-07; the user ruled on 2026-12-19
//! that variadic calls and definitions are supported).
//!
//! A variadic call keeps the fixed parameters on the operand stack exactly
//! like `CallDirect` and follows them with `tail` operands, the last one on
//! top (the default argument promotions already applied by the frontend):
//! - `CallDirectVariadic { function, tail }`
//! - `CallExternVariadic { import_idx, tail }`
//! - `CallIndirectVariadic { func_ty, tail, source }` (callee, fixed, tail)
//!
//! verify pops `tail` operands first — each must be a scalar or a pointer —
//! then the fixed parameters by signature. The VM does not execute a
//! variadic call: it reports a diagnostic instead of panicking.
//!
//! The instructions are built through serde (the adjacent `kind`/`value`
//! tag), so this file compiles on a compiler that lacks the variants and its
//! red state is an assertion, not a compile error.

use utiny_core::diagnostic::SourceSpan;
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::TARGET_VM64_V2;
use utiny_ir::v2::types::{
    FloatWidth, IntWidth, NominalId, Qualifiers, TypeId, TypeKind, TypeTable,
};
use utiny_ir::v2::{
    BlockIrV2, FunctionIrV2, ImportFunc, InstructionV2, ProgramIrV2, RunLimitsV2, TerminatorV2,
    execute_v2, verify_ir_v2,
};

use serde_json::{Value, json};

const PROFILE: &str = "c11-native/0.5";

fn span(start: usize, end: usize) -> SourceSpan {
    SourceSpan {
        file: "va.ir".to_owned(),
        start,
        end,
    }
}

/// Decodes one instruction; a compiler without the variant fails here, in
/// an assertion rather than at build time.
fn decode(j: Value) -> InstructionV2 {
    match serde_json::from_value::<InstructionV2>(j.clone()) {
        Ok(inst) => inst,
        Err(err) => panic!("IR v2 must accept the variadic instruction {j}: {err}"),
    }
}

fn id(ty: TypeId) -> Value {
    serde_json::to_value(ty).expect("a TypeId serializes")
}

fn const_int(ty: TypeId, bits: u64) -> Value {
    json!({"kind": "const_int", "value": {"ty": id(ty), "bits": bits}})
}

fn const_float(ty: TypeId, bits: u64) -> Value {
    json!({"kind": "const_float", "value": {"ty": id(ty), "bits": bits}})
}

fn const_null(ty: TypeId) -> Value {
    json!({"kind": "const_null", "value": id(ty)})
}

/// `sum` is function 1 of every program below; it returns nothing.
fn call_direct_variadic(tail: u32) -> Value {
    json!({"kind": "call_direct_variadic", "value": {"function": 1, "tail": tail}})
}

fn call_extern_variadic(import_idx: usize, tail: u32) -> Value {
    json!({"kind": "call_extern_variadic", "value": {"import_idx": import_idx, "tail": tail}})
}

fn call_indirect_variadic(func_ty: TypeId, tail: u32) -> Value {
    json!({
        "kind": "call_indirect_variadic",
        "value": {"func_ty": id(func_ty), "tail": tail, "source": span(1, 2)}
    })
}

fn body(insts: Vec<InstructionV2>, count: usize) -> Vec<BlockIrV2> {
    vec![BlockIrV2 {
        instructions: insts,
        terminator: TerminatorV2::Return { count },
    }]
}

fn wrap(table: TypeTable, functions: Vec<FunctionIrV2>, imports: Vec<ImportFunc>) -> ProgramIrV2 {
    let type_table_digest = table.digest();
    let aggregate_layout_digest = table.aggregate_layout_digest();
    ProgramIrV2 {
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:0000000000000000000000000000000000000000000000000000000000000001"
            .to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest,
        aggregate_layout_digest,
        type_table: table,
        functions,
        itables: Vec::new(),
        asm_units: Vec::new(),
        extern_imports: imports,
        lazy_functions: Default::default(),
        exports: Default::default(),
    }
}

struct Tys {
    i32: TypeId,
    i64: TypeId,
    f64: TypeId,
    ptr: TypeId,
    agg: TypeId,
    func: TypeId,
}

fn tys() -> (TypeTable, Tys) {
    let mut table = TypeTable::new_v2();
    let i32 = table.intern(TypeKind::Int {
        width: IntWidth::I32,
        signed: true,
    });
    let i64 = table.intern(TypeKind::Int {
        width: IntWidth::I64,
        signed: true,
    });
    let f64 = table.intern(TypeKind::Float {
        width: FloatWidth::F64,
    });
    let ptr = table.intern(TypeKind::Pointer {
        target: i64,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: false,
    });
    let agg = table.intern(TypeKind::Struct {
        nominal_id: NominalId {
            profile: PROFILE.to_owned(),
            file: "va.ir".to_owned(),
            name: "Pair".to_owned(),
            def_digest: "sha256:pair".to_owned(),
        },
        fields: Vec::new(),
        size: 16,
        align: 8,
        has_flex_array: false,
        flex_member: None,
    });
    let func = table.intern(TypeKind::Func {
        params: vec![i64],
        results: vec![],
        is_closure: false,
    });
    (
        table,
        Tys {
            i32,
            i64,
            f64,
            ptr,
            agg,
            func,
        },
    )
}

/// `void sum(long a) { }` — the callee keeps its fixed parameter; how a
/// definition consumes the tail is the definitions slice, not this one.
fn sum(i64: TypeId) -> FunctionIrV2 {
    FunctionIrV2 {
        name: "sum".to_owned(),
        params: vec![i64],
        results: vec![],
        entry: 0,
        blocks: body(Vec::new(), 0),
    }
}

/// `int main(void) { <insts>; return 0; }` — `c11-native/0.5` wants an
/// `i32` entry, so no test returns a call result.
fn main_of(insts: Vec<Value>, t: &Tys) -> FunctionIrV2 {
    let mut insts: Vec<InstructionV2> = insts.into_iter().map(decode).collect();
    insts.push(InstructionV2::ConstInt { ty: t.i32, bits: 0 });
    FunctionIrV2 {
        name: "main".to_owned(),
        params: vec![],
        results: vec![t.i32],
        entry: 0,
        blocks: body(insts, 1),
    }
}

/// verify takes `functions[0]` for the entry, so `main` leads and `sum`
/// is function 1.
fn program(table: TypeTable, main: FunctionIrV2, i64: TypeId) -> ProgramIrV2 {
    wrap(table, vec![main, sum(i64)], Vec::new())
}

fn code_of(p: ProgramIrV2) -> String {
    match verify_ir_v2(p, PROFILE) {
        Ok(_) => panic!("verify must reject this program"),
        Err(err) => err.code,
    }
}

fn require_ok(p: ProgramIrV2, what: &str) {
    if let Err(err) = verify_ir_v2(p, PROFILE) {
        panic!("{what}: {err:?}");
    }
}

/// The three instructions exist and keep their shape through a round trip.
#[test]
fn variadic_call_instructions_round_trip() {
    let (_table, t) = tys();
    for j in [
        call_direct_variadic(2),
        call_extern_variadic(0, 2),
        call_indirect_variadic(t.func, 1),
    ] {
        let back = serde_json::to_value(decode(j.clone())).expect("serializes");
        assert_eq!(
            back, j,
            "the wire shape of a variadic call is its serde tag"
        );
    }
}

/// A direct variadic call whose tail mixes a float and a pointer verifies.
#[test]
fn verify_accepts_a_direct_variadic_call() {
    let (table, t) = tys();
    let main = main_of(
        vec![
            const_int(t.i64, 7),
            const_float(t.f64, 1.5f64.to_bits()),
            const_null(t.ptr),
            call_direct_variadic(2),
        ],
        &t,
    );
    require_ok(
        program(table, main, t.i64),
        "two scalar tail operands verify",
    );
}

/// An extern variadic call pops the declared import parameters, then the tail.
#[test]
fn verify_accepts_an_extern_variadic_call() {
    let (table, t) = tys();
    let import = ImportFunc {
        symbol: "log".to_owned(),
        params: vec![t.ptr],
        results: vec![],
        source: span(1, 2),
    };
    let main = main_of(
        vec![
            const_null(t.ptr),
            const_int(t.i64, 1),
            call_extern_variadic(0, 1),
        ],
        &t,
    );
    require_ok(
        wrap(table, vec![main], vec![import]),
        "the extern tail verifies",
    );
}

/// An indirect variadic call pops callee, fixed parameter and tail.
#[test]
fn verify_accepts_an_indirect_variadic_call() {
    let (table, t) = tys();
    let main = main_of(
        vec![
            json!({"kind": "local", "value": [0, id(t.func)]}),
            const_null(t.func),
            json!({"kind": "store_local", "value": 0}),
            json!({"kind": "load_local", "value": 0}),
            const_int(t.i64, 7),
            const_int(t.i64, 1),
            call_indirect_variadic(t.func, 1),
        ],
        &t,
    );
    require_ok(program(table, main, t.i64), "the indirect tail verifies");
}

/// `tail` must agree with the operand stack: a call that consumes too few
/// leaves an operand behind, one that names too many runs off the stack.
#[test]
fn verify_rejects_a_tail_that_disagrees_with_the_stack() {
    let (table, t) = tys();
    let operands = vec![
        const_int(t.i64, 7),
        const_int(t.i64, 1),
        const_int(t.i64, 2),
    ];
    let mut too_few = operands.clone();
    too_few.push(call_direct_variadic(1));
    assert_eq!(
        code_of(program(table.clone(), main_of(too_few, &t), t.i64)),
        "E-IR-SHAPE",
        "the unlisted tail operand must fail the stack check"
    );
    let mut too_many = operands;
    too_many.push(call_direct_variadic(3));
    assert_eq!(
        code_of(program(table, main_of(too_many, &t), t.i64)),
        "E-IR-SHAPE",
        "a tail longer than the stack must fail the stack check"
    );
}

/// A tail operand has no variadic ABI unless it is a scalar or a pointer.
#[test]
fn verify_rejects_an_aggregate_tail_operand() {
    let (table, t) = tys();
    let mut main = main_of(Vec::new(), &t);
    main.blocks = body(
        vec![
            InstructionV2::Local(0, t.agg),
            InstructionV2::ConstInt { ty: t.i64, bits: 7 },
            InstructionV2::LoadLocal(0),
            decode(call_direct_variadic(1)),
            InstructionV2::ConstInt { ty: t.i32, bits: 0 },
        ],
        1,
    );
    let err = verify_ir_v2(program(table, main, t.i64), PROFILE)
        .expect_err("an aggregate tail operand must not verify");
    assert_eq!(err.code, "E-IR-TYPE");
    assert!(
        err.message.contains("variadic"),
        "the diagnostic names the variadic tail: {}",
        err.message
    );
}

/// The VM does not execute a variadic call; it reports instead of panicking.
#[test]
fn vm_reports_a_variadic_call_instead_of_panicking() {
    let (table, t) = tys();
    let main = main_of(
        vec![
            const_int(t.i64, 7),
            const_int(t.i64, 1),
            call_direct_variadic(1),
        ],
        &t,
    );
    let verified =
        verify_ir_v2(program(table, main, t.i64), PROFILE).expect("the program verifies");
    let err = execute_v2(&verified, RunLimitsV2::default())
        .expect_err("the VM must refuse a variadic call");
    assert_eq!(err.code, "E-UNSUPPORTED-FEATURE");
}

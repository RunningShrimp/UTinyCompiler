//! W13-A (VA-1 D, ABI-CC-07): the IR v2 shape of variadic function
//! definitions — `MarkVariadic` plus the four C11 7.16 va_list builtins.
//!
//! - `MarkVariadic` is a no-op marker on a variadic function definition (the
//!   LIR/c11-emit signature writer turns it into `...`);
//! - `VaStart { ptr_ty, last_param }`, `VaEnd { ptr_ty }`,
//!   `VaCopy { ptr_ty }` (dst then src on the stack) consume pointers to the
//!   va_list storage; `VaArg { ptr_ty, ty }` consumes one pointer and pushes
//!   a value of the scalar type `ty`.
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
    BlockIrV2, FunctionIrV2, InstructionV2, ProgramIrV2, RunLimitsV2, TerminatorV2, execute_v2,
    verify_ir_v2,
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
        Err(err) => panic!("IR v2 must accept the va_list instruction {j}: {err}"),
    }
}

fn id(ty: TypeId) -> Value {
    serde_json::to_value(ty).expect("a TypeId serializes")
}

fn const_int(ty: TypeId, bits: u64) -> Value {
    json!({"kind": "const_int", "value": {"ty": id(ty), "bits": bits}})
}

fn const_null(ty: TypeId) -> Value {
    json!({"kind": "const_null", "value": id(ty)})
}

fn mark_variadic() -> Value {
    json!({"kind": "mark_variadic"})
}

fn va_start(ptr_ty: TypeId, last_param: u32) -> Value {
    json!({
        "kind": "va_start",
        "value": {"ptr_ty": id(ptr_ty), "last_param": last_param, "source": span(1, 2)}
    })
}

fn va_end(ptr_ty: TypeId) -> Value {
    json!({"kind": "va_end", "value": {"ptr_ty": id(ptr_ty), "source": span(2, 3)}})
}

fn va_copy(ptr_ty: TypeId) -> Value {
    json!({"kind": "va_copy", "value": {"ptr_ty": id(ptr_ty), "source": span(3, 4)}})
}

fn va_arg(ptr_ty: TypeId, ty: TypeId) -> Value {
    json!({
        "kind": "va_arg",
        "value": {"ptr_ty": id(ptr_ty), "ty": id(ty), "source": span(4, 5)}
    })
}

fn store_ptr(ptr_ty: TypeId) -> Value {
    json!({
        "kind": "store_ptr_at",
        "value": {"ptr_ty": id(ptr_ty), "volatile": false, "atomic": false, "source": span(5, 6)}
    })
}

fn body(insts: Vec<InstructionV2>, count: usize) -> Vec<BlockIrV2> {
    vec![BlockIrV2 {
        instructions: insts,
        terminator: TerminatorV2::Return { count },
    }]
}

struct Tys {
    i32: TypeId,
    i64: TypeId,
    f64: TypeId,
    ptr: TypeId,
    agg: TypeId,
    /// `struct __va_list_tag *`
    va_ptr: TypeId,
    /// `struct __va_list_tag (*)[1]`
    va_arr_ptr: TypeId,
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
    let va_tag = table.intern(TypeKind::Struct {
        nominal_id: NominalId {
            profile: PROFILE.to_owned(),
            file: "<builtin>".to_owned(),
            name: "__va_list_tag".to_owned(),
            def_digest: "sha256:valist".to_owned(),
        },
        fields: Vec::new(),
        size: 24,
        align: 8,
        has_flex_array: false,
        flex_member: None,
    });
    let va_ptr = table.intern(TypeKind::Pointer {
        target: va_tag,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: false,
    });
    let va_arr = table.intern(TypeKind::Array {
        elem: va_tag,
        len: 1,
    });
    let va_arr_ptr = table.intern(TypeKind::Pointer {
        target: va_arr,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: false,
    });
    (
        table,
        Tys {
            i32,
            i64,
            f64,
            ptr,
            agg,
            va_ptr,
            va_arr_ptr,
        },
    )
}

fn wrap(table: TypeTable, functions: Vec<FunctionIrV2>) -> ProgramIrV2 {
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
        extern_imports: Vec::new(),
        lazy_functions: Default::default(),
        exports: Default::default(),
    }
}

/// `long probe(long a) { <insts>; }` — the function whose body runs the
/// va_list instructions; it takes one named parameter so `VaStart { last_param: 0 }`
/// is in bounds.
fn probe(insts: Vec<Value>, t: &Tys) -> FunctionIrV2 {
    let insts: Vec<InstructionV2> = insts.into_iter().map(decode).collect();
    FunctionIrV2 {
        name: "probe".to_owned(),
        params: vec![t.i64],
        results: Vec::new(),
        entry: 0,
        blocks: body(insts, 0),
    }
}

/// `int main(void) { probe(1); return 0; }` — verify takes `functions[0]` for
/// the entry and `c11-native/0.5` wants an i32 entry.
fn main_calling_probe(t: &Tys) -> FunctionIrV2 {
    let insts = vec![
        decode(const_int(t.i64, 1)),
        InstructionV2::CallDirect { function: 1 },
        InstructionV2::ConstInt { ty: t.i32, bits: 0 },
    ];
    FunctionIrV2 {
        name: "main".to_owned(),
        params: Vec::new(),
        results: vec![t.i32],
        entry: 0,
        blocks: body(insts, 1),
    }
}

fn code_of(p: ProgramIrV2) -> String {
    match verify_ir_v2(p, PROFILE) {
        Ok(_) => panic!("verify must reject this program"),
        Err(err) => err.code,
    }
}

/// Every new instruction keeps its wire shape through a round trip.
#[test]
fn va_instruction_round_trip() {
    let (_table, t) = tys();
    for j in [
        mark_variadic(),
        va_start(t.va_ptr, 0),
        va_end(t.va_ptr),
        va_copy(t.va_ptr),
        va_arg(t.va_ptr, t.f64),
    ] {
        let back = serde_json::to_value(decode(j.clone())).expect("serializes");
        assert_eq!(
            back, j,
            "the wire shape of a va_list instruction is its serde tag"
        );
    }
}

/// A variadic definition that uses all four va_list builtins verifies: the
/// pointer operands pop, `VaArg` pushes its scalar result type, and the
/// `MarkVariadic` marker has no stack effect at all.
#[test]
fn verify_accepts_the_va_builtins_and_the_variadic_marker() {
    let (table, t) = tys();
    let p = probe(
        vec![
            mark_variadic(),
            const_null(t.va_ptr),
            va_start(t.va_ptr, 0),
            const_null(t.va_ptr),
            va_end(t.va_ptr),
            const_null(t.va_ptr),
            const_null(t.va_ptr),
            va_copy(t.va_ptr),
            const_null(t.ptr),
            const_null(t.va_ptr),
            va_arg(t.va_ptr, t.i64),
            store_ptr(t.ptr),
        ],
        &t,
    );
    let ok = wrap(table.clone(), vec![main_calling_probe(&t), p.clone()]);
    if let Err(err) = verify_ir_v2(ok, PROFILE) {
        panic!("the va_list builtins must verify: {err:?}");
    }
    // The same body with the array-pointer spelling of the va_list argument
    // (`&ap`, a pointer to the `struct __va_list_tag[1]` storage).
    let (table2, t2) = tys();
    let p2 = probe(
        vec![
            mark_variadic(),
            const_null(t2.va_arr_ptr),
            va_start(t2.va_arr_ptr, 0),
            const_null(t2.ptr),
            const_null(t2.va_arr_ptr),
            va_arg(t2.va_arr_ptr, t2.i64),
            store_ptr(t2.ptr),
        ],
        &t2,
    );
    let ok2 = wrap(table2, vec![main_calling_probe(&t2), p2]);
    if let Err(err) = verify_ir_v2(ok2, PROFILE) {
        panic!("the array-pointer va_list spelling must verify: {err:?}");
    }
}

/// `VaArg` pushes the type it reads, so a second instruction can consume it.
#[test]
fn verify_va_arg_pushes_its_result_type() {
    let (table, t) = tys();
    // VaArg pushes i64; StorePtrAt needs an i64 value behind a valid pointer.
    let good = probe(
        vec![
            const_null(t.ptr),
            const_null(t.va_ptr),
            va_arg(t.va_ptr, t.i64),
            store_ptr(t.ptr),
        ],
        &t,
    );
    let ok = wrap(table, vec![main_calling_probe(&t), good]);
    if let Err(err) = verify_ir_v2(ok, PROFILE) {
        panic!("VaArg result type must feed the next instruction: {err:?}");
    }
}

/// `last_param` indexes the function's fixed parameters.
#[test]
fn verify_rejects_va_start_with_an_out_of_bounds_last_param() {
    let (table, t) = tys();
    let bad = probe(vec![const_null(t.va_ptr), va_start(t.va_ptr, 1)], &t);
    let p = wrap(table, vec![main_calling_probe(&t), bad]);
    assert_eq!(code_of(p), "E-IR-SHAPE");
}

/// The stack operand of every va_list builtin must have the pointer type the
/// instruction names.
#[test]
fn verify_rejects_a_non_pointer_operand() {
    let (table, t) = tys();
    let bad = probe(vec![const_int(t.i64, 0), va_start(t.va_ptr, 0)], &t);
    let p = wrap(table, vec![main_calling_probe(&t), bad]);
    assert_eq!(code_of(p), "E-IR-TYPE");

    let (table, t) = tys();
    let bad = probe(vec![const_int(t.i64, 0), va_end(t.va_ptr)], &t);
    let p = wrap(table, vec![main_calling_probe(&t), bad]);
    assert_eq!(code_of(p), "E-IR-TYPE");
}

/// `VaEnd` pops one pointer; an empty stack is a shape error.
#[test]
fn verify_rejects_va_end_without_an_operand() {
    let (table, t) = tys();
    let bad = probe(vec![va_end(t.va_ptr)], &t);
    let p = wrap(table, vec![main_calling_probe(&t), bad]);
    assert_eq!(code_of(p), "E-IR-SHAPE");
}

/// `VaCopy` pops dst and src; one operand is not enough.
#[test]
fn verify_rejects_va_copy_with_one_operand() {
    let (table, t) = tys();
    let bad = probe(vec![const_null(t.va_ptr), va_copy(t.va_ptr)], &t);
    let p = wrap(table, vec![main_calling_probe(&t), bad]);
    assert_eq!(code_of(p), "E-IR-SHAPE");
}

/// `VaArg` only produces scalar or pointer values (the C frontend rejects an
/// aggregate before lowering; verify is the second gate).
#[test]
fn verify_rejects_va_arg_with_an_aggregate_result_type() {
    let (table, t) = tys();
    let bad = probe(vec![const_null(t.va_ptr), va_arg(t.va_ptr, t.agg)], &t);
    let p = wrap(table, vec![main_calling_probe(&t), bad]);
    assert_eq!(code_of(p), "E-IR-TYPE");
}

/// The VM does not execute a function that consumes a variadic tail: it
/// reports `E-UNSUPPORTED-FEATURE` instead of panicking.
#[test]
fn vm_reports_va_builtins_instead_of_panicking() {
    let (table, t) = tys();
    let p = probe(
        vec![
            mark_variadic(),
            const_null(t.va_ptr),
            va_start(t.va_ptr, 0),
            const_null(t.va_ptr),
            va_end(t.va_ptr),
        ],
        &t,
    );
    let program = wrap(table, vec![main_calling_probe(&t), p]);
    let verified = verify_ir_v2(program, PROFILE).expect("the program verifies");
    let err = execute_v2(&verified, RunLimitsV2::default())
        .expect_err("the VM must refuse a va_list builtin");
    assert_eq!(err.code, "E-UNSUPPORTED-FEATURE");
    assert!(
        err.message.contains("variadic"),
        "the message names the variadic feature: {}",
        err.message
    );
}

/// `MarkVariadic` is metadata only: a function (here the entry) that carries
/// the marker without using any va_list builtin still runs in the VM.
#[test]
fn vm_runs_a_variadic_marker_without_va_builtins() {
    let (table, t) = tys();
    let main = FunctionIrV2 {
        name: "main".to_owned(),
        params: Vec::new(),
        results: vec![t.i32],
        entry: 0,
        blocks: body(
            vec![
                decode(mark_variadic()),
                InstructionV2::ConstInt { ty: t.i32, bits: 0 },
            ],
            1,
        ),
    };
    let program = wrap(table, vec![main]);
    let verified = verify_ir_v2(program, PROFILE).expect("a marked function verifies");
    let out = execute_v2(&verified, RunLimitsV2::default()).expect("the VM runs a marked function");
    assert_eq!(out.len(), 1, "the entry returns its i32 result");
}

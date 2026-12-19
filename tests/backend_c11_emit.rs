//! Phase 2 P2-4 follow-up tests: the `c11-emit` emitter's own contracts through
//! the downstream `CodegenBackend` SPI, with no host toolchain involved.
//! Hand-built LIR goes in and either C text or ONE `E-NATIVE-UNSUPPORTED-INST`
//! diagnostic comes out - never C that quietly means something else, and never
//! C that only the host compiler rejects.

mod common;

use common::native_testkit::C11_BACKEND;
use utiny_backend::registry::BackendRegistry;
use utiny_backend::spi::{CodegenOptions, EmitKind};
use utiny_core::diagnostic::Diagnostic;
use utiny_lir::{LirBlock, LirFunction, LirInst, LirTerminator, LirType, Reg, UnOpKind};

/// A one-block function that returns `ret`.
fn function(
    name: &str,
    params: &[LirType],
    results: &[LirType],
    insts: Vec<LirInst>,
    ret: &[u32],
) -> LirFunction {
    LirFunction {
        name: name.to_owned(),
        params: params.to_vec(),
        results: results.to_vec(),
        entry: 0,
        blocks: vec![LirBlock {
            source: None,
            id: 0,
            insts,
            terminator: LirTerminator::Return(ret.iter().map(|r| Reg(*r)).collect()),
        }],
    }
}

/// A parameterless helper returning the constant 7 once per result.
fn helper(results: &[LirType]) -> LirFunction {
    let n = results.len() as u32;
    let insts = (0..n)
        .map(|dst| LirInst::ConstInt {
            dst: Reg(dst),
            ty: LirType::I32,
            bits: 7,
        })
        .collect();
    function("helper", &[], results, insts, &(0..n).collect::<Vec<_>>())
}

/// A call whose result register, when there is one, is typed `I32`.
fn call(dst: Option<u32>, callee: &str, args: &[u32]) -> LirInst {
    LirInst::Call {
        dst: dst.map(Reg),
        ty: dst.map(|_| LirType::I32),
        callee: callee.to_owned(),
        args: args.iter().map(|r| Reg(*r)).collect(),
        variadic_tail: 0,
    }
}

/// `c11-emit` on hand-built LIR: the C text or the first diagnostic.
fn emit(module: &[LirFunction], safety_checks: bool) -> Result<String, Box<Diagnostic>> {
    let opts = CodegenOptions {
        safety_checks,
        ..CodegenOptions::default()
    };
    BackendRegistry::builtin()
        .get(C11_BACKEND)
        .unwrap()
        .compile_lir(module, EmitKind::C11, &opts)
        .map(|out| out.text)
}

fn assert_line(text: &str, expected: &str) {
    assert!(
        text.lines().any(|l| l.trim() == expected),
        "`{expected}` is not a line of:\n{text}"
    );
}

// P2-4-14: LIR the backend cannot lower faithfully is refused with ONE
// diagnostic before any text is produced. `!` on a float used to be emitted as
// a negation, and a call disagreeing with its callee used to become C that only
// the host compiler rejected.
#[test]
fn test_backend_p2_4_14_refuses_what_it_cannot_lower_before_any_text() {
    const I32: [LirType; 1] = [LirType::I32];
    let seven = |dst: u32| LirInst::ConstInt {
        dst: Reg(dst),
        ty: LirType::I32,
        bits: 7,
    };
    let takes_one = || function("helper", &I32, &I32, vec![seven(1)], &[1]);
    let float_unop = |op: UnOpKind| {
        vec![function(
            "main",
            &[],
            &[],
            vec![
                LirInst::ConstFloat {
                    dst: Reg(0),
                    ty: LirType::F32,
                    bits: u64::from(1.0f32.to_bits()),
                },
                LirInst::UnOp {
                    dst: Reg(1),
                    op,
                    ty: LirType::F32,
                    src: Reg(0),
                    checked: false,
                },
            ],
            &[],
        )]
    };
    let taking_a_result = |callee: LirFunction| {
        vec![
            callee,
            function("main", &[], &I32, vec![call(Some(0), "helper", &[])], &[0]),
        ]
    };
    let refused: [(&str, &str, Vec<LirFunction>); 4] = [
        ("`Not` on a float", "Not", float_unop(UnOpKind::Not)),
        (
            "a result from a void callee",
            "callee",
            taking_a_result(helper(&[])),
        ),
        (
            "no argument for a one-parameter callee",
            "callee",
            taking_a_result(takes_one()),
        ),
        (
            "one scalar result from a two-result callee",
            "callee",
            taking_a_result(helper(&[LirType::I32, LirType::I32])),
        ),
    ];
    for (what, keyword, module) in refused {
        let err = emit(&module, true)
            .err()
            .unwrap_or_else(|| panic!("{what} must be refused, not emitted"));
        assert_eq!(err.code, "E-NATIVE-UNSUPPORTED-INST", "{what}: {err:?}");
        assert!(err.message.contains(keyword), "{what}: {err:?}");
    }

    // What stays lowerable: float `Neg`, a used or discarded single result, and
    // a two-result function called for its effects alone.
    let lowers = |module: Vec<LirFunction>| emit(&module, true).expect("lowerable LIR");
    assert_line(
        &lowers(float_unop(UnOpKind::Neg)),
        "v1 = utiny_canon_f32(-v0);",
    );
    assert_line(
        &lowers(vec![
            takes_one(),
            function(
                "main",
                &[],
                &I32,
                vec![seven(0), call(Some(1), "helper", &[0])],
                &[1],
            ),
        ]),
        "v1 = (int32_t)utiny_fn0(v0);",
    );
    assert_line(
        &lowers(vec![
            takes_one(),
            function(
                "main",
                &[],
                &[],
                vec![seven(0), call(None, "helper", &[0])],
                &[],
            ),
        ]),
        "utiny_fn0(v0);",
    );
    assert_line(
        &lowers(vec![
            helper(&[LirType::I32, LirType::I32]),
            function("main", &[], &[], vec![call(None, "helper", &[])], &[]),
        ]),
        "utiny_fn0();",
    );
}

// P2-4-15: an alloca whose count a pass folded to a non-positive constant is
// classified one way everywhere - declaration, prelude and instruction. At -O2
// SCCP folds `trap-vla-zero` to exactly this shape, and the declarations asked
// for the dynamic-alloca helper that the pre-scan had not emitted.
#[test]
fn test_backend_p2_4_15_folded_non_positive_alloca_is_classified_once() {
    let module = |count: LirInst| {
        vec![function(
            "main",
            &[],
            &[LirType::I32],
            vec![
                count,
                LirInst::Alloca {
                    dst: Reg(1),
                    size: 4,
                    count: Reg(0),
                },
                LirInst::ConstInt {
                    dst: Reg(2),
                    ty: LirType::I32,
                    bits: 5,
                },
            ],
            &[2],
        )]
    };
    let constant = |bits: u64| LirInst::ConstInt {
        dst: Reg(0),
        ty: LirType::I32,
        bits,
    };
    // 0 and -1: the VM faults when the instruction runs.
    for count in [0u64, u64::MAX] {
        let guarded = emit(&module(constant(count)), true).expect("safety on lowers");
        assert_line(
            &guarded,
            "utiny_trap(\"index out of bounds\", \"E-VM-ARRAY-BOUNDS\");",
        );
        assert!(!guarded.contains("utiny_dyn"), "{guarded}");
        let unguarded = emit(&module(constant(count)), false).expect("safety off lowers");
        assert_line(&unguarded, "_Alignas(16) uint8_t utiny_s1[4];");
        assert_line(&unguarded, "memset(utiny_s1, 0, (size_t)4);");
        assert!(!unguarded.contains("utiny_dyn"), "{unguarded}");
    }
    // A positive constant count is a plain array.
    let fixed = emit(&module(constant(3)), true).expect("positive constant count");
    assert_line(&fixed, "_Alignas(16) uint8_t utiny_s1[12];");
    assert!(
        !fixed.contains("utiny_trap") && !fixed.contains("utiny_dyn"),
        "{fixed}"
    );
    // A runtime count is a tracked heap block.
    let dynamic = emit(&module(call(Some(0), "get_count", &[])), true).expect("runtime count");
    assert_line(
        &dynamic,
        "v1 = utiny_dyn_alloca((int64_t)v0, 4ULL, &utiny_dyn);",
    );
    assert_eq!(
        dynamic.matches("static void *utiny_dyn_alloca(").count(),
        1,
        "the helper the body calls is defined exactly once:\n{dynamic}"
    );
}

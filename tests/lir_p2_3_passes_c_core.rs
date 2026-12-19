//! Phase 2 P2-3 red tests (2/2): the passes on real lowered C (mem2reg, SCCP,
//! inlining, escape analysis, cross-module DCE) and the ADR-018 pillar-2
//! differential: optimized LIR must mean exactly what the VM says - for every
//! pass on its own and for the whole pipeline at -O1 and -O2.

mod common;

use std::slice::from_ref;

use common::lir_corpus::{RETURNING, TRAPPING};
use common::lir_interp::LirInterp;
use common::lir_testkit::{
    TempProject, assert_matches_vm, build_c11, count_calls, function_named, lir_exit_and_stdout,
    lower_all, run_pass, trap_codes, verify_all, vm_exit_and_stdout,
};
use utiny_core::numerics::eval_int_to_f32;
use utiny_lir::passes::{
    CrossModuleDce, Dce, EscapeAnalysis, Gvn, Inline, Licm, LirPass, Mem2Reg, PassManager, Sccp,
    optimize,
};
use utiny_lir::{CastKind, LirBlock, LirFunction, LirInst, LirTerminator, LirType, Reg};

const SCALAR_SRC: &str = "int sum_to(int limit) { int sum = 0; int i = 0; while (i < limit) { sum = sum + i; i = i + 1; } return sum; }\nint main(void) { return sum_to(6); }\n";

const ESCAPE_SRC: &str = "#include <stdlib.h>\nint *make(void) { int *p = (int *)malloc(4); p[0] = 3; return p; }\nint main(void) {\n    int *p = (int *)malloc(16);\n    p[0] = 7;\n    p[1] = p[0] + 1;\n    int r = p[1];\n    free(p);\n    int *q = make();\n    r = r + q[0];\n    free(q);\n    return r;\n}\n";

fn is_stack_traffic(i: &LirInst) -> bool {
    matches!(
        i,
        LirInst::Alloca { .. } | LirInst::Load { .. } | LirInst::Store { .. }
    )
}

/// Calls to the allocator (direct or through the stdlib wrapper).
fn heap_calls(f: &LirFunction) -> usize {
    ["malloc", "__m1_malloc", "free", "__m1_free"]
        .iter()
        .map(|callee| count_calls(from_ref(f), callee))
        .sum()
}

// P2-3-04: mem2reg on real lowered C removes every stack slot of the scalar
// functions, puts phis at the merges, and keeps the VM meaning.
#[test]
fn test_lir_p2_3_04_mem2reg_promotes_lowered_scalar_slots() {
    let p = TempProject::new("p23-04");
    let outcome = build_c11(&p, SCALAR_SRC);
    let mut funcs = lower_all(&outcome);
    assert!(
        function_named(&funcs, "sum_to")
            .blocks
            .iter()
            .any(|b| b.insts.iter().any(is_stack_traffic)),
        "freshly lowered code spills locals to stack slots"
    );
    assert!(run_pass(&mut funcs, Mem2Reg::new()));
    for name in ["sum_to", "main"] {
        let f = function_named(&funcs, name);
        assert!(
            !f.blocks
                .iter()
                .any(|b| b.insts.iter().any(is_stack_traffic)),
            "{name} keeps no stack traffic: {f:#?}"
        );
    }
    assert!(
        function_named(&funcs, "sum_to")
            .blocks
            .iter()
            .any(|b| b.insts.iter().any(|i| matches!(i, LirInst::Phi { .. }))),
        "the loop variable and the accumulator become phis"
    );
    assert_matches_vm(&outcome, &funcs, "mem2reg");
    assert_eq!(lir_exit_and_stdout(&funcs).0, 15);
}

// P2-3-05: SCCP folds constant arithmetic and comparisons, turns a branch on a
// constant into a jump and drops the block that can no longer be reached.
#[test]
fn test_lir_p2_3_05_sccp_folds_constants_and_removes_dead_branches() {
    let p = TempProject::new("p23-05");
    let outcome = build_c11(
        &p,
        "int main(void) { int a = 3; int b = 4; int c = a * b + 2; if (c > 100) { return 1; } return c; }\n",
    );
    let mut funcs = lower_all(&outcome);
    assert!(run_pass(&mut funcs, Mem2Reg::new()));
    assert!(run_pass(&mut funcs, Sccp::new()));
    let main = function_named(&funcs, "main");
    assert_eq!(main.blocks.len(), 1, "the dead branch is gone: {main:#?}");
    assert!(
        !main.blocks[0].insts.iter().any(|i| matches!(
            i,
            LirInst::BinOp { .. } | LirInst::Cmp { .. } | LirInst::Cast { .. }
        )),
        "no arithmetic or comparison is left: {main:#?}"
    );
    assert!(matches!(
        main.blocks[0].terminator,
        LirTerminator::Return(_)
    ));
    assert_matches_vm(&outcome, &funcs, "sccp");
    assert_eq!(lir_exit_and_stdout(&funcs).0, 14);
}

// P2-3-09: inlining removes calls to small non-recursive callees everywhere
// (including inside other callee bodies), leaves recursion alone and keeps the
// VM meaning.
#[test]
fn test_lir_p2_3_09_inline_removes_small_non_recursive_calls() {
    let p = TempProject::new("p23-09");
    let outcome = build_c11(
        &p,
        "static int add(int a, int b) { return a + b; }\nstatic int twice(int x) { return add(x, x); }\nint fact(int n) { if (n < 2) { return 1; } return n * fact(n - 1); }\nint main(void) { return twice(20) + add(1, 2) + fact(4) - 24; }\n",
    );
    let mut funcs = lower_all(&outcome);
    assert_eq!(
        count_calls(&funcs, "__m0_add"),
        2,
        "twice's body and main call add"
    );
    assert!(run_pass(&mut funcs, Inline::new()));
    assert_eq!(
        count_calls(&funcs, "__m0_add"),
        0,
        "add is inlined everywhere"
    );
    assert_eq!(
        count_calls(&funcs, "__m0_twice"),
        0,
        "twice is inlined into main"
    );
    assert_eq!(
        count_calls(&funcs, "__m0_fact"),
        2,
        "recursion is not inlined"
    );
    for name in ["add", "twice", "fact"] {
        function_named(&funcs, name);
    }
    assert_matches_vm(&outcome, &funcs, "inline");
    assert_eq!(lir_exit_and_stdout(&funcs).0, 43);
}

fn call(dst: Option<u32>, ty: Option<LirType>, callee: &str, args: &[u32]) -> LirInst {
    LirInst::Call {
        dst: dst.map(Reg),
        ty,
        callee: callee.to_owned(),
        args: args.iter().map(|r| Reg(*r)).collect(),
        variadic_tail: 0,
    }
}

fn int_fn(name: &str, results: &[LirType], insts: Vec<LirInst>, ret: Vec<u32>) -> LirFunction {
    LirFunction {
        name: name.to_owned(),
        params: Vec::new(),
        results: results.to_vec(),
        entry: 0,
        blocks: vec![LirBlock {
            source: None,
            id: 0,
            insts,
            terminator: LirTerminator::Return(ret.into_iter().map(Reg).collect()),
        }],
    }
}

// P2-3-10: escape analysis turns a heap block that never leaves the function
// into a stack slot and drops the `free` that released it. A block that is
// returned or stored into memory escapes and keeps its `malloc`.
#[test]
fn test_lir_p2_3_10_escape_analysis_turns_captive_heap_into_stack() {
    let captive = int_fn(
        "captive",
        &[LirType::I32],
        vec![
            LirInst::ConstInt {
                dst: Reg(0),
                ty: LirType::U64,
                bits: 16,
            },
            call(Some(1), Some(LirType::Ptr), "__m1_malloc", &[0]),
            LirInst::ConstInt {
                dst: Reg(2),
                ty: LirType::I32,
                bits: 7,
            },
            LirInst::ConstInt {
                dst: Reg(3),
                ty: LirType::I32,
                bits: 0,
            },
            LirInst::Gep {
                dst: Reg(4),
                base: Reg(1),
                index: Reg(3),
                scale: 4,
            },
            LirInst::Store {
                ty: LirType::I32,
                addr: Reg(4),
                src: Reg(2),
            },
            LirInst::ConstInt {
                dst: Reg(5),
                ty: LirType::I32,
                bits: 1,
            },
            LirInst::Gep {
                dst: Reg(6),
                base: Reg(1),
                index: Reg(5),
                scale: 4,
            },
            LirInst::Load {
                dst: Reg(7),
                ty: LirType::I32,
                addr: Reg(6),
            },
            call(None, None, "__m1_free", &[1]),
        ],
        vec![7],
    );
    let returned = int_fn(
        "returned",
        &[LirType::Ptr],
        vec![
            LirInst::ConstInt {
                dst: Reg(0),
                ty: LirType::U64,
                bits: 4,
            },
            call(Some(1), Some(LirType::Ptr), "__m1_malloc", &[0]),
        ],
        vec![1],
    );
    let stored = int_fn(
        "stored",
        &[],
        vec![
            LirInst::ConstInt {
                dst: Reg(0),
                ty: LirType::U64,
                bits: 16,
            },
            call(Some(1), Some(LirType::Ptr), "__m1_malloc", &[0]),
            LirInst::ConstInt {
                dst: Reg(2),
                ty: LirType::I64,
                bits: 1,
            },
            LirInst::Alloca {
                dst: Reg(3),
                size: 8,
                count: Reg(2),
            },
            LirInst::Store {
                ty: LirType::Ptr,
                addr: Reg(3),
                src: Reg(1),
            },
        ],
        vec![],
    );
    let mut module = vec![captive, returned.clone(), stored.clone()];
    verify_all(&module);
    assert!(run_pass(&mut module, EscapeAnalysis::new()));
    let f = &module[0];
    assert!(
        f.blocks
            .iter()
            .all(|b| b.insts.iter().all(|i| !matches!(i, LirInst::Call { .. }))),
        "no allocator call is left in the captive function: {f:#?}"
    );
    assert!(
        f.blocks.iter().any(|b| b
            .insts
            .iter()
            .any(|i| matches!(i, LirInst::Alloca { size: 16, .. }))),
        "the captive block becomes a 16-byte stack slot"
    );
    assert_eq!(
        module[1], returned,
        "a block whose address is returned stays on the heap"
    );
    assert_eq!(
        module[2], stored,
        "a block stored into memory stays on the heap"
    );
    let out = LirInterp::new(&module)
        .run("captive", Vec::new())
        .expect("the converted function runs");
    assert_eq!(
        out.values[0].bits, 0,
        "VM memory is zero-filled, so the unwritten element reads 0"
    );
}

// P2-3-11: cross-module DCE keeps `main` and everything it can reach.
#[test]
fn test_lir_p2_3_11_cross_module_dce_keeps_the_reachable_closure() {
    let p = TempProject::new("p23-11");
    let outcome = build_c11(
        &p,
        "int used(int x) { return x + 1; }\nint unused(int x) { return x * 2; }\nint main(void) { return used(4); }\n",
    );
    let mut funcs = lower_all(&outcome);
    assert!(funcs.iter().any(|f| f.name == "__m0_unused"));
    assert!(run_pass(&mut funcs, CrossModuleDce::new()));
    let mut names: Vec<_> = funcs.iter().map(|f| f.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["__m0_used", "main"]);
    assert_matches_vm(&outcome, &funcs, "cross-module-dce");

    // Without `main` nothing is provably unreachable from outside.
    let mut library = vec![
        function_named(&funcs, "used").clone(),
        LirFunction {
            name: "helper".to_owned(),
            ..function_named(&funcs, "used").clone()
        },
    ];
    let before = library.clone();
    assert!(!run_pass(&mut library, CrossModuleDce::new()));
    assert_eq!(library, before);
}

fn each_pass() -> Vec<(&'static str, Box<dyn LirPass>)> {
    vec![
        ("inline", Box::new(Inline::new())),
        ("mem2reg", Box::new(Mem2Reg::new())),
        ("sccp", Box::new(Sccp::new())),
        ("dce", Box::new(Dce::new())),
        ("gvn", Box::new(Gvn::new())),
        ("licm", Box::new(Licm::new())),
        ("escape", Box::new(EscapeAnalysis::new())),
        ("cross-module-dce", Box::new(CrossModuleDce::new())),
    ]
}

// P2-3-12: ADR-018 pillar 2 - every pass on its own and the whole pipeline at
// -O1 and -O2 keep the VM meaning for the whole corpus, normal exits and
// runtime faults alike.
#[test]
fn test_lir_p2_3_12_every_pass_and_pipeline_keep_the_vm_meaning() {
    for (tag, src, vm_exit) in RETURNING {
        let p = TempProject::new(tag);
        let outcome = build_c11(&p, src);
        let (exit, _) = vm_exit_and_stdout(&outcome);
        assert_eq!(exit, *vm_exit, "VM oracle exit status for {tag}");
        let base = lower_all(&outcome);
        for (name, mut pass) in each_pass() {
            let mut funcs = base.clone();
            utiny_lir::passes::run_pass_checked(pass.as_mut(), &mut funcs)
                .unwrap_or_else(|e| panic!("{tag}: pass {name} must keep SSA: {e:?}"));
            verify_all(&funcs);
            assert_matches_vm(&outcome, &funcs, &format!("{tag} after {name}"));
        }
        check_pipeline(&outcome, &base, tag);
    }
    for (tag, src, code) in TRAPPING {
        let p = TempProject::new(tag);
        let outcome = build_c11(&p, src);
        let base = lower_all(&outcome);
        let has_guard = |funcs: &[LirFunction]| {
            funcs
                .iter()
                .any(|f| trap_codes(f).iter().any(|c| c == code))
        };
        let guarded_before = has_guard(&base);
        check_pipeline(&outcome, &base, tag);
        for level in [1u8, 2] {
            let mut funcs = base.to_vec();
            optimize(&mut funcs, level, true).expect("the pipeline keeps SSA");
            assert_eq!(
                has_guard(&funcs),
                guarded_before,
                "{tag} at -O{level}: an explicit {code} guard must survive optimization"
            );
        }
    }
}

fn check_pipeline(outcome: &utiny_compiler::BuildOutcome, base: &[LirFunction], tag: &str) {
    for level in [1u8, 2] {
        let mut funcs = base.to_vec();
        let reports = optimize(&mut funcs, level, true).expect("the pipeline keeps SSA");
        assert_eq!(
            reports.len(),
            9,
            "-O{level} runs the standard pipeline for {tag}"
        );
        verify_all(&funcs);
        assert_matches_vm(outcome, &funcs, &format!("{tag} at -O{level}"));
    }
}

// P2-3-14: with safety checks off the pipeline strips the explicit guard
// branches before any pass runs; with them on the guards survive.
#[test]
fn test_lir_p2_3_14_safety_off_strips_explicit_guards() {
    let p = TempProject::new("p23-14");
    let outcome = build_c11(
        &p,
        "int main(void) { int a[2]; int i = 5; if (i < 2) { return a[i]; } return 0; }\n",
    );
    let mut funcs = lower_all(&outcome);
    let guard = |funcs: &[LirFunction]| {
        trap_codes(function_named(funcs, "main"))
            .iter()
            .any(|c| c == "E-VM-ARRAY-BOUNDS")
    };
    assert!(
        guard(&funcs),
        "freshly lowered code carries the bounds guard"
    );
    PassManager::new()
        .run(&mut funcs)
        .expect("no pass, nothing to break");
    assert!(guard(&funcs), "safety on keeps the bounds guard");
    PassManager::new()
        .with_safety_checks(false)
        .run(&mut funcs)
        .expect("stripping guards keeps SSA");
    assert!(!guard(&funcs), "safety off removes the bounds guard");
    verify_all(&funcs);
    assert_matches_vm(&outcome, &funcs, "safety off");
}

// P2-3-15 (integration with mem2reg): on lowered C the pointer variable lives
// in a stack slot until mem2reg promotes it; then escape analysis converts the
// captive block and leaves the returned one on the heap.
#[test]
fn test_lir_p2_3_15_escape_analysis_on_lowered_c_after_mem2reg() {
    let p = TempProject::new("p23-15");
    let outcome = build_c11(&p, ESCAPE_SRC);
    let mut funcs = lower_all(&outcome);
    assert_eq!(
        heap_calls(function_named(&funcs, "main")),
        3,
        "malloc + two frees"
    );
    assert!(run_pass(&mut funcs, Mem2Reg::new()));
    assert!(run_pass(&mut funcs, EscapeAnalysis::new()));
    let main = function_named(&funcs, "main");
    assert_eq!(heap_calls(main), 1, "only free(q) is left: {main:#?}");
    assert!(
        main.blocks.iter().any(|b| b
            .insts
            .iter()
            .any(|i| matches!(i, LirInst::Alloca { size: 16, .. }))),
        "the captive 16-byte block becomes a stack slot"
    );
    assert_eq!(
        heap_calls(function_named(&funcs, "make")),
        1,
        "a returned block stays on the heap"
    );
    assert_matches_vm(&outcome, &funcs, "escape on lowered C");
    assert_eq!(lir_exit_and_stdout(&funcs).0, 11);
}

// P2-3-16: SCCP folds an int -> f32 cast of a constant to exactly the VM's
// bits (`numerics::eval_int_to_f32`: one rounding). Rounding through f64 first
// gave a different constant for integers above 2^53 - a miscompile at -O2 for
// every LIR consumer that the pillar-2 check could not see while the test
// interpreter was wrong the same way (P2-2b-12).
#[test]
fn test_lir_p2_3_16_sccp_folds_int_to_f32_with_one_rounding() {
    const MIDPOINT_MINUS_ONE: u64 = 4611685880988434431;
    const LOWER_NEIGHBOUR: u64 = 4611685743549480960;
    let p = TempProject::new("p23-16");
    let outcome = build_c11(
        &p,
        "int main(void) {\n    long long x = 4611685880988434431LL;\n    float f = (float)x;\n    return f == (float)4611685743549480960LL;\n}\n",
    );
    let (vm_exit, _) = vm_exit_and_stdout(&outcome);
    assert_eq!(vm_exit, 1, "the VM rounds int -> f32 once");

    let mut funcs = lower_all(&outcome);
    assert!(run_pass(&mut funcs, Mem2Reg::new()));
    assert!(run_pass(&mut funcs, Sccp::new()));
    let main = function_named(&funcs, "main");
    assert!(
        main.blocks.iter().all(|b| b.insts.iter().all(|i| !matches!(
            i,
            LirInst::Cast {
                kind: CastKind::IntToFloat,
                ..
            }
        ))),
        "SCCP folds every constant int -> f32 cast: {main:#?}"
    );
    let mut folded: Vec<u64> = main
        .blocks
        .iter()
        .flat_map(|b| &b.insts)
        .filter_map(|i| match i {
            LirInst::ConstFloat {
                ty: LirType::F32,
                bits,
                ..
            } => Some(*bits),
            _ => None,
        })
        .collect();
    let once = u64::from(eval_int_to_f32(64, true, MIDPOINT_MINUS_ONE));
    assert_eq!(once, 0x5e7f_ffff, "(2^24 - 1) * 2^38");
    assert_ne!(
        once, 0x5e80_0000,
        "which is not 2^62, the double-rounded answer"
    );
    folded.sort_unstable();
    let mut expected = [once, u64::from(eval_int_to_f32(64, true, LOWER_NEIGHBOUR))];
    expected.sort_unstable();
    assert_eq!(folded, expected, "the folded constants are the VM's");
    assert_matches_vm(&outcome, &funcs, "sccp int -> f32");
    check_pipeline(&outcome, &lower_all(&outcome), "int -> f32");
}

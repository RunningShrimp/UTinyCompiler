//! Phase 2 P2-3 red tests (1/2): the middle-end `PassManager` and the
//! per-function passes on hand-built SSA LIR - mem2reg, DCE, GVN and LICM.
//!
//! Strict TDD (AGENTS.md R2): this suite must FAIL before P2-3 exists and
//! PASS after. ADR-018 pillar 2 invariant: `verify_lir_ssa` holds before and
//! after every pass, and a pass that breaks it is reported as
//! `E-LIR-PASS-VERIFY`.

mod common;

use common::lir_interp::{LirInterp, Val};
use common::lir_testkit::{
    TempProject, build_c11, def_block, defs_in, lower_all, reachable_from, run_pass,
    terminator_targets, verify_all,
};
use utiny_core::diagnostic::DiagnosticResult;
use utiny_lir::passes::{Dce, Gvn, Licm, LirPass, Mem2Reg, OptLevel, PassManager, Sccp};
use utiny_lir::{
    BinOpKind, CastKind, CmpOpKind, LirBlock, LirFunction, LirInst, LirTerminator, LirType, Reg,
    verify_lir_ssa,
};

const SCALAR_SRC: &str = "int sum_to(int limit) { int sum = 0; int i = 0; while (i < limit) { sum = sum + i; i = i + 1; } return sum; }\nint main(void) { return sum_to(6); }\n";

fn bb(id: usize, insts: Vec<LirInst>, terminator: LirTerminator) -> LirBlock {
    LirBlock {
        id,
        insts,
        terminator,
        source: None,
    }
}

fn cint(dst: u32, ty: LirType, bits: u64) -> LirInst {
    LirInst::ConstInt {
        dst: Reg(dst),
        ty,
        bits,
    }
}

fn cfloat(dst: u32, ty: LirType, bits: u64) -> LirInst {
    LirInst::ConstFloat {
        dst: Reg(dst),
        ty,
        bits,
    }
}

fn bin(dst: u32, op: BinOpKind, ty: LirType, lhs: u32, rhs: u32, checked: bool) -> LirInst {
    LirInst::BinOp {
        dst: Reg(dst),
        op,
        ty,
        lhs: Reg(lhs),
        rhs: Reg(rhs),
        checked,
    }
}

fn cmp(dst: u32, op: CmpOpKind, ty: LirType, lhs: u32, rhs: u32) -> LirInst {
    LirInst::Cmp {
        dst: Reg(dst),
        op,
        ty,
        lhs: Reg(lhs),
        rhs: Reg(rhs),
    }
}

fn func(
    name: &str,
    params: &[LirType],
    results: &[LirType],
    entry: usize,
    blocks: Vec<LirBlock>,
) -> LirFunction {
    LirFunction {
        name: name.to_owned(),
        params: params.to_vec(),
        results: results.to_vec(),
        entry,
        blocks,
    }
}

fn i32v(bits: u64) -> Val {
    Val {
        ty: LirType::I32,
        bits,
    }
}

fn run_named(module: &[LirFunction], name: &str, args: Vec<Val>) -> Option<u64> {
    LirInterp::new(module)
        .run(name, args)
        .expect("interpreter runs the function")
        .values
        .first()
        .map(|v| v.bits)
}

/// `f(n, a, b)`: `sum = 0; for (i = 0; i < n; i++) sum += a * b; return sum`.
fn licm_src(extra_body: Vec<LirInst>) -> LirFunction {
    func(
        "loop",
        &[LirType::I32, LirType::I32, LirType::I32],
        &[LirType::I32],
        0,
        vec![
            bb(
                0,
                vec![
                    cint(3, LirType::I32, 0),
                    cint(4, LirType::I32, 0),
                    cint(5, LirType::I32, 1),
                ],
                LirTerminator::Jump(1),
            ),
            bb(
                1,
                vec![
                    LirInst::Phi {
                        dst: Reg(6),
                        ty: LirType::I32,
                        incomings: vec![(0, Reg(3)), (3, Reg(12))],
                    },
                    LirInst::Phi {
                        dst: Reg(7),
                        ty: LirType::I32,
                        incomings: vec![(0, Reg(4)), (3, Reg(13))],
                    },
                    cmp(8, CmpOpKind::Lt, LirType::I32, 6, 0),
                ],
                LirTerminator::Branch {
                    cond: Reg(8),
                    if_true: 2,
                    if_false: 4,
                },
            ),
            bb(
                2,
                [
                    vec![bin(9, BinOpKind::Mul, LirType::I32, 1, 2, false)],
                    extra_body,
                    vec![bin(13, BinOpKind::Add, LirType::I32, 7, 9, false)],
                ]
                .into_iter()
                .flatten()
                .collect(),
                LirTerminator::Jump(3),
            ),
            bb(
                3,
                vec![bin(12, BinOpKind::Add, LirType::I32, 6, 5, false)],
                LirTerminator::Jump(1),
            ),
            bb(4, Vec::new(), LirTerminator::Return(vec![Reg(7)])),
        ],
    )
}

// P2-3-01: the standard pipeline is exactly the eight ADR-018 passes in a
// fixed order (DCE runs twice: after SCCP and after escape analysis).
#[test]
fn test_lir_p2_3_01_standard_pipeline_is_the_eight_adr018_passes() {
    let names = PassManager::standard().pass_names();
    assert_eq!(
        names,
        [
            "inline",
            "mem2reg",
            "sccp",
            "dce",
            "gvn",
            "licm",
            "escape",
            "dce",
            "cross-module-dce",
        ]
    );
    let p = TempProject::new("p23-01");
    let outcome = build_c11(&p, SCALAR_SRC);
    let mut funcs = lower_all(&outcome);
    let reports = PassManager::standard()
        .run(&mut funcs)
        .expect("the standard pipeline must keep every function valid SSA");
    assert_eq!(reports.len(), names.len());
    assert_eq!(reports.iter().map(|r| r.name).collect::<Vec<_>>(), names);
    assert!(
        reports.iter().any(|r| r.changed),
        "at least one pass must change freshly lowered code: {reports:?}"
    );
    assert!(
        reports
            .iter()
            .all(|r| r.instructions_before > 0 && r.instructions_after > 0),
        "every report carries instruction counts: {reports:?}"
    );
    verify_all(&funcs);
}

// P2-3-02: -O0 runs no pass at all and leaves the lowered module untouched.
#[test]
fn test_lir_p2_3_02_o0_leaves_the_module_untouched() {
    assert!(
        PassManager::with_opt_level(OptLevel::NoOptimization)
            .pass_names()
            .is_empty()
    );
    assert_eq!(
        PassManager::with_opt_level(OptLevel::Standard)
            .pass_names()
            .len(),
        9
    );
    assert_eq!(OptLevel::from_level(0), OptLevel::NoOptimization);
    assert_eq!(OptLevel::from_level(1), OptLevel::Standard);
    assert_eq!(OptLevel::from_level(2), OptLevel::Standard);

    let p = TempProject::new("p23-02");
    let outcome = build_c11(&p, SCALAR_SRC);
    let mut funcs = lower_all(&outcome);
    let before = funcs.clone();
    let reports = utiny_lir::passes::optimize(&mut funcs, 0, true).expect("O0 runs no pass");
    assert!(
        reports.is_empty(),
        "O0 must not run any pass, got {reports:?}"
    );
    assert_eq!(funcs, before, "O0 must leave the lowered module identical");
}

// P2-3-03: mem2reg turns alloca/store/load chains into SSA values and seeds a
// path that never stores with the zero a fresh VM stack slot contains.
#[test]
fn test_lir_p2_3_03_mem2reg_promotes_slots_and_seeds_unstored_paths_with_zero() {
    let mut module = vec![func(
        "partial",
        &[LirType::Bool],
        &[LirType::I32],
        0,
        vec![
            bb(
                0,
                vec![
                    cint(1, LirType::I64, 1),
                    LirInst::Alloca {
                        dst: Reg(2),
                        size: 4,
                        count: Reg(1),
                    },
                ],
                LirTerminator::Branch {
                    cond: Reg(0),
                    if_true: 1,
                    if_false: 2,
                },
            ),
            bb(
                1,
                vec![
                    cint(3, LirType::I32, 7),
                    LirInst::Store {
                        ty: LirType::I32,
                        addr: Reg(2),
                        src: Reg(3),
                    },
                ],
                LirTerminator::Jump(2),
            ),
            bb(
                2,
                vec![LirInst::Load {
                    dst: Reg(4),
                    ty: LirType::I32,
                    addr: Reg(2),
                }],
                LirTerminator::Return(vec![Reg(4)]),
            ),
        ],
    )];
    assert!(
        run_pass(&mut module, Mem2Reg::new()),
        "mem2reg must promote the slot"
    );
    let f = &module[0];
    assert!(
        !f.blocks
            .iter()
            .any(|b| b.insts.iter().any(|i| matches!(i, LirInst::Alloca { .. }))),
        "the scalar slot must be gone"
    );
    assert_eq!(defs_in(f, 1), [3], "the store becomes a plain value");
    let phi = f
        .blocks
        .iter()
        .find(|b| b.id == 2)
        .and_then(|b| b.insts.first())
        .expect("the merge point defines the loaded value");
    let LirInst::Phi { dst, ty, incomings } = phi else {
        panic!("the loaded value must be a phi, got {phi:?}");
    };
    assert_eq!(*dst, Reg(4));
    assert_eq!(*ty, LirType::I32);
    assert_eq!(
        incomings.len(),
        2,
        "one incoming per predecessor: {incomings:?}"
    );
    let (seed_block, seed) = incomings
        .iter()
        .find(|(pred, _)| *pred == 0)
        .copied()
        .expect("the never-stored path has its own incoming");
    assert_eq!(def_block(f, seed.0), Some(seed_block));
    assert_eq!(
        run_named(
            &module,
            "partial",
            vec![Val {
                ty: LirType::Bool,
                bits: 0
            }]
        ),
        Some(0)
    );
    assert_eq!(
        run_named(
            &module,
            "partial",
            vec![Val {
                ty: LirType::Bool,
                bits: 1
            }]
        ),
        Some(7)
    );
}

// P2-3-06: DCE removes dead pure code but keeps dead code that can trap.
#[test]
fn test_lir_p2_3_06_dce_removes_dead_pure_code_but_keeps_trap_capable_code() {
    let mut module = vec![func(
        "dce",
        &[LirType::I32, LirType::I32],
        &[LirType::I32],
        0,
        vec![bb(
            0,
            vec![
                cint(2, LirType::I32, 7),
                bin(3, BinOpKind::Add, LirType::I32, 0, 2, false),
                // Dead and cannot trap: removed.
                bin(4, BinOpKind::Mul, LirType::I32, 3, 3, false),
                // Dead but may trap: kept.
                bin(5, BinOpKind::Add, LirType::I32, 3, 3, true),
                cfloat(6, LirType::F64, 1.5f64.to_bits()),
                LirInst::Cast {
                    dst: Reg(7),
                    kind: CastKind::FloatToInt,
                    from: LirType::F64,
                    to: LirType::I32,
                    src: Reg(6),
                },
                bin(8, BinOpKind::Div, LirType::I32, 3, 3, false),
            ],
            LirTerminator::Return(vec![Reg(3)]),
        )],
    )];
    assert!(run_pass(&mut module, Dce::new()));
    assert_eq!(defs_in(&module[0], 0), [2, 3, 5, 6, 7, 8]);
    assert_eq!(run_named(&module, "dce", vec![i32v(5), i32v(9)]), Some(12));
    // A function that is already minimal is reported as unchanged.
    assert!(!run_pass(&mut module, Dce::new()));
}

// P2-3-07: GVN merges a redundant pure expression with an equivalent one in a
// dominating block, but never across sibling blocks.
#[test]
fn test_lir_p2_3_07_gvn_merges_redundant_expressions() {
    let mut module = vec![func(
        "gvn",
        &[LirType::I32, LirType::I32],
        &[LirType::I32],
        0,
        vec![
            bb(
                0,
                vec![
                    bin(2, BinOpKind::Add, LirType::I32, 0, 1, false),
                    bin(3, BinOpKind::Add, LirType::I32, 0, 1, false),
                    cmp(4, CmpOpKind::Lt, LirType::I32, 0, 1),
                ],
                LirTerminator::Branch {
                    cond: Reg(4),
                    if_true: 1,
                    if_false: 2,
                },
            ),
            bb(
                1,
                vec![
                    bin(5, BinOpKind::Add, LirType::I32, 0, 1, false),
                    bin(6, BinOpKind::Add, LirType::I32, 2, 5, false),
                ],
                LirTerminator::Jump(3),
            ),
            bb(
                2,
                vec![
                    bin(7, BinOpKind::Add, LirType::I32, 0, 1, false),
                    bin(8, BinOpKind::Add, LirType::I32, 2, 7, false),
                ],
                LirTerminator::Jump(3),
            ),
            bb(
                3,
                vec![LirInst::Phi {
                    dst: Reg(9),
                    ty: LirType::I32,
                    incomings: vec![(1, Reg(6)), (2, Reg(8))],
                }],
                LirTerminator::Return(vec![Reg(9)]),
            ),
        ],
    )];
    assert!(run_pass(&mut module, Gvn::new()));
    let f = &module[0];
    assert_eq!(
        defs_in(f, 0),
        [2, 4],
        "a + b is computed once, in the entry"
    );
    assert_eq!(
        defs_in(f, 1),
        [6],
        "the dominating a + b replaces both copies"
    );
    assert_eq!(defs_in(f, 2), [8], "sibling blocks keep their own sums");
    let LirInst::BinOp { lhs, rhs, .. } = f
        .blocks
        .iter()
        .find(|b| b.id == 1)
        .and_then(|b| b.insts.first())
        .unwrap()
    else {
        panic!("the kept sum must be a binop");
    };
    assert_eq!((*lhs, *rhs), (Reg(2), Reg(2)));
    assert_eq!(run_named(&module, "gvn", vec![i32v(3), i32v(4)]), Some(14));
    assert_eq!(run_named(&module, "gvn", vec![i32v(4), i32v(3)]), Some(14));
}

// P2-3-08: LICM hoists a loop-invariant multiplication out of the loop, but
// leaves a loop-invariant division (it may trap) inside the loop body.
#[test]
fn test_lir_p2_3_08_licm_hoists_only_speculatable_invariants() {
    let mut module = vec![licm_src(Vec::new())];
    let loop_blocks = |f: &LirFunction| reachable_from(f, 1);
    assert_eq!(
        loop_blocks(&module[0]),
        [1, 2, 3, 4].into_iter().collect(),
        "from the header one reaches the body, the latch and the exit"
    );
    assert!(run_pass(&mut module, Licm::new()));
    let f = &module[0];
    let mul_block = def_block(f, 9).expect("the multiplication survives");
    assert!(
        !loop_blocks(f).contains(&mul_block),
        "the invariant multiplication must leave the loop (now in block {mul_block})"
    );
    assert_eq!(
        run_named(&module, "loop", vec![i32v(5), i32v(3), i32v(4)]),
        Some(60)
    );
    assert_eq!(
        run_named(&module, "loop", vec![i32v(0), i32v(3), i32v(4)]),
        Some(0)
    );

    let mut trapping = vec![licm_src(vec![bin(
        10,
        BinOpKind::Div,
        LirType::I32,
        1,
        2,
        false,
    )])];
    assert!(run_pass(&mut trapping, Licm::new()));
    assert_eq!(
        def_block(&trapping[0], 10),
        Some(2),
        "a division that may trap must stay in the loop body"
    );
    assert_eq!(
        run_named(&trapping, "loop", vec![i32v(2), i32v(8), i32v(2)]),
        Some(32)
    );
}

fn boolv(v: bool) -> Val {
    Val {
        ty: LirType::Bool,
        bits: u64::from(v),
    }
}

fn phi(dst: u32, incomings: Vec<(usize, u32)>) -> LirInst {
    LirInst::Phi {
        dst: Reg(dst),
        ty: LirType::I32,
        incomings: incomings.into_iter().map(|(p, r)| (p, Reg(r))).collect(),
    }
}

fn block_named(f: &LirFunction, id: usize) -> &LirBlock {
    f.blocks
        .iter()
        .find(|b| b.id == id)
        .unwrap_or_else(|| panic!("function {} has no block {id}", f.name))
}

/// The `(predecessor, register)` incomings of the phi that defines `reg`.
fn phi_incomings(f: &LirFunction, reg: u32) -> Vec<(usize, u32)> {
    for b in &f.blocks {
        for inst in &b.insts {
            if let LirInst::Phi { dst, incomings, .. } = inst {
                if dst.0 == reg {
                    return incomings.iter().map(|(p, r)| (*p, r.0)).collect();
                }
            }
        }
    }
    panic!("function {} has no phi for r{reg}", f.name)
}

/// `two_entries(c, n, a, b)`: `i = c ? 0 : 2; sum = 0; while (i < n) { sum += a * b; i++; } return sum;`
fn two_entries_src() -> LirFunction {
    func(
        "two_entries",
        &[LirType::Bool, LirType::I32, LirType::I32, LirType::I32],
        &[LirType::I32],
        0,
        vec![
            bb(
                0,
                vec![
                    cint(10, LirType::I32, 0),
                    cint(11, LirType::I32, 2),
                    cint(12, LirType::I32, 0),
                    cint(13, LirType::I32, 1),
                ],
                LirTerminator::Branch {
                    cond: Reg(0),
                    if_true: 3,
                    if_false: 4,
                },
            ),
            bb(
                1,
                vec![
                    phi(14, vec![(3, 10), (4, 11), (2, 20)]),
                    phi(15, vec![(3, 12), (4, 12), (2, 21)]),
                    cmp(16, CmpOpKind::Lt, LirType::I32, 14, 1),
                ],
                LirTerminator::Branch {
                    cond: Reg(16),
                    if_true: 2,
                    if_false: 5,
                },
            ),
            bb(
                2,
                vec![
                    bin(17, BinOpKind::Mul, LirType::I32, 2, 3, false),
                    bin(21, BinOpKind::Add, LirType::I32, 15, 17, false),
                    bin(20, BinOpKind::Add, LirType::I32, 14, 13, false),
                ],
                LirTerminator::Jump(1),
            ),
            bb(3, Vec::new(), LirTerminator::Jump(1)),
            bb(4, Vec::new(), LirTerminator::Jump(1)),
            bb(5, Vec::new(), LirTerminator::Return(vec![Reg(15)])),
        ],
    )
}

/// `guarded(c, n, a, b)`: `i = 0; sum = 0; if (c) while (i < n) { sum += a * b; i++; } return sum;`
fn guarded_src() -> LirFunction {
    func(
        "guarded",
        &[LirType::Bool, LirType::I32, LirType::I32, LirType::I32],
        &[LirType::I32],
        0,
        vec![
            bb(
                0,
                vec![
                    cint(10, LirType::I32, 0),
                    cint(11, LirType::I32, 0),
                    cint(12, LirType::I32, 1),
                ],
                LirTerminator::Branch {
                    cond: Reg(0),
                    if_true: 1,
                    if_false: 5,
                },
            ),
            bb(
                1,
                vec![
                    phi(13, vec![(0, 10), (2, 16)]),
                    phi(14, vec![(0, 11), (2, 17)]),
                    cmp(15, CmpOpKind::Lt, LirType::I32, 13, 1),
                ],
                LirTerminator::Branch {
                    cond: Reg(15),
                    if_true: 2,
                    if_false: 5,
                },
            ),
            bb(
                2,
                vec![
                    bin(18, BinOpKind::Mul, LirType::I32, 2, 3, false),
                    bin(17, BinOpKind::Add, LirType::I32, 14, 18, false),
                    bin(16, BinOpKind::Add, LirType::I32, 13, 12, false),
                ],
                LirTerminator::Jump(1),
            ),
            bb(
                5,
                vec![phi(19, vec![(0, 11), (1, 14)])],
                LirTerminator::Return(vec![Reg(19)]),
            ),
        ],
    )
}

/// Runs `two_entries` on the pinned inputs and compares with the pinned
/// results, before and after the pass alike.
fn assert_two_entries(module: &[LirFunction], when: &str) {
    let inputs = [
        (true, 5, 3, 4),
        (false, 5, 3, 4),
        (true, 0, 3, 4),
        (false, 2, 3, 4),
        (false, 3, 3, 4),
    ];
    let expected = [60, 36, 0, 0, 12];
    assert_results(module, "two_entries", &inputs, &expected, when);
}

/// `assert_two_entries` for `guarded`.
fn assert_guarded(module: &[LirFunction], when: &str) {
    let inputs = [(true, 5, 3, 4), (false, 5, 3, 4), (true, 1, 7, 6)];
    let expected = [60, 0, 42];
    assert_results(module, "guarded", &inputs, &expected, when);
}

/// Interprets `name` on every `(c, n, a, b)` input and compares the first
/// result with its pinned value.
fn assert_results(
    module: &[LirFunction],
    name: &str,
    inputs: &[(bool, u64, u64, u64)],
    expected: &[u64],
    when: &str,
) {
    assert_eq!(inputs.len(), expected.len(), "one pinned result per input");
    for (input, want) in inputs.iter().zip(expected) {
        let args = vec![boolv(input.0), i32v(input.1), i32v(input.2), i32v(input.3)];
        assert_eq!(
            run_named(module, name, args),
            Some(*want),
            "{when}, {input:?}"
        );
    }
}

// P2-3-17: no block jumps straight into the header here - two outside
// predecessors reach it - so LICM must build the preheader itself and rewire
// the header phis onto it. The two predecessors disagree on where `i` starts,
// so a fresh phi in the preheader merges them; they agree on `sum`, which
// keeps its register. Lowered C always leaves a direct preheader behind, so
// the shape is built by hand; the test was written after the pass, when the
// coverage report showed this path unexecuted.
#[test]
fn test_lir_p2_3_17_licm_builds_a_preheader_for_a_header_with_two_entries() {
    let before = vec![two_entries_src()];
    verify_all(&before);
    assert_two_entries(&before, "before LICM");

    let mut module = vec![two_entries_src()];
    assert!(run_pass(&mut module, Licm::new()));
    let f = &module[0];
    assert_eq!(f.blocks.len(), 7, "exactly one fresh preheader");
    let preheader = def_block(f, 17).expect("the multiplication survives");
    assert!(
        !reachable_from(f, 1).contains(&preheader),
        "the invariant must leave the loop"
    );
    assert_eq!(
        terminator_targets(&block_named(f, preheader).terminator),
        vec![1]
    );
    for outside in [3, 4] {
        assert_eq!(
            terminator_targets(&block_named(f, outside).terminator),
            vec![preheader],
            "block {outside} now enters the loop through the preheader"
        );
    }
    assert_eq!(
        phi_incomings(f, 14),
        vec![(2, 20), (preheader, 22)],
        "`i` reads the latch and one merged entry value"
    );
    assert_eq!(
        phi_incomings(f, 22),
        vec![(3, 10), (4, 11)],
        "a fresh phi in the preheader merges the two different starts"
    );
    assert_eq!(def_block(f, 22), Some(preheader));
    assert_eq!(
        phi_incomings(f, 15),
        vec![(2, 21), (preheader, 12)],
        "`sum` keeps the register both entries agree on"
    );
    assert_two_entries(&module, "after LICM");
}

// P2-3-18: the only way into the header is the taken side of a branch, so
// again no block jumps straight into the loop. Each header phi has a single
// outside incoming, which keeps its register: no merging phi is needed.
#[test]
fn test_lir_p2_3_18_licm_builds_a_preheader_behind_a_branch() {
    let before = vec![guarded_src()];
    verify_all(&before);
    assert_guarded(&before, "before LICM");

    let mut module = vec![guarded_src()];
    assert!(run_pass(&mut module, Licm::new()));
    let f = &module[0];
    assert_eq!(f.blocks.len(), 5, "exactly one fresh preheader");
    let preheader = def_block(f, 18).expect("the multiplication survives");
    assert_eq!(
        terminator_targets(&block_named(f, 0).terminator),
        vec![preheader, 5],
        "only the edge into the loop is retargeted"
    );
    assert_eq!(
        terminator_targets(&block_named(f, preheader).terminator),
        vec![1]
    );
    assert_eq!(phi_incomings(f, 13), vec![(2, 16), (preheader, 10)]);
    assert_eq!(phi_incomings(f, 14), vec![(2, 17), (preheader, 11)]);
    assert_eq!(
        def_block(f, 10),
        Some(0),
        "no merging phi: the entry register itself is used"
    );
    assert_eq!(
        phi_incomings(f, 19),
        vec![(0, 11), (1, 14)],
        "the exit phi is not touched"
    );
    assert_guarded(&module, "after LICM");
}

// P2-3-13: a pass that breaks SSA is reported as E-LIR-PASS-VERIFY naming the
// pass and the function; the same code reports SSA that was already broken on
// the way in.
struct BreakSsa;

impl LirPass for BreakSsa {
    fn name(&self) -> &'static str {
        "break-ssa"
    }

    fn run(&mut self, module: &mut Vec<LirFunction>) -> DiagnosticResult<bool> {
        if let Some(f) = module.iter_mut().find(|f| f.name == "main") {
            f.blocks[0].insts.push(bin(
                u32::MAX,
                BinOpKind::Add,
                LirType::I32,
                u32::MAX - 1,
                u32::MAX - 1,
                false,
            ));
        }
        Ok(true)
    }
}

#[test]
fn test_lir_p2_3_13_broken_pass_is_reported_as_e_lir_pass_verify() {
    let p = TempProject::new("p23-13");
    let outcome = build_c11(&p, SCALAR_SRC);
    let mut funcs = lower_all(&outcome);

    let mut manager = PassManager::new();
    manager.add(BreakSsa);
    assert_eq!(manager.pass_names(), ["break-ssa"]);
    let err = manager
        .run(&mut funcs)
        .expect_err("a pass that breaks SSA must fail the pipeline");
    assert_eq!(err.code, "E-LIR-PASS-VERIFY");
    assert!(err.message.contains("break-ssa"), "{}", err.message);
    assert!(err.message.contains("main"), "{}", err.message);

    // SSA broken before the first pass is the same diagnostic.
    let mut already_broken = lower_all(&outcome);
    already_broken[0].blocks[0].insts.push(bin(
        u32::MAX,
        BinOpKind::Add,
        LirType::I32,
        u32::MAX - 1,
        u32::MAX - 1,
        false,
    ));
    assert!(verify_lir_ssa(&already_broken[0]).is_err());
    let err = PassManager::new()
        .add(Sccp::new())
        .run(&mut already_broken)
        .expect_err("invalid input must not run through the pipeline");
    assert_eq!(err.code, "E-LIR-PASS-VERIFY");
    assert!(err.message.contains("sccp"), "{}", err.message);

    let rules = utiny_lir::explain_rules();
    assert!(
        rules.iter().any(|r| r.code == "E-LIR-PASS-VERIFY"),
        "utiny --explain must resolve E-LIR-PASS-VERIFY"
    );
}

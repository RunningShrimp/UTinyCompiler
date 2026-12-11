//! Phase 2 P2-1 red tests: `utiny-lir` minimal orthogonal SSA register IR +
//! `verify_lir_ssa` (`ADR-018` Phase 2 pillar 1, `tests/lir_p2_1_ssa_verify.rs`).
//!
//! Strict TDD (AGENTS.md R2): must FAIL before the `utiny-lir` crate exists and
//! PASS after. Covers: SSA single-definition, use-after-def (dominance), phi
//! incoming-block correspondence, type consistency, and a valid program that
//! passes cleanly.

use utiny_lir::{LirBlock, LirFunction, LirInst, LirTerminator, LirType, Reg, verify_lir_ssa};

fn r(n: u32) -> Reg {
    Reg(n)
}

fn i32_ty() -> LirType {
    LirType::I32
}

/// A minimal valid SSA function: entry computes a+b and returns it.
fn valid_add_fn() -> LirFunction {
    LirFunction {
        name: "add".to_owned(),
        params: vec![i32_ty(), i32_ty()],
        results: vec![i32_ty()],
        entry: 0,
        blocks: vec![LirBlock {
            source: None,
            id: 0,
            insts: vec![LirInst::BinOp {
                dst: r(2),
                op: utiny_lir::BinOpKind::Add,
                ty: i32_ty(),
                lhs: r(0),
                rhs: r(1),
                checked: false,
            }],
            terminator: LirTerminator::Return(vec![r(2)]),
        }],
    }
}

// P2-1-01: a well-formed SSA function passes verification.
#[test]
fn test_lir_p2_1_01_valid_ssa_passes() {
    let f = valid_add_fn();
    verify_lir_ssa(&f).expect("valid SSA function must verify");
}

// P2-1-02: a register defined twice violates SSA single-definition.
#[test]
fn test_lir_p2_1_02_double_definition_rejected() {
    let mut f = valid_add_fn();
    f.blocks[0].insts.push(LirInst::BinOp {
        dst: r(2), // r(2) already defined above
        op: utiny_lir::BinOpKind::Sub,
        ty: i32_ty(),
        lhs: r(0),
        rhs: r(1),
        checked: false,
    });
    let err = verify_lir_ssa(&f).expect_err("double definition must be rejected");
    assert_eq!(err.code, "E-LIR-SSA-REDEF");
}

// P2-1-03: using a register before its definition (dominance) is rejected.
#[test]
fn test_lir_p2_1_03_use_before_def_rejected() {
    let mut f = valid_add_fn();
    // Insert a use of r(9) (never defined) before the add.
    f.blocks[0].insts.insert(
        0,
        LirInst::BinOp {
            dst: r(3),
            op: utiny_lir::BinOpKind::Add,
            ty: i32_ty(),
            lhs: r(9), // undefined register
            rhs: r(1),
            checked: false,
        },
    );
    let err = verify_lir_ssa(&f).expect_err("use-before-def must be rejected");
    assert_eq!(err.code, "E-LIR-SSA-UNDEF");
}

// P2-1-04: phi incoming block must match an actual predecessor block.
#[test]
fn test_lir_p2_1_04_phi_incoming_block_correspondence() {
    // entry -> b1 ; entry -> b2 ; b1,b2 -> join (phi at join)
    let f = LirFunction {
        name: "phi".to_owned(),
        params: vec![LirType::Bool],
        results: vec![i32_ty()],
        entry: 0,
        blocks: vec![
            LirBlock {
                source: None,
                id: 0,
                insts: vec![],
                terminator: LirTerminator::Branch {
                    cond: r(0),
                    if_true: 1,
                    if_false: 2,
                },
            },
            LirBlock {
                source: None,
                id: 1,
                insts: vec![LirInst::ConstInt {
                    dst: r(1),
                    ty: i32_ty(),
                    bits: 10,
                }],
                terminator: LirTerminator::Jump(3),
            },
            LirBlock {
                source: None,
                id: 2,
                insts: vec![LirInst::ConstInt {
                    dst: r(2),
                    ty: i32_ty(),
                    bits: 20,
                }],
                terminator: LirTerminator::Jump(3),
            },
            LirBlock {
                source: None,
                id: 3,
                insts: vec![LirInst::Phi {
                    dst: r(3),
                    ty: i32_ty(),
                    // incoming from block 99 (not a real predecessor) — invalid.
                    incomings: vec![(1, r(1)), (99, r(2))],
                }],
                terminator: LirTerminator::Return(vec![r(3)]),
            },
        ],
    };
    let err = verify_lir_ssa(&f).expect_err("phi from non-predecessor must be rejected");
    assert_eq!(err.code, "E-LIR-SSA-PHI-PRED");
}

// P2-1-05: type mismatch between an instruction's declared type and an operand.
#[test]
fn test_lir_p2_1_05_type_mismatch_rejected() {
    let mut f = valid_add_fn();
    f.blocks[0].insts.push(LirInst::BinOp {
        dst: r(3),
        op: utiny_lir::BinOpKind::Add,
        ty: LirType::I64, // declared I64 but operands are I32
        lhs: r(2),
        rhs: r(2),
        checked: false,
    });
    let err = verify_lir_ssa(&f).expect_err("type mismatch must be rejected");
    assert_eq!(err.code, "E-LIR-TYPE");
}

// P2-1-06: a well-formed two-block phi program passes (positive phi case).
#[test]
fn test_lir_p2_1_06_valid_phi_passes() {
    let f = LirFunction {
        name: "phi".to_owned(),
        params: vec![LirType::Bool],
        results: vec![i32_ty()],
        entry: 0,
        blocks: vec![
            LirBlock {
                source: None,
                id: 0,
                insts: vec![],
                terminator: LirTerminator::Branch {
                    cond: r(0),
                    if_true: 1,
                    if_false: 2,
                },
            },
            LirBlock {
                source: None,
                id: 1,
                insts: vec![LirInst::ConstInt {
                    dst: r(1),
                    ty: i32_ty(),
                    bits: 10,
                }],
                terminator: LirTerminator::Jump(3),
            },
            LirBlock {
                source: None,
                id: 2,
                insts: vec![LirInst::ConstInt {
                    dst: r(2),
                    ty: i32_ty(),
                    bits: 20,
                }],
                terminator: LirTerminator::Jump(3),
            },
            LirBlock {
                source: None,
                id: 3,
                insts: vec![LirInst::Phi {
                    dst: r(3),
                    ty: i32_ty(),
                    incomings: vec![(1, r(1)), (2, r(2))],
                }],
                terminator: LirTerminator::Return(vec![r(3)]),
            },
        ],
    };
    verify_lir_ssa(&f).expect("valid phi program must verify");
}

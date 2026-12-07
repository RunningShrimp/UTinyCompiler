//! TDD: IR v1 -> v2 mechanical lifter (P2.2b-1).
//!
//! `c0-safe/0.2` and `go0/0.2` are deliberately not registered yet (task boundary),
//! so structural v2 verification uses the already registered profiles with the same
//! entry policy: `c11/0.2` (I32Return) and `go1/0.2` (UnitReturn).
//!
//! Every test that executes a lifted program first calls `verify_ir_v2`; the v1 side
//! always goes through `verify_ir` before `execute`, because both VMs rely on verified
//! stack/local facts.

use utiny_core::diagnostic::{DiagnosticResult, SourceSpan};
use utiny_core::project::{TARGET, TARGET_VM64_V2};
use utiny_ir::v2::lift_v1::lift_v1_program_to_v2;
use utiny_ir::v2::{
    InstructionV2, IntWidth, OverflowMode, ProgramIrV2, RunLimitsV2, TerminatorV2, TypeKind,
    VmValue, execute_v2, verify_ir_v2,
};
use utiny_ir::{
    BlockIr, CompareOp, FunctionIr, I32Op, Instruction, Overflow, ProgramIr, RunLimits, RunOutcome,
    Terminator, ValueType, execute, verify_ir,
};

const C11_V2: &str = "c11/0.2";
const GO1_V2: &str = "go1/0.2";

fn span() -> SourceSpan {
    SourceSpan {
        file: "tests/lift_v1_v2.c".to_owned(),
        start: 10,
        end: 14,
    }
}

fn block(instructions: Vec<Instruction>, terminator: Terminator) -> BlockIr {
    BlockIr {
        instructions,
        terminator,
    }
}

fn program(return_type: ValueType, blocks: Vec<BlockIr>) -> ProgramIr {
    ProgramIr {
        target: TARGET.to_owned(),
        snapshot_id: "snap-test".to_owned(),
        functions: vec![FunctionIr {
            name: "main".to_owned(),
            params: Vec::new(),
            return_type,
            entry: 0,
            blocks,
        }],
    }
}

fn main_i32(blocks: Vec<BlockIr>) -> ProgramIr {
    program(ValueType::I32, blocks)
}

fn main_unit(blocks: Vec<BlockIr>) -> ProgramIr {
    program(ValueType::Unit, blocks)
}

fn int_value(bits: u64) -> VmValue {
    VmValue::Int {
        width: IntWidth::I32,
        signed: true,
        bits,
    }
}

fn lifted(program: ProgramIr) -> ProgramIrV2 {
    lift_v1_program_to_v2(program).expect("v1 program must lift")
}

fn lift_error(program: ProgramIr) -> String {
    lift_v1_program_to_v2(program)
        .expect_err("lift must reject this program")
        .code
}

fn run_v1(program: ProgramIr) -> DiagnosticResult<RunOutcome> {
    let verified = verify_ir(program).expect("v1 IR must verify");
    execute(&verified, RunLimits::default())
}

fn run_v2(program: ProgramIr, profile: &str) -> DiagnosticResult<Vec<VmValue>> {
    let verified = verify_ir_v2(lifted(program), profile).expect("lifted v2 IR must verify");
    execute_v2(&verified, RunLimitsV2::default())
}

fn add_checked() -> Instruction {
    Instruction::I32Op {
        op: I32Op::Add,
        overflow: Overflow::Checked,
    }
}

fn add_wrapping() -> Instruction {
    Instruction::I32Op {
        op: I32Op::Add,
        overflow: Overflow::Wrapping,
    }
}

#[test]
fn c0_arithmetic_locals_jump_and_branch_match_v1_vm() {
    let make = |compared: i32| {
        main_i32(vec![
            block(
                vec![
                    Instruction::ConstI32(7),
                    Instruction::ConstI32(5),
                    add_checked(),
                    Instruction::ConstI32(2),
                    Instruction::I32Op {
                        op: I32Op::Sub,
                        overflow: Overflow::Checked,
                    },
                    Instruction::Local(0, ValueType::I32),
                    Instruction::StoreLocal(0),
                ],
                Terminator::Jump { target: 1 },
            ),
            block(
                vec![
                    Instruction::LoadLocal(0),
                    Instruction::ConstI32(3),
                    Instruction::I32Op {
                        op: I32Op::Mul,
                        overflow: Overflow::Checked,
                    },
                    Instruction::ConstI32(compared),
                    Instruction::Compare(CompareOp::Eq),
                ],
                Terminator::Branch {
                    if_true: 2,
                    if_false: 3,
                },
            ),
            block(vec![Instruction::ConstI32(100)], Terminator::Return),
            block(vec![Instruction::ConstI32(200)], Terminator::Return),
        ])
    };

    assert_eq!(run_v1(make(30)).unwrap(), RunOutcome::I32(100));
    assert_eq!(run_v2(make(30), C11_V2).unwrap(), vec![int_value(100)]);
    assert_eq!(run_v1(make(31)).unwrap(), RunOutcome::I32(200));
    assert_eq!(run_v2(make(31), C11_V2).unwrap(), vec![int_value(200)]);
}

#[test]
fn c0_checked_overflow_reports_the_same_fault_in_both_vms() {
    let program = main_i32(vec![block(
        vec![
            Instruction::ConstI32(i32::MAX),
            Instruction::ConstI32(1),
            add_checked(),
        ],
        Terminator::Return,
    )]);

    let v1 = run_v1(program.clone()).expect_err("checked overflow must fault");
    let v2 = run_v2(program, C11_V2).expect_err("checked overflow must fault");
    assert_eq!(v1.code, "E-VM-OVERFLOW");
    assert_eq!(v2.code, v1.code);
}

#[test]
fn go0_wrapping_overflow_matches_v1_vm() {
    // i32::MAX + 1 == i32::MIN under wrapping arithmetic. The false branch divides by
    // zero, so both VMs can only succeed when wrapping semantics agree.
    let program = main_unit(vec![
        block(
            vec![
                Instruction::ConstI32(i32::MAX),
                Instruction::ConstI32(1),
                add_wrapping(),
                Instruction::ConstI32(i32::MIN),
                Instruction::Compare(CompareOp::Eq),
            ],
            Terminator::Branch {
                if_true: 1,
                if_false: 2,
            },
        ),
        block(vec![], Terminator::Return),
        block(
            vec![
                Instruction::ConstI32(1),
                Instruction::ConstI32(0),
                Instruction::I32Op {
                    op: I32Op::Div,
                    overflow: Overflow::Wrapping,
                },
                Instruction::Drop,
            ],
            Terminator::Return,
        ),
    ]);

    assert_eq!(run_v1(program.clone()).unwrap(), RunOutcome::Unit);
    let verified = verify_ir_v2(lifted(program.clone()), GO1_V2).unwrap();
    assert!(
        execute_v2(&verified, RunLimitsV2::default())
            .unwrap()
            .is_empty()
    );

    let lifted_program = lifted(program);
    let overflow = lifted_program.functions[0].blocks[0]
        .instructions
        .iter()
        .find_map(|inst| match inst {
            InstructionV2::IntOpAt { overflow, .. } => Some(*overflow),
            _ => None,
        });
    assert_eq!(overflow, Some(OverflowMode::Wrapping));
}

#[test]
fn bool_not_compare_and_branch_match_v1_vm() {
    let program = main_unit(vec![
        block(
            vec![
                Instruction::ConstBool(true),
                Instruction::Not,
                Instruction::ConstBool(false),
                Instruction::Compare(CompareOp::Eq),
            ],
            Terminator::Branch {
                if_true: 1,
                if_false: 2,
            },
        ),
        block(vec![], Terminator::Return),
        block(
            vec![
                Instruction::ConstI32(1),
                Instruction::ConstI32(0),
                Instruction::I32Op {
                    op: I32Op::Div,
                    overflow: Overflow::Wrapping,
                },
                Instruction::Drop,
            ],
            Terminator::Return,
        ),
    ]);

    assert_eq!(run_v1(program.clone()).unwrap(), RunOutcome::Unit);
    let lifted_program = lifted(program);
    let compare_ty = lifted_program.functions[0].blocks[0]
        .instructions
        .iter()
        .find_map(|inst| match inst {
            InstructionV2::CompareAt { ty, .. } => Some(*ty),
            _ => None,
        })
        .expect("Compare must lift to CompareAt");
    assert_eq!(
        lifted_program.type_table.get(compare_ty),
        Some(&TypeKind::Bool)
    );
    let verified = verify_ir_v2(lifted_program, GO1_V2).unwrap();
    assert!(
        execute_v2(&verified, RunLimitsV2::default())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn unit_main_and_empty_function_body_use_empty_results() {
    let program = main_unit(vec![block(vec![], Terminator::Return)]);
    assert_eq!(run_v1(program.clone()).unwrap(), RunOutcome::Unit);

    let lifted_program = lifted(program);
    assert!(lifted_program.functions[0].results.is_empty());
    assert_eq!(lifted_program.functions[0].blocks.len(), 1);
    assert!(
        lifted_program.functions[0].blocks[0]
            .instructions
            .is_empty()
    );
    assert!(matches!(
        lifted_program.functions[0].blocks[0].terminator,
        TerminatorV2::Return { count: 0 }
    ));

    let verified = verify_ir_v2(lifted_program, GO1_V2).unwrap();
    assert!(
        execute_v2(&verified, RunLimitsV2::default())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn call_with_parameter_matches_v1_vm() {
    let mut program = main_i32(vec![block(
        vec![Instruction::ConstI32(41), Instruction::Call { function: 1 }],
        Terminator::Return,
    )]);
    program.functions.push(FunctionIr {
        name: "inc".to_owned(),
        params: vec![ValueType::I32],
        return_type: ValueType::I32,
        entry: 0,
        blocks: vec![block(
            vec![
                Instruction::LoadLocal(0),
                Instruction::ConstI32(1),
                add_checked(),
            ],
            Terminator::Return,
        )],
    });

    assert_eq!(run_v1(program.clone()).unwrap(), RunOutcome::I32(42));
    let lifted_program = lifted(program);
    assert_eq!(
        lifted_program.functions[1].params,
        vec![lifted_program.type_table.i32_id()]
    );
    assert_eq!(
        lifted_program.functions[1].results,
        vec![lifted_program.type_table.i32_id()]
    );
    let verified = verify_ir_v2(lifted_program, C11_V2).unwrap();
    assert_eq!(
        execute_v2(&verified, RunLimitsV2::default()).unwrap(),
        vec![int_value(42)]
    );
}

#[test]
fn lift_maps_every_v1_instruction_and_terminator() {
    // All 11 v1 instruction variants and all 3 terminators appear here. Unit main
    // selects the Go0 wrapping mode so v1 verification accepts the program.
    let mut program = main_unit(vec![
        block(
            vec![
                Instruction::Local(0, ValueType::I32),
                Instruction::ConstI32(7),
                Instruction::StoreLocal(0),
                Instruction::LoadLocal(0),
                Instruction::ConstI32(2),
                add_wrapping(),
                Instruction::ConstI32(4),
                Instruction::I32OpAt {
                    op: I32Op::Sub,
                    overflow: Overflow::Wrapping,
                    source: span(),
                },
                Instruction::Drop,
                Instruction::ConstBool(true),
                Instruction::Not,
                Instruction::ConstBool(false),
                Instruction::Compare(CompareOp::Eq),
            ],
            Terminator::Branch {
                if_true: 1,
                if_false: 2,
            },
        ),
        block(
            vec![
                Instruction::ConstI32(9),
                Instruction::Call { function: 1 },
                Instruction::Drop,
            ],
            Terminator::Jump { target: 3 },
        ),
        block(
            vec![
                Instruction::ConstI32(9),
                Instruction::Call { function: 1 },
                Instruction::Drop,
            ],
            Terminator::Jump { target: 3 },
        ),
        block(vec![], Terminator::Return),
    ]);
    program.functions.push(FunctionIr {
        name: "inc".to_owned(),
        params: vec![ValueType::I32],
        return_type: ValueType::I32,
        entry: 0,
        blocks: vec![block(
            vec![
                Instruction::LoadLocal(0),
                Instruction::ConstI32(1),
                Instruction::I32OpAt {
                    op: I32Op::Add,
                    overflow: Overflow::Wrapping,
                    source: span(),
                },
            ],
            Terminator::Return,
        )],
    });

    assert_eq!(run_v1(program.clone()).unwrap(), RunOutcome::Unit);
    let lifted_program = lifted(program.clone());
    assert_eq!(lifted_program.target, TARGET_VM64_V2);
    assert_eq!(lifted_program.snapshot_id, "snap-test");
    assert_eq!(lifted_program.functions.len(), 2);
    assert_eq!(lifted_program.functions[0].name, "main");
    assert_eq!(lifted_program.functions[0].entry, 0);
    assert_eq!(lifted_program.functions[0].blocks.len(), 4);
    assert_eq!(
        lifted_program
            .type_table
            .get(lifted_program.type_table.i32_id()),
        Some(&TypeKind::Int {
            width: IntWidth::I32,
            signed: true
        })
    );
    assert_eq!(
        lifted_program
            .type_table
            .get(lifted_program.type_table.bool_id()),
        Some(&TypeKind::Bool)
    );
    assert_eq!(
        lifted_program
            .type_table
            .get(lifted_program.type_table.unit_id()),
        Some(&TypeKind::Unit)
    );

    let block0 = &lifted_program.functions[0].blocks[0].instructions;
    assert!(
        block0
            .iter()
            .any(|inst| matches!(inst, InstructionV2::ConstInt { .. }))
    );
    assert!(
        block0
            .iter()
            .any(|inst| matches!(inst, InstructionV2::ConstBool(_)))
    );
    assert!(
        block0
            .iter()
            .any(|inst| matches!(inst, InstructionV2::Local(0, _)))
    );
    assert!(
        block0
            .iter()
            .any(|inst| matches!(inst, InstructionV2::LoadLocal(0)))
    );
    assert!(
        block0
            .iter()
            .any(|inst| matches!(inst, InstructionV2::StoreLocal(0)))
    );
    assert!(
        block0
            .iter()
            .any(|inst| matches!(inst, InstructionV2::IntOpAt { .. }))
    );
    assert!(
        block0
            .iter()
            .any(|inst| matches!(inst, InstructionV2::CompareAt { .. }))
    );
    assert!(block0.iter().any(|inst| matches!(inst, InstructionV2::Not)));
    assert!(matches!(
        lifted_program.functions[0].blocks[0].terminator,
        TerminatorV2::Branch { .. }
    ));
    assert!(
        lifted_program.functions[0].blocks[1]
            .instructions
            .iter()
            .any(|inst| matches!(inst, InstructionV2::CallDirect { function: 1 }))
    );
    assert!(
        lifted_program.functions[0].blocks[1]
            .instructions
            .iter()
            .any(|inst| matches!(inst, InstructionV2::Drop))
    );
    assert!(matches!(
        lifted_program.functions[0].blocks[1].terminator,
        TerminatorV2::Jump { target: 3 }
    ));
    assert!(matches!(
        lifted_program.functions[0].blocks[3].terminator,
        TerminatorV2::Return { count: 0 }
    ));
    assert!(matches!(
        lifted_program.functions[1].blocks[0].terminator,
        TerminatorV2::Return { count: 1 }
    ));

    let verified = verify_ir_v2(lifted_program, GO1_V2).expect("all-variant program must verify");
    assert!(
        execute_v2(&verified, RunLimitsV2::default())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn lift_rejects_unsupported_inputs_with_structured_errors() {
    let mut bad_target = main_unit(vec![block(vec![], Terminator::Return)]);
    bad_target.target = "utiny-vm32-v9".to_owned();
    assert_eq!(lift_error(bad_target), "E-LIFT-TARGET");

    let unit_local = main_i32(vec![block(
        vec![Instruction::Local(0, ValueType::Unit)],
        Terminator::Return,
    )]);
    assert_eq!(lift_error(unit_local), "E-LIFT-LOCAL");

    let unit_param = {
        let mut program = main_unit(vec![block(vec![], Terminator::Return)]);
        program.functions.push(FunctionIr {
            name: "bad".to_owned(),
            params: vec![ValueType::Unit],
            return_type: ValueType::Unit,
            entry: 0,
            blocks: vec![block(vec![], Terminator::Return)],
        });
        program
    };
    assert_eq!(lift_error(unit_param), "E-LIFT-PARAM");

    let missing_call = main_i32(vec![block(
        vec![Instruction::ConstI32(0), Instruction::Call { function: 7 }],
        Terminator::Return,
    )]);
    assert_eq!(lift_error(missing_call), "E-LIFT-CALL");

    let stack_underflow = main_unit(vec![block(
        vec![Instruction::Compare(CompareOp::Eq)],
        Terminator::Return,
    )]);
    assert_eq!(lift_error(stack_underflow), "E-LIFT-STACK");
}

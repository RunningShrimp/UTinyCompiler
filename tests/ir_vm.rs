use utiny_compiler::diagnostic::SourceSpan;
use utiny_compiler::ir::{
    BlockIr, CompareOp, FunctionIr, I32Op, Instruction, MAX_LOCAL_SLOTS, Overflow, ProgramIr,
    Terminator, ValueType, verify_ir, verify_ir_go0,
};
use utiny_compiler::vm::{RunLimits, RunOutcome, RuntimeValue, execute, execute_function};

fn valid_program() -> ProgramIr {
    ProgramIr {
        target: "utiny-vm32-v1".to_owned(),
        snapshot_id: "sha256:test".to_owned(),
        functions: vec![FunctionIr {
            name: "main".to_owned(),
            params: Vec::new(),
            return_type: ValueType::I32,
            entry: 0,
            blocks: vec![BlockIr {
                instructions: vec![Instruction::ConstI32(42)],
                terminator: Terminator::Return,
            }],
        }],
    }
}

#[test]
fn test_ir_01_verified_ir_executes_deterministically() {
    let verified = verify_ir(valid_program()).expect("valid IR must be accepted");

    let outcome = execute(&verified, RunLimits { max_steps: 2 });

    assert_eq!(
        outcome.expect("verified IR must execute"),
        RunOutcome::I32(42)
    );
}

#[test]
fn test_ir_02_invalid_target_is_rejected_before_execution() {
    let mut program = valid_program();
    program.target = "native-host".to_owned();

    let diagnostic = verify_ir(program).expect_err("unsupported target must be rejected");

    assert_eq!(diagnostic.code, "E-IR-TARGET");
    assert_eq!(diagnostic.category, "target_limitation");
}

#[test]
fn test_ir_02_malformed_entry_block_is_rejected() {
    let mut program = valid_program();
    program.functions[0].blocks[0].instructions.clear();

    let diagnostic = verify_ir(program).expect_err("malformed entry block must be rejected");

    assert_eq!(diagnostic.code, "E-IR-SHAPE");
    assert_eq!(diagnostic.category, "project_config");
}

#[test]
fn test_ir_03_zero_budget_is_a_runtime_failure() {
    let verified = verify_ir(valid_program()).expect("valid IR must be accepted");

    let diagnostic = execute(&verified, RunLimits { max_steps: 0 })
        .expect_err("zero execution budget must fail before running");

    assert_eq!(diagnostic.code, "E-VM-BUDGET");
    assert_eq!(diagnostic.stage, "project_input");
}

#[test]
fn test_ir_03_return_requires_a_step_after_the_constant() {
    let verified = verify_ir(valid_program()).expect("valid IR must be accepted");

    let diagnostic = execute(&verified, RunLimits { max_steps: 1 })
        .expect_err("the budget must cover the return terminator");

    assert_eq!(diagnostic.code, "E-VM-BUDGET");
}

#[test]
fn test_ir_04_entry_index_out_of_bounds_is_rejected() {
    let mut program = valid_program();
    program.functions[0].entry = 1;

    let diagnostic = verify_ir(program).expect_err("entry index must refer to a block");

    assert_eq!(diagnostic.code, "E-IR-ENTRY-BLOCK");
}

#[test]
fn test_ir_04_main_parameters_are_rejected_by_minimal_entry_contract() {
    let mut program = valid_program();
    program.functions[0].params.push(ValueType::I32);

    let diagnostic = verify_ir(program).expect_err("main parameters must be rejected");

    assert_eq!(diagnostic.code, "E-IR-ENTRY-SIGNATURE");
}

#[test]
fn test_ir_04_duplicate_function_names_are_rejected() {
    let mut program = valid_program();
    program.functions.push(program.functions[0].clone());

    let diagnostic = verify_ir(program).expect_err("duplicate functions must be rejected");

    assert_eq!(diagnostic.code, "E-IR-FUNCTIONS");
}

#[test]
fn test_ir_02_wrong_slot_type_is_rejected() {
    let mut program = valid_program();
    program.functions[0].blocks[0].instructions = vec![
        Instruction::Local(0, ValueType::I32),
        Instruction::ConstBool(true),
        Instruction::StoreLocal(0),
        Instruction::ConstI32(42),
    ];

    let diagnostic = verify_ir(program).expect_err("store must match the local type");
    assert_eq!(diagnostic.code, "E-IR-TYPE");
}

#[test]
fn test_ir_02_inverted_source_span_is_rejected() {
    let mut program = valid_program();
    program.functions[0].blocks[0].instructions = vec![
        Instruction::ConstI32(10),
        Instruction::ConstI32(2),
        Instruction::I32OpAt {
            op: I32Op::Div,
            overflow: Overflow::Checked,
            source: SourceSpan {
                file: "main.c0".to_owned(),
                start: 30,
                end: 29,
            },
        },
    ];

    let diagnostic = verify_ir(program).expect_err("source range must be ordered");
    assert_eq!(diagnostic.code, "E-IR-SOURCE-SPAN");
}

#[test]
fn test_ir_02_invalid_jump_target_is_rejected() {
    let mut program = valid_program();
    program.functions[0].blocks.push(BlockIr {
        instructions: Vec::new(),
        terminator: Terminator::Jump { target: 5 },
    });

    let diagnostic = verify_ir(program).expect_err("all jumps must name a block in the function");
    assert_eq!(diagnostic.code, "E-IR-JUMP");
}

#[test]
fn test_ir_02_join_rejects_a_local_left_uninitialized_by_one_predecessor() {
    let mut program = valid_program();
    program.functions[0].blocks = vec![
        BlockIr {
            instructions: vec![
                Instruction::Local(0, ValueType::I32),
                Instruction::ConstBool(true),
            ],
            terminator: Terminator::Branch {
                if_true: 1,
                if_false: 2,
            },
        },
        BlockIr {
            instructions: vec![Instruction::ConstI32(42), Instruction::StoreLocal(0)],
            terminator: Terminator::Jump { target: 2 },
        },
        BlockIr {
            instructions: vec![Instruction::LoadLocal(0)],
            terminator: Terminator::Return,
        },
    ];

    let diagnostic = verify_ir(program).expect_err("both paths must initialize the local");
    assert_eq!(diagnostic.code, "E-IR-UNINITIALIZED");
}

#[test]
fn test_ir_03_loop_checks_budget_on_every_jump() {
    let mut program = valid_program();
    program.functions[0].return_type = ValueType::Unit;
    program.functions[0].blocks[0] = BlockIr {
        instructions: Vec::new(),
        terminator: Terminator::Jump { target: 0 },
    };
    let verified = verify_ir_go0(program).expect("well-typed loop must verify");

    let error =
        execute(&verified, RunLimits { max_steps: 5 }).expect_err("loop must exhaust budget");
    assert_eq!(error.code, "E-VM-BUDGET");
}

#[test]
fn test_ir_04_checked_overflow_is_reported_as_a_runtime_fault() {
    let mut program = valid_program();
    program.functions[0].blocks[0].instructions = vec![
        Instruction::ConstI32(i32::MAX),
        Instruction::ConstI32(1),
        Instruction::I32Op {
            op: I32Op::Add,
            overflow: Overflow::Checked,
        },
    ];
    let verified = verify_ir(program).expect("arithmetic overflow is checked by the VM");

    let diagnostic =
        execute(&verified, RunLimits::default()).expect_err("checked overflow must fail");
    assert_eq!(diagnostic.code, "E-VM-OVERFLOW");
    assert_eq!(diagnostic.category, "runtime_fault");
}

#[test]
fn test_ir_02_requires_a_main_function_of_the_profile_type() {
    let mut empty = valid_program();
    empty.functions.clear();
    assert_eq!(verify_ir(empty).unwrap_err().code, "E-IR-NO-ENTRY");

    let mut renamed = valid_program();
    renamed.functions[0].name = "helper".to_owned();
    assert_eq!(verify_ir(renamed).unwrap_err().code, "E-IR-ENTRY");

    let mut boolean = valid_program();
    boolean.functions[0].return_type = ValueType::Bool;
    boolean.functions[0].blocks[0].instructions = vec![Instruction::ConstBool(true)];
    assert_eq!(verify_ir(boolean).unwrap_err().code, "E-IR-ENTRY");

    assert_eq!(
        verify_ir_go0(valid_program()).unwrap_err().code,
        "E-IR-ENTRY"
    );
}

#[test]
fn test_ir_02_rejects_invalid_local_declarations_and_reads() {
    for instruction in [
        Instruction::Local(MAX_LOCAL_SLOTS, ValueType::I32),
        Instruction::Local(0, ValueType::Unit),
        Instruction::LoadLocal(0),
        Instruction::StoreLocal(0),
    ] {
        let mut program = valid_program();
        let case = format!("{instruction:?}");
        program.functions[0].blocks[0]
            .instructions
            .insert(0, instruction);
        assert_eq!(verify_ir(program).unwrap_err().code, "E-IR-LOCAL", "{case}");
    }

    let mut program = valid_program();
    program.functions[0].blocks[0].instructions.splice(
        0..0,
        [
            Instruction::Local(0, ValueType::I32),
            Instruction::Local(0, ValueType::I32),
        ],
    );
    assert_eq!(verify_ir(program).unwrap_err().code, "E-IR-LOCAL");
}

#[test]
fn test_ir_02_parameters_share_the_local_slot_contract() {
    for params in [
        vec![ValueType::Unit],
        vec![ValueType::I32; MAX_LOCAL_SLOTS + 1],
    ] {
        let mut program = valid_program();
        program.functions.push(FunctionIr {
            name: "helper".to_owned(),
            params,
            return_type: ValueType::Unit,
            entry: 0,
            blocks: vec![BlockIr {
                instructions: Vec::new(),
                terminator: Terminator::Return,
            }],
        });
        assert_eq!(verify_ir(program).unwrap_err().code, "E-IR-PARAMETERS");
    }

    let mut program = valid_program();
    program.functions.push(FunctionIr {
        name: "helper".to_owned(),
        params: vec![ValueType::I32],
        return_type: ValueType::Unit,
        entry: 0,
        blocks: vec![BlockIr {
            instructions: vec![Instruction::Local(0, ValueType::I32)],
            terminator: Terminator::Return,
        }],
    });
    assert_eq!(verify_ir(program).unwrap_err().code, "E-IR-LOCAL");
}

#[test]
fn test_ir_02_rejects_invalid_operand_stacks() {
    use Instruction::{Compare, ConstBool, ConstI32, Drop, Not};

    for (instructions, terminator, code) in [
        (
            vec![ConstI32(42), ConstI32(7)],
            Terminator::Return,
            "E-IR-SHAPE",
        ),
        (vec![Drop], Terminator::Return, "E-IR-SHAPE"),
        (
            vec![ConstI32(42)],
            Terminator::Branch {
                if_true: 0,
                if_false: 0,
            },
            "E-IR-TYPE",
        ),
        (
            vec![ConstBool(true), ConstBool(false), Compare(CompareOp::Lt)],
            Terminator::Return,
            "E-IR-TYPE",
        ),
        (
            vec![ConstBool(true), ConstI32(42), Compare(CompareOp::Eq)],
            Terminator::Return,
            "E-IR-TYPE",
        ),
        (vec![ConstI32(42), Not], Terminator::Return, "E-IR-TYPE"),
    ] {
        let mut program = valid_program();
        let case = format!("{instructions:?} {terminator:?}");
        program.functions[0].blocks[0] = BlockIr {
            instructions,
            terminator,
        };
        assert_eq!(verify_ir(program).unwrap_err().code, code, "{case}");
    }
}

#[test]
fn test_ir_02_rejects_a_non_project_relative_arithmetic_source() {
    let mut program = valid_program();
    program.functions[0].blocks[0]
        .instructions
        .push(Instruction::I32OpAt {
            op: I32Op::Neg,
            overflow: Overflow::Checked,
            source: SourceSpan {
                file: "../outside.c0".to_owned(),
                start: 0,
                end: 1,
            },
        });
    assert_eq!(verify_ir(program).unwrap_err().code, "E-IR-SOURCE-SPAN");
}

#[test]
fn test_ir_02_a_back_edge_cannot_supply_the_first_iterations_initialization() {
    let mut program = valid_program();
    program.functions[0].blocks = vec![
        BlockIr {
            instructions: vec![Instruction::Local(0, ValueType::I32)],
            terminator: Terminator::Jump { target: 1 },
        },
        BlockIr {
            instructions: vec![
                Instruction::LoadLocal(0),
                Instruction::Drop,
                Instruction::ConstBool(true),
            ],
            terminator: Terminator::Branch {
                if_true: 2,
                if_false: 3,
            },
        },
        BlockIr {
            instructions: vec![Instruction::ConstI32(42), Instruction::StoreLocal(0)],
            terminator: Terminator::Jump { target: 1 },
        },
        BlockIr {
            instructions: vec![Instruction::ConstI32(0)],
            terminator: Terminator::Return,
        },
    ];

    let error = verify_ir(program).expect_err("the first iteration reads an empty local");
    assert_eq!(error.code, "E-IR-UNINITIALIZED");
}

#[test]
fn test_ir_02_unreachable_predecessors_do_not_affect_slot_initialization() {
    let slot = MAX_LOCAL_SLOTS - 1;
    let mut program = valid_program();
    program.functions[0].blocks = vec![
        BlockIr {
            instructions: vec![
                Instruction::Local(slot, ValueType::I32),
                Instruction::ConstI32(42),
                Instruction::StoreLocal(slot),
            ],
            terminator: Terminator::Jump { target: 1 },
        },
        BlockIr {
            instructions: vec![Instruction::LoadLocal(slot)],
            terminator: Terminator::Return,
        },
        BlockIr {
            instructions: Vec::new(),
            terminator: Terminator::Jump { target: 1 },
        },
    ];

    let verified = verify_ir(program).expect("the reachable predecessor writes the slot");
    assert_eq!(
        execute(&verified, RunLimits::default()).unwrap(),
        RunOutcome::I32(42)
    );
}

#[test]
fn test_ir_03_function_execution_checks_signature_and_returns_bool() {
    let mut program = valid_program();
    program.functions.push(FunctionIr {
        name: "less_than_three".to_owned(),
        params: vec![ValueType::I32],
        return_type: ValueType::Bool,
        entry: 0,
        blocks: vec![BlockIr {
            instructions: vec![
                Instruction::LoadLocal(0),
                Instruction::ConstI32(3),
                Instruction::Compare(CompareOp::Lt),
            ],
            terminator: Terminator::Return,
        }],
    });
    let verified = verify_ir(program).unwrap();
    let run = |name, args: &[RuntimeValue]| {
        execute_function(&verified, name, args, RunLimits::default(), 1)
    };

    assert_eq!(run("missing", &[]).unwrap_err().code, "E-VM-FUNCTION");
    assert_eq!(
        run("less_than_three", &[]).unwrap_err().code,
        "E-VM-ARGUMENTS"
    );
    assert_eq!(
        run("less_than_three", &[RuntimeValue::Bool(true)])
            .unwrap_err()
            .code,
        "E-VM-ARGUMENTS"
    );
    for (input, expected) in [(2, true), (3, false)] {
        assert_eq!(
            run("less_than_three", &[RuntimeValue::I32(input)]).unwrap(),
            Some(RuntimeValue::Bool(expected))
        );
    }
}

#[test]
fn test_ir_04_division_and_remainder_follow_the_entry_profile() {
    for (return_type, overflow) in [
        (ValueType::I32, Overflow::Checked),
        (ValueType::Unit, Overflow::Wrapping),
    ] {
        for (op, wrapped) in [(I32Op::Div, i32::MIN), (I32Op::Rem, 0)] {
            let mut program = valid_program();
            if return_type == ValueType::Unit {
                program.functions[0].return_type = ValueType::Unit;
                program.functions[0].blocks[0].instructions.clear();
            }
            program.functions.push(FunctionIr {
                name: "arithmetic".to_owned(),
                params: vec![ValueType::I32],
                return_type: ValueType::I32,
                entry: 0,
                blocks: vec![BlockIr {
                    instructions: vec![
                        Instruction::ConstI32(i32::MIN),
                        Instruction::LoadLocal(0),
                        Instruction::I32Op { op, overflow },
                    ],
                    terminator: Terminator::Return,
                }],
            });
            let verified = verify_ir(program).unwrap();
            let run = |divisor| {
                execute_function(
                    &verified,
                    "arithmetic",
                    &[RuntimeValue::I32(divisor)],
                    RunLimits::default(),
                    1,
                )
            };
            assert_eq!(run(0).unwrap_err().code, "E-VM-DIVIDE-BY-ZERO");
            if overflow == Overflow::Checked {
                assert_eq!(run(-1).unwrap_err().code, "E-VM-OVERFLOW");
            } else {
                assert_eq!(run(-1).unwrap(), Some(RuntimeValue::I32(wrapped)));
            }
        }
    }
}

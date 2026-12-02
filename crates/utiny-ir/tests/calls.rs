use utiny_ir::{
    BlockIr, FunctionIr, I32Op, Instruction, Overflow, ProgramIr, RunLimits, RunOutcome,
    Terminator, ValueType, execute, execute_with_frame_limit, verify_ir, verify_ir_go0,
};

fn function(
    name: &str,
    params: Vec<ValueType>,
    return_type: ValueType,
    instructions: Vec<Instruction>,
) -> FunctionIr {
    FunctionIr {
        name: name.to_owned(),
        params,
        return_type,
        entry: 0,
        blocks: vec![BlockIr {
            instructions,
            terminator: Terminator::Return,
        }],
    }
}

fn program(functions: Vec<FunctionIr>) -> ProgramIr {
    ProgramIr {
        target: "utiny-vm32-v1".to_owned(),
        snapshot_id: "sha256:call".to_owned(),
        functions,
    }
}

fn subtraction() -> ProgramIr {
    program(vec![
        function(
            "main",
            Vec::new(),
            ValueType::I32,
            vec![
                Instruction::ConstI32(44),
                Instruction::ConstI32(2),
                Instruction::Call { function: 1 },
            ],
        ),
        function(
            "subtract",
            vec![ValueType::I32, ValueType::I32],
            ValueType::I32,
            vec![
                Instruction::LoadLocal(0),
                Instruction::LoadLocal(1),
                Instruction::I32Op {
                    op: I32Op::Sub,
                    overflow: Overflow::Checked,
                },
            ],
        ),
    ])
}

// TEST-IR-05: The call consumes arguments in source order and returns to its caller.
#[test]
fn preserves_argument_order_and_returns_the_callee_value() {
    let verified = verify_ir(subtraction()).expect("typed call must verify");
    assert_eq!(
        execute(&verified, RunLimits { max_steps: 8 }).expect("typed call must execute"),
        RunOutcome::I32(42)
    );
    assert_eq!(
        execute(&verified, RunLimits { max_steps: 7 })
            .unwrap_err()
            .code,
        "E-VM-BUDGET"
    );
}

// TEST-IR-02: Reject malformed callees before executing any instructions.
#[test]
fn validates_call_targets_and_argument_types() {
    for (slot, instruction, code) in [
        (2, Instruction::Call { function: 9 }, "E-IR-CALL"),
        (1, Instruction::ConstBool(true), "E-IR-TYPE"),
    ] {
        let mut program = subtraction();
        program.functions[0].blocks[0].instructions[slot] = instruction;
        assert_eq!(verify_ir(program).unwrap_err().code, code);
    }
}

#[test]
fn validates_non_entry_functions_even_when_uncalled() {
    let mut program = subtraction();
    program.functions[0].blocks[0].instructions = vec![Instruction::ConstI32(0)];
    program.functions[1].entry = 99;
    assert_eq!(verify_ir(program).unwrap_err().code, "E-IR-ENTRY-BLOCK");
}

#[test]
fn uses_the_entry_profile_for_callee_arithmetic() {
    let mut program = subtraction();
    let entry = &mut program.functions[0];
    entry.return_type = ValueType::Unit;
    entry.blocks[0].instructions.push(Instruction::Drop);
    assert_eq!(
        verify_ir_go0(program.clone()).unwrap_err().code,
        "E-IR-OVERFLOW"
    );
    program.functions[1].blocks[0].instructions[2] = Instruction::I32Op {
        op: I32Op::Sub,
        overflow: Overflow::Wrapping,
    };
    let verified = verify_ir_go0(program).expect("Go0 callee uses wrapping arithmetic");
    assert_eq!(
        execute(&verified, RunLimits::default()).unwrap(),
        RunOutcome::Unit
    );
}

// TEST-IR-03: Recursive calls stop at the deterministic default frame budget.
#[test]
fn stops_recursion_at_the_default_frame_budget() {
    let recursive = program(vec![function(
        "main",
        Vec::new(),
        ValueType::Unit,
        vec![Instruction::Call { function: 0 }],
    )]);
    let verified = verify_ir_go0(recursive).expect("recursive function must verify");
    assert_eq!(
        execute(&verified, RunLimits::default()).unwrap_err().code,
        "E-VM-FRAME-BUDGET"
    );
}

#[test]
fn rejects_execution_budgets_above_target_limits() {
    let verified = verify_ir(subtraction()).expect("program must verify");
    assert_eq!(
        execute_with_frame_limit(
            &verified,
            RunLimits {
                max_steps: 10_000_000
            },
            1_024
        )
        .unwrap(),
        RunOutcome::I32(42)
    );
    assert_eq!(
        execute(
            &verified,
            RunLimits {
                max_steps: 10_000_001
            }
        )
        .unwrap_err()
        .code,
        "E-VM-BUDGET"
    );
    assert_eq!(
        execute_with_frame_limit(&verified, RunLimits::default(), 1_025)
            .unwrap_err()
            .code,
        "E-VM-FRAME-BUDGET"
    );
}

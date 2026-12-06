use super::*;

pub const DEFAULT_MAX_FRAMES: usize = 256;

pub const MAX_STEP_BUDGET: u64 = 10_000_000;

pub const MAX_FRAME_BUDGET: usize = 1_024;

#[derive(Debug, Clone, Copy)]
pub struct RunLimits {
    pub max_steps: u64,
}

impl Default for RunLimits {
    fn default() -> Self {
        Self {
            max_steps: 1_000_000,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOutcome {
    I32(i32),
    Unit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum RuntimeValue {
    I32(i32),
    Bool(bool),
}

pub(super) struct Frame {
    function: usize,
    block: usize,
    instruction: usize,
    locals: Vec<Option<Value>>,
}

impl Frame {
    fn new(program: &VerifiedIr, function: usize) -> Self {
        Self {
            function,
            block: program.program().functions[function].entry,
            instruction: 0,
            locals: vec![None; program.local_count(function)],
        }
    }

    fn jump(&mut self, block: usize) {
        self.block = block;
        self.instruction = 0;
    }
}

pub fn execute(program: &VerifiedIr, limits: RunLimits) -> DiagnosticResult<RunOutcome> {
    execute_with_frame_limit(program, limits, DEFAULT_MAX_FRAMES)
}

pub fn execute_with_frame_limit(
    program: &VerifiedIr,
    limits: RunLimits,
    max_frames: usize,
) -> DiagnosticResult<RunOutcome> {
    run_function(program, 0, &[], limits, max_frames).map(|value| match value {
        None => RunOutcome::Unit,
        Some(Value::I32(value)) => RunOutcome::I32(value),
        Some(Value::Bool(_)) => unreachable!("verified main return type"),
    })
}

pub fn execute_function(
    program: &VerifiedIr,
    name: &str,
    arguments: &[RuntimeValue],
    limits: RunLimits,
    max_frames: usize,
) -> DiagnosticResult<Option<RuntimeValue>> {
    let (entry, function) = program
        .program()
        .functions
        .iter()
        .enumerate()
        .find(|(_, function)| function.name == name)
        .ok_or_else(|| {
            Diagnostic::project_config(
                "E-VM-FUNCTION",
                format!("program has no function named {name}"),
                "select a function defined in the verified program",
            )
        })?;
    if function.params.len() != arguments.len()
        || !function.params.iter().zip(arguments).all(|(param, arg)| {
            matches!(
                (param, arg),
                (ValueType::I32, Value::I32(_)) | (ValueType::Bool, Value::Bool(_))
            )
        })
    {
        return Err(Diagnostic::project_config(
            "E-VM-ARGUMENTS",
            format!("arguments do not match the signature of {name}"),
            "supply one value of the declared type per parameter",
        ));
    }
    run_function(program, entry, arguments, limits, max_frames)
}

pub(super) fn run_function(
    program: &VerifiedIr,
    entry: usize,
    arguments: &[RuntimeValue],
    limits: RunLimits,
    max_frames: usize,
) -> DiagnosticResult<Option<RuntimeValue>> {
    if limits.max_steps > MAX_STEP_BUDGET {
        return Err(Diagnostic::project_config(
            "E-VM-BUDGET",
            "execution step budget exceeds the supported maximum",
            "use max_steps between 1 and 10000000",
        ));
    }
    if max_frames > MAX_FRAME_BUDGET {
        return Err(Diagnostic::project_config(
            "E-VM-FRAME-BUDGET",
            "execution call depth budget exceeds the supported maximum",
            "use max_frames between 1 and 1024",
        ));
    }
    if limits.max_steps == 0 {
        return Err(Diagnostic::project_config(
            "E-VM-BUDGET",
            "execution budget is exhausted before the entry point",
            "provide a positive max_steps limit",
        ));
    }
    if max_frames == 0 {
        return Err(frame_budget_error());
    }
    let mut entry_frame = Frame::new(program, entry);
    for (slot, argument) in entry_frame.locals.iter_mut().zip(arguments) {
        *slot = Some(*argument);
    }
    let mut frames = vec![entry_frame];
    // Verified functions consume their own arguments and leave only their result.
    // The caller's remaining operands can therefore stay on this shared stack.
    let mut stack = Vec::new();
    let mut remaining = limits.max_steps;

    loop {
        let frame = frames.last_mut().expect("execution has an active frame");
        let function_index = frame.function;
        let block_index = frame.block;
        let function = &program.program().functions[function_index];
        let block = &function.blocks[block_index];
        step(&mut remaining)?;
        if let Some(instruction) = block.instructions.get(frame.instruction) {
            frame.instruction += 1;
            match instruction {
                Instruction::ConstI32(number) => stack.push(Value::I32(*number)),
                Instruction::ConstBool(value) => stack.push(Value::Bool(*value)),
                Instruction::Local(slot, _) => frame.locals[*slot] = None,
                Instruction::LoadLocal(slot) => {
                    stack.push(frame.locals[*slot].expect("verified initialized local"));
                }
                Instruction::StoreLocal(slot) => {
                    frame.locals[*slot] = Some(pop(&mut stack));
                }
                Instruction::I32Op { op, overflow } => {
                    arithmetic(&mut stack, *op, *overflow, None)?
                }
                Instruction::I32OpAt {
                    op,
                    overflow,
                    source,
                } => {
                    arithmetic(&mut stack, *op, *overflow, Some(source))?;
                }
                Instruction::Compare(op) => {
                    let right = pop(&mut stack);
                    let left = pop(&mut stack);
                    let result = match op {
                        CompareOp::Eq => left == right,
                        CompareOp::Ne => left != right,
                        CompareOp::Lt => int(left) < int(right),
                        CompareOp::Le => int(left) <= int(right),
                        CompareOp::Gt => int(left) > int(right),
                        CompareOp::Ge => int(left) >= int(right),
                    };
                    stack.push(Value::Bool(result));
                }
                Instruction::Not => {
                    let value = boolean(pop(&mut stack));
                    stack.push(Value::Bool(!value));
                }
                Instruction::Drop => {
                    pop(&mut stack);
                }
                Instruction::Call { function: callee } => {
                    if frames.len() == max_frames {
                        return Err(frame_budget_error());
                    }
                    let mut called = Frame::new(program, *callee);
                    let count = program.program().functions[*callee].params.len();
                    for parameter in called.locals[..count].iter_mut().rev() {
                        *parameter = Some(pop(&mut stack));
                    }
                    frames.push(called);
                }
            }
            continue;
        }
        match block.terminator {
            Terminator::Jump { target } => frame.jump(target),
            Terminator::Branch { if_true, if_false } => {
                frame.jump(if boolean(pop(&mut stack)) {
                    if_true
                } else {
                    if_false
                });
            }
            Terminator::Return => {
                frames.pop();
                if frames.is_empty() {
                    return Ok((function.return_type != ValueType::Unit).then(|| pop(&mut stack)));
                }
            }
        }
    }
}

pub(super) fn frame_budget_error() -> Box<Diagnostic> {
    Diagnostic::project_config(
        "E-VM-FRAME-BUDGET",
        "execution call depth budget is exhausted",
        "increase max_frames or inspect recursive calls",
    )
}

pub(super) fn step(remaining: &mut u64) -> DiagnosticResult<()> {
    *remaining = remaining.checked_sub(1).ok_or_else(|| {
        Diagnostic::project_config(
            "E-VM-BUDGET",
            "execution step budget is exhausted",
            "increase max_steps or inspect program control flow",
        )
    })?;
    Ok(())
}

pub(super) fn pop(stack: &mut Vec<Value>) -> Value {
    stack.pop().expect("verified operand stack")
}

pub(super) fn int(value: Value) -> i32 {
    match value {
        Value::I32(number) => number,
        Value::Bool(_) => unreachable!("verified integer operand"),
    }
}

pub(super) fn boolean(value: Value) -> bool {
    match value {
        Value::Bool(condition) => condition,
        Value::I32(_) => unreachable!("verified Boolean operand"),
    }
}

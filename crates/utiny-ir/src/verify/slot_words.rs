use super::*;

pub(super) const SLOT_WORDS: usize = MAX_LOCAL_SLOTS / 64;

pub fn verify_ir(program: ProgramIr) -> DiagnosticResult<VerifiedIr> {
    verify(program, None)
}

pub fn verify_ir_go0(program: ProgramIr) -> DiagnosticResult<VerifiedIr> {
    verify(program, Some(ValueType::Unit))
}

pub(super) fn verify(
    program: ProgramIr,
    return_type: Option<ValueType>,
) -> DiagnosticResult<VerifiedIr> {
    if program.target != TARGET {
        return Err(Diagnostic::target_limitation(
            "E-IR-TARGET",
            "IR target is not supported",
            "build the program for utiny-vm32-v1",
        ));
    }
    let function = program
        .functions
        .first()
        .ok_or_else(|| invalid("E-IR-NO-ENTRY", "program contains no functions"))?;
    if function.name != "main"
        || !matches!(function.return_type, ValueType::I32 | ValueType::Unit)
        || return_type.is_some_and(|expected| function.return_type != expected)
    {
        return Err(invalid(
            "E-IR-ENTRY",
            "invalid main function return type or name",
        ));
    }
    if !function.params.is_empty() {
        return Err(invalid(
            "E-IR-ENTRY-SIGNATURE",
            "main cannot have parameters",
        ));
    }
    let overflow = match function.return_type {
        ValueType::Unit => Overflow::Wrapping,
        _ => Overflow::Checked,
    };
    let mut names = BTreeSet::new();
    let mut local_counts = Vec::with_capacity(program.functions.len());
    for current in &program.functions {
        if !names.insert(&current.name) {
            return Err(invalid("E-IR-FUNCTIONS", "function names must be unique"));
        }
        if current.entry >= current.blocks.len() {
            return Err(invalid(
                "E-IR-ENTRY-BLOCK",
                "entry does not refer to a block",
            ));
        }
        let locals = collect_locals(current)?;
        let mut effects = Vec::with_capacity(current.blocks.len());
        for block in &current.blocks {
            effects.push(verify_block(
                block,
                current,
                &locals,
                overflow,
                &program.functions,
            )?);
        }
        verify_initialization(current, &effects)?;
        local_counts.push(locals.len());
    }

    Ok(VerifiedIr {
        program,
        local_counts,
    })
}

pub(super) fn collect_locals(function: &FunctionIr) -> DiagnosticResult<Vec<Option<ValueType>>> {
    if function.params.len() > MAX_LOCAL_SLOTS || function.params.contains(&ValueType::Unit) {
        return Err(invalid(
            "E-IR-PARAMETERS",
            "invalid parameter count or type",
        ));
    }
    let mut locals = function
        .params
        .iter()
        .copied()
        .map(Some)
        .collect::<Vec<_>>();
    for instruction in function.blocks.iter().flat_map(|block| &block.instructions) {
        if let Instruction::Local(slot, ty) = *instruction {
            if slot >= MAX_LOCAL_SLOTS || ty == ValueType::Unit {
                return Err(invalid("E-IR-LOCAL", "invalid local slot index or type"));
            }
            if slot >= locals.len() {
                locals.resize(slot + 1, None);
            }
            if locals[slot].replace(ty).is_some() {
                return Err(invalid(
                    "E-IR-LOCAL",
                    "local slot has multiple declarations",
                ));
            }
        }
    }
    Ok(locals)
}

pub(super) fn verify_block(
    block: &BlockIr,
    function: &FunctionIr,
    locals: &[Option<ValueType>],
    expected_overflow: Overflow,
    functions: &[FunctionIr],
) -> DiagnosticResult<LocalEffects> {
    let mut stack = Vec::new();
    let mut effects = LocalEffects::default();
    for instruction in &block.instructions {
        if let Instruction::I32OpAt { source, .. } = instruction {
            if source.start > source.end || validate_logical_path(&source.file).is_err() {
                return Err(invalid(
                    "E-IR-SOURCE-SPAN",
                    "source span must use an ordered range and a project-relative file path",
                ));
            }
        }
        match *instruction {
            Instruction::ConstI32(_) => stack.push(ValueType::I32),
            Instruction::ConstBool(_) => stack.push(ValueType::Bool),
            Instruction::Local(slot, _) => effects.write(slot, false),
            Instruction::LoadLocal(slot) => stack.push(local_type(locals, slot)?),
            Instruction::StoreLocal(slot) => {
                pop(&mut stack, local_type(locals, slot)?)?;
                effects.write(slot, true);
            }
            Instruction::I32Op { op, overflow } | Instruction::I32OpAt { op, overflow, .. } => {
                if overflow != expected_overflow {
                    return Err(invalid(
                        "E-IR-OVERFLOW",
                        "incorrect arithmetic mode for entry profile",
                    ));
                }
                pop(&mut stack, ValueType::I32)?;
                if op != I32Op::Neg {
                    pop(&mut stack, ValueType::I32)?;
                }
                stack.push(ValueType::I32);
            }
            Instruction::Compare(op) => {
                let operand = stack.pop().ok_or_else(stack_error)?;
                if !matches!(op, CompareOp::Eq | CompareOp::Ne) && operand != ValueType::I32 {
                    return Err(type_error());
                }
                pop(&mut stack, operand)?;
                stack.push(ValueType::Bool);
            }
            Instruction::Not => {
                pop(&mut stack, ValueType::Bool)?;
                stack.push(ValueType::Bool);
            }
            Instruction::Call { function } => {
                let callee = functions
                    .get(function)
                    .ok_or_else(|| invalid("E-IR-CALL", "call refers to a missing function"))?;
                for expected in callee.params.iter().rev() {
                    pop(&mut stack, *expected)?;
                }
                if callee.return_type != ValueType::Unit {
                    stack.push(callee.return_type);
                }
            }
            Instruction::Drop => {
                stack.pop().ok_or_else(stack_error)?;
            }
        }
    }
    match block.terminator {
        Terminator::Return if function.return_type != ValueType::Unit => {
            pop(&mut stack, function.return_type)?;
        }
        Terminator::Branch { .. } => pop(&mut stack, ValueType::Bool)?,
        _ => {}
    }
    if !stack.is_empty() {
        return Err(stack_error());
    }
    if successors(block.terminator).any(|target| target >= function.blocks.len()) {
        return Err(invalid(
            "E-IR-JUMP",
            "jump target does not refer to a block",
        ));
    }
    Ok(effects)
}

pub(super) fn local_type(locals: &[Option<ValueType>], slot: usize) -> DiagnosticResult<ValueType> {
    locals.get(slot).copied().flatten().ok_or_else(|| {
        invalid(
            "E-IR-LOCAL",
            "instruction refers to an undeclared local slot",
        )
    })
}

pub(super) fn pop(stack: &mut Vec<ValueType>, expected: ValueType) -> DiagnosticResult<()> {
    if stack.pop().ok_or_else(stack_error)? != expected {
        return Err(type_error());
    }
    Ok(())
}

pub(super) fn stack_error() -> Box<Diagnostic> {
    invalid(
        "E-IR-SHAPE",
        "operand stack does not match the instructions or terminator",
    )
}

pub(super) fn type_error() -> Box<Diagnostic> {
    invalid("E-IR-TYPE", "operand has the wrong type")
}

pub(super) fn invalid(code: &str, message: &str) -> Box<Diagnostic> {
    Diagnostic::project_config(
        code,
        message,
        "rebuild the program with a matching compiler",
    )
}

pub(super) fn successors(terminator: Terminator) -> impl Iterator<Item = usize> {
    let targets = match terminator {
        Terminator::Return => [None, None],
        Terminator::Jump { target } => [Some(target), None],
        Terminator::Branch { if_true, if_false } => [Some(if_true), Some(if_false)],
    };
    targets.into_iter().flatten()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Slots(pub(super) [u64; SLOT_WORDS]);

impl Default for Slots {
    fn default() -> Self {
        Self([0; SLOT_WORDS])
    }
}

impl Slots {
    pub(super) fn contains(self, slot: usize) -> bool {
        self.0[slot / 64] & (1 << (slot % 64)) != 0
    }

    pub(super) fn set(&mut self, slot: usize, value: bool) {
        let mask = 1 << (slot % 64);
        let word = &mut self.0[slot / 64];
        if value {
            *word |= mask;
        } else {
            *word &= !mask;
        }
    }

    pub(super) fn intersect(&mut self, other: Self) -> bool {
        let previous = *self;
        for (word, other_word) in self.0.iter_mut().zip(other.0) {
            *word &= other_word;
        }
        *self != previous
    }
}

#[derive(Default)]
pub(super) struct LocalEffects {
    pub(super) writes: Slots,
    pub(super) initialized: Slots,
}

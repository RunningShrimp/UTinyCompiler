//! Mechanical IR v1 -> IR v2 lifting (P2.2b-1).
//!
//! This is a pure library transformation: it does not register a language profile,
//! does not touch the v1 VM or `CompiledProgram`, and returns a structured diagnostic
//! instead of panicking whenever a v1 program cannot be represented in IR v2.
//!
//! Mapping summary:
//! - target `utiny-vm32-v1` -> `utiny-vm64-v2`; three type-model version strings and
//!   both type-table digests come from the canonical v2 type table.
//! - `Unit`/`Bool`/`I32` -> `unit_id`/`bool_id`/`i32_id`; a `Unit` return becomes an
//!   empty `results` vector and `Return` carries `results.len()`.
//! - all 11 v1 instruction variants and 3 terminators map one-to-one. Plain `I32Op`
//!   and `Compare` have no source span in v1, so they get a synthetic valid span;
//!   `I32OpAt` keeps its original span.
//! - v1 `Overflow::Checked` -> `OverflowMode::Checked`, `Overflow::Wrapping` ->
//!   `OverflowMode::Wrapping`; the C0/Go0 difference is preserved, not reinterpreted.

use utiny_core::diagnostic::{Diagnostic, DiagnosticResult, SourceSpan};
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{TARGET, TARGET_VM64_V2};

use crate::v2::{
    BlockIrV2, CompareOpV2, FunctionIrV2, InstructionV2, IntOp, OverflowMode, ProgramIrV2,
    TerminatorV2, TypeId, TypeTable,
};
use crate::{
    CompareOp, FunctionIr, I32Op, Instruction, MAX_LOCAL_SLOTS, Overflow, ProgramIr, Terminator,
    ValueType,
};

mod stack;

/// Logical file used for v1 instructions that carry no `SourceSpan` of their own.
/// It is a safe project-relative path, as required by the v2 span verifier.
const SYNTHETIC_FILE: &str = "utiny-ir-v1-lift/lifted.ir";

pub(super) struct Signature {
    pub(super) params: Vec<TypeId>,
    pub(super) results: Vec<TypeId>,
}

/// Lifts a verified-shape IR v1 program to an IR v2 program.
///
/// The function is pure and never panics. The returned program is not verified here;
/// callers must pass it through `verify_ir_v2` with a registered v2 language profile.
pub fn lift_v1_program_to_v2(program: ProgramIr) -> DiagnosticResult<ProgramIrV2> {
    if program.target != TARGET {
        return Err(Diagnostic::target_limitation(
            "E-LIFT-TARGET",
            format!(
                "IR v1 target `{}` does not match the supported v1 target",
                program.target
            ),
            format!("produce the program for {TARGET} before lifting it to {TARGET_VM64_V2}"),
        ));
    }

    let table = TypeTable::new_v2();
    let signatures = program
        .functions
        .iter()
        .map(|function| signature(function, &table))
        .collect::<DiagnosticResult<Vec<_>>>()?;
    let functions = program
        .functions
        .iter()
        .zip(&signatures)
        .map(|(function, signature)| lift_function(function, signature, &signatures, &table))
        .collect::<DiagnosticResult<Vec<_>>>()?;

    let type_table_digest = table.digest();
    let aggregate_layout_digest = table.aggregate_layout_digest();
    Ok(ProgramIrV2 {
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: program.snapshot_id,
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest,
        aggregate_layout_digest,
        type_table: table,
        functions,
        itables: Vec::new(),
        extern_imports: Vec::new(),
        lazy_functions: std::collections::BTreeMap::new(),
        exports: Default::default(),
        asm_units: Vec::new(),
    })
}

fn signature(function: &FunctionIr, table: &TypeTable) -> DiagnosticResult<Signature> {
    if function.params.len() > MAX_LOCAL_SLOTS {
        return Err(invalid(
            "E-LIFT-PARAM",
            "v1 function declares more parameters than v2 local slots",
        ));
    }
    let mut params = Vec::with_capacity(function.params.len());
    for param in &function.params {
        if *param == ValueType::Unit {
            return Err(invalid(
                "E-LIFT-PARAM",
                "v1 Unit parameters have no IR v2 representation",
            ));
        }
        params.push(type_id(*param, table));
    }
    let results = match function.return_type {
        ValueType::Unit => Vec::new(),
        other => vec![type_id(other, table)],
    };
    Ok(Signature { params, results })
}

fn collect_locals(
    function: &FunctionIr,
    table: &TypeTable,
) -> DiagnosticResult<Vec<Option<TypeId>>> {
    let mut locals: Vec<Option<TypeId>> = Vec::with_capacity(function.params.len());
    for param in &function.params {
        if *param == ValueType::Unit {
            return Err(invalid(
                "E-LIFT-PARAM",
                "v1 Unit parameters have no IR v2 representation",
            ));
        }
        locals.push(Some(type_id(*param, table)));
    }
    for block in &function.blocks {
        for instruction in &block.instructions {
            let Instruction::Local(slot, ty) = instruction else {
                continue;
            };
            if *slot >= MAX_LOCAL_SLOTS {
                return Err(invalid(
                    "E-LIFT-LOCAL",
                    format!("v1 local slot {slot} exceeds the {MAX_LOCAL_SLOTS}-slot limit"),
                ));
            }
            if *ty == ValueType::Unit {
                return Err(invalid(
                    "E-LIFT-LOCAL",
                    "v1 Unit locals have no IR v2 representation",
                ));
            }
            if *slot >= locals.len() {
                locals.resize(slot + 1, None);
            }
            if locals[*slot].replace(type_id(*ty, table)).is_some() {
                return Err(invalid(
                    "E-LIFT-LOCAL",
                    format!("v1 local slot {slot} is declared more than once"),
                ));
            }
        }
    }
    Ok(locals)
}

fn lift_function(
    function: &FunctionIr,
    signature: &Signature,
    signatures: &[Signature],
    table: &TypeTable,
) -> DiagnosticResult<FunctionIrV2> {
    let locals = collect_locals(function, table)?;
    let mut blocks = Vec::with_capacity(function.blocks.len());
    for block in &function.blocks {
        let compare_types =
            stack::infer_compare_types(&block.instructions, &locals, signatures, table)?;
        let instructions = block
            .instructions
            .iter()
            .zip(&compare_types)
            .map(|(instruction, compare_ty)| lift_instruction(instruction, *compare_ty, table))
            .collect::<DiagnosticResult<Vec<_>>>()?;
        blocks.push(BlockIrV2 {
            instructions,
            terminator: lift_terminator(block.terminator, &signature.results),
        });
    }
    Ok(FunctionIrV2 {
        name: function.name.clone(),
        params: signature.params.clone(),
        results: signature.results.clone(),
        entry: function.entry,
        blocks,
    })
}

fn lift_instruction(
    instruction: &Instruction,
    compare_ty: Option<TypeId>,
    table: &TypeTable,
) -> DiagnosticResult<InstructionV2> {
    Ok(match instruction {
        Instruction::ConstI32(value) => InstructionV2::ConstInt {
            ty: table.i32_id(),
            // The canonical v2 encoding sign-extends the i32 value; the v2 VM truncates
            // to the declared 32-bit width, so the bit pattern is unchanged.
            bits: (*value as i64) as u64,
        },
        Instruction::ConstBool(value) => InstructionV2::ConstBool(*value),
        Instruction::Local(slot, ty) => InstructionV2::Local(*slot, type_id(*ty, table)),
        Instruction::LoadLocal(slot) => InstructionV2::LoadLocal(*slot),
        Instruction::StoreLocal(slot) => InstructionV2::StoreLocal(*slot),
        Instruction::I32Op { op, overflow } => InstructionV2::IntOpAt {
            ty: table.i32_id(),
            op: int_op(*op),
            overflow: overflow_mode(*overflow),
            source: synthetic_span(),
        },
        Instruction::I32OpAt {
            op,
            overflow,
            source,
        } => InstructionV2::IntOpAt {
            ty: table.i32_id(),
            op: int_op(*op),
            overflow: overflow_mode(*overflow),
            source: source.clone(),
        },
        Instruction::Compare(op) => InstructionV2::CompareAt {
            ty: compare_ty.ok_or_else(|| {
                invalid("E-LIFT-STACK", "v1 Compare has no recoverable operand type")
            })?,
            op: compare_op(*op),
            source: synthetic_span(),
        },
        Instruction::Not => InstructionV2::Not,
        Instruction::Call { function } => InstructionV2::CallDirect {
            function: *function,
        },
        Instruction::Drop => InstructionV2::Drop,
    })
}

fn lift_terminator(terminator: Terminator, results: &[TypeId]) -> TerminatorV2 {
    match terminator {
        Terminator::Return => TerminatorV2::Return {
            count: results.len(),
        },
        Terminator::Jump { target } => TerminatorV2::Jump { target },
        Terminator::Branch { if_true, if_false } => TerminatorV2::Branch { if_true, if_false },
    }
}

fn type_id(ty: ValueType, table: &TypeTable) -> TypeId {
    match ty {
        ValueType::I32 => table.i32_id(),
        ValueType::Bool => table.bool_id(),
        ValueType::Unit => table.unit_id(),
    }
}

fn int_op(op: I32Op) -> IntOp {
    match op {
        I32Op::Add => IntOp::Add,
        I32Op::Sub => IntOp::Sub,
        I32Op::Mul => IntOp::Mul,
        I32Op::Div => IntOp::Div,
        I32Op::Rem => IntOp::Rem,
        I32Op::Neg => IntOp::Neg,
    }
}

fn compare_op(op: CompareOp) -> CompareOpV2 {
    match op {
        CompareOp::Eq => CompareOpV2::Eq,
        CompareOp::Ne => CompareOpV2::Ne,
        CompareOp::Lt => CompareOpV2::Lt,
        CompareOp::Le => CompareOpV2::Le,
        CompareOp::Gt => CompareOpV2::Gt,
        CompareOp::Ge => CompareOpV2::Ge,
    }
}

fn overflow_mode(overflow: Overflow) -> OverflowMode {
    match overflow {
        Overflow::Checked => OverflowMode::Checked,
        Overflow::Wrapping => OverflowMode::Wrapping,
    }
}

fn synthetic_span() -> SourceSpan {
    SourceSpan {
        file: SYNTHETIC_FILE.to_owned(),
        start: 0,
        end: 0,
    }
}

pub(super) fn invalid(code: &str, message: impl Into<String>) -> Box<Diagnostic> {
    Diagnostic::project_config(
        code,
        message,
        "produce a v1 IR program accepted by verify_ir before lifting it to IR v2",
    )
}

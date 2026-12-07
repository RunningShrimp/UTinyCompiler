//! Linear operand-stack inference for the v1 -> v2 lifter.
//!
//! v1 `Compare` does not carry its operand type, while v2 `CompareAt` requires one.
//! A verified v1 block starts and ends with an empty operand stack, so the operand type
//! can be recovered by replaying the block's instructions. The same replay rejects
//! malformed input with a structured `E-LIFT-STACK` diagnostic instead of panicking.

use utiny_core::diagnostic::DiagnosticResult;

use crate::v2::{TypeId, TypeTable};
use crate::{CompareOp, I32Op, Instruction};

use super::{Signature, invalid};

struct Stack {
    entries: Vec<TypeId>,
}

impl Stack {
    fn push(&mut self, ty: TypeId) {
        self.entries.push(ty);
    }

    fn pop(&mut self, context: &str) -> DiagnosticResult<TypeId> {
        self.entries.pop().ok_or_else(|| {
            invalid(
                "E-LIFT-STACK",
                format!("v1 operand stack underflows while lowering {context}"),
            )
        })
    }

    fn pop_expect(&mut self, expected: TypeId, context: &str) -> DiagnosticResult<()> {
        let actual = self.pop(context)?;
        if actual != expected {
            return Err(invalid(
                "E-LIFT-STACK",
                format!("v1 {context} operand type does not match the declared v1 type"),
            ));
        }
        Ok(())
    }
}

/// Replays one v1 block and returns, per instruction, the operand type of `Compare`
/// (or `None` for every other instruction).
pub(super) fn infer_compare_types(
    instructions: &[Instruction],
    locals: &[Option<TypeId>],
    signatures: &[Signature],
    table: &TypeTable,
) -> DiagnosticResult<Vec<Option<TypeId>>> {
    let mut stack = Stack {
        entries: Vec::new(),
    };
    let mut inferred = Vec::with_capacity(instructions.len());
    for instruction in instructions {
        let compare_ty = match instruction {
            Instruction::ConstI32(_) => {
                stack.push(table.i32_id());
                None
            }
            Instruction::ConstBool(_) => {
                stack.push(table.bool_id());
                None
            }
            // A declaration; `collect_locals` has already recorded its type.
            Instruction::Local(_, _) => None,
            Instruction::LoadLocal(slot) => {
                stack.push(local_type(locals, *slot)?);
                None
            }
            Instruction::StoreLocal(slot) => {
                stack.pop_expect(local_type(locals, *slot)?, "StoreLocal")?;
                None
            }
            Instruction::I32Op { op, .. } | Instruction::I32OpAt { op, .. } => {
                stack.pop_expect(table.i32_id(), "I32Op")?;
                if *op != I32Op::Neg {
                    stack.pop_expect(table.i32_id(), "I32Op")?;
                }
                stack.push(table.i32_id());
                None
            }
            Instruction::Compare(op) => {
                let right = stack.pop("Compare")?;
                let left = stack.pop("Compare")?;
                if left != right {
                    return Err(invalid(
                        "E-LIFT-STACK",
                        "v1 Compare operands have different types",
                    ));
                }
                if !matches!(op, CompareOp::Eq | CompareOp::Ne) && right != table.i32_id() {
                    return Err(invalid(
                        "E-LIFT-COMPARE",
                        "v2 ordering comparisons only support i32 operands",
                    ));
                }
                stack.push(table.bool_id());
                Some(right)
            }
            Instruction::Not => {
                stack.pop_expect(table.bool_id(), "Not")?;
                stack.push(table.bool_id());
                None
            }
            Instruction::Call { function } => {
                let signature = signatures.get(*function).ok_or_else(|| {
                    invalid(
                        "E-LIFT-CALL",
                        format!("v1 Call refers to missing function index {function}"),
                    )
                })?;
                for expected in signature.params.iter().rev() {
                    stack.pop_expect(*expected, "Call")?;
                }
                for result in &signature.results {
                    stack.push(*result);
                }
                None
            }
            Instruction::Drop => {
                stack.pop("Drop")?;
                None
            }
        };
        inferred.push(compare_ty);
    }
    Ok(inferred)
}

fn local_type(locals: &[Option<TypeId>], slot: usize) -> DiagnosticResult<TypeId> {
    locals.get(slot).copied().flatten().ok_or_else(|| {
        invalid(
            "E-LIFT-LOCAL",
            format!("v1 local slot {slot} is used before it is declared"),
        )
    })
}

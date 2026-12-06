use super::stack::{pop_bounds_index, pop_i64_int};
use super::state::VmState;
use super::*;

pub(super) fn step_string(
    _verified: &VerifiedIrV2,
    st: &mut VmState,
    inst: &InstructionV2,
) -> DiagnosticResult<()> {
    let VmState { stack, limits, .. } = st;
    match inst {
        InstructionV2::StringLen => {
            let VmValue::String { bytes } = stack.pop().expect("stack") else {
                unreachable!()
            };
            stack.push(VmValue::Int {
                width: IntWidth::I64,
                signed: true,
                bits: bytes.len() as u64,
            });
        }
        InstructionV2::StringIndexAt { source } => {
            let idx_val = stack.pop().expect("stack");
            let VmValue::String { bytes } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let idx = pop_bounds_index(idx_val, bytes.len(), "E-VM-STRING-BOUNDS", source)?;
            stack.push(VmValue::Int {
                width: IntWidth::I8,
                signed: false,
                bits: u64::from(bytes[idx]),
            });
        }
        InstructionV2::StringSliceAt { source } => {
            let high_i = pop_i64_int(stack.pop().expect("stack"));
            let low_i = pop_i64_int(stack.pop().expect("stack"));
            let VmValue::String { bytes } = stack.pop().expect("stack") else {
                unreachable!()
            };
            if low_i < 0 || high_i < low_i || (high_i as u64) > (bytes.len() as u64) {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-STRING-BOUNDS",
                    format!(
                        "string slice [{low_i}:{high_i}] out of range for length {}",
                        bytes.len()
                    ),
                    "ensure 0 <= low <= high <= len(s)",
                    Some(source),
                ));
            }
            stack.push(VmValue::String {
                bytes: bytes[low_i as usize..high_i as usize].to_vec(),
            });
        }
        InstructionV2::StringConcatAt { source } => {
            let VmValue::String { bytes: rhs } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let VmValue::String { mut bytes } = stack.pop().expect("stack") else {
                unreachable!()
            };
            if bytes.len().saturating_add(rhs.len()) > limits.max_memory_bytes {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-MEMORY-BUDGET",
                    "string concatenation exceeds max_memory_bytes",
                    "reduce string size",
                    Some(source),
                ));
            }
            bytes.extend_from_slice(&rhs);
            stack.push(VmValue::String { bytes });
        }
        _ => unreachable!("string dispatch"),
    }
    Ok(())
}

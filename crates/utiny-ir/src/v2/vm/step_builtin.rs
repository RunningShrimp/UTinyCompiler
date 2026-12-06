use super::stack::pop_i64_int;
use super::state::VmState;
use super::step_builtin_text::step_builtin_text;
use super::*;

pub(super) fn step_builtin(
    _verified: &VerifiedIrV2,
    st: &mut VmState,
    inst: &InstructionV2,
) -> DiagnosticResult<()> {
    let VmState {
        mem,
        stdout_buf,
        stderr_buf,
        stack,
        limits,
        ..
    } = st;
    match inst {
        InstructionV2::BuiltinAt { op, source, .. } => match op {
            StdlibBuiltinOp::WriteStdoutByte => {
                let b = pop_i64_int(stack.pop().expect("stack")) as u8;
                if stdout_buf.len() + 1 > limits.max_output_bytes {
                    return Err(Diagnostic::runtime_fault(
                        "E-VM-OUTPUT-BUDGET",
                        "stdout buffer exceeded max_output_bytes",
                        "reduce output volume or increase max_output_bytes",
                        Some(source),
                    ));
                }
                stdout_buf.push(b);
                stack.push(VmValue::Int {
                    width: IntWidth::I32,
                    signed: true,
                    bits: u64::from(b),
                });
            }
            StdlibBuiltinOp::WriteStdoutStr => {
                let VmValue::String { bytes } = stack.pop().expect("stack") else {
                    unreachable!()
                };
                if stdout_buf.len().saturating_add(bytes.len()) > limits.max_output_bytes {
                    return Err(Diagnostic::runtime_fault(
                        "E-VM-OUTPUT-BUDGET",
                        "stdout buffer exceeded max_output_bytes",
                        "reduce output volume or increase max_output_bytes",
                        Some(source),
                    ));
                }
                let n = bytes.len() as u64;
                stdout_buf.extend_from_slice(&bytes);
                stack.push(VmValue::Int {
                    width: IntWidth::I64,
                    signed: true,
                    bits: n,
                });
            }
            StdlibBuiltinOp::WriteStderrStr => {
                let VmValue::String { bytes } = stack.pop().expect("stack") else {
                    unreachable!()
                };
                if stderr_buf.len().saturating_add(bytes.len()) > limits.max_output_bytes {
                    return Err(Diagnostic::runtime_fault(
                        "E-VM-OUTPUT-BUDGET",
                        "stderr buffer exceeded max_output_bytes",
                        "reduce output volume or increase max_output_bytes",
                        Some(source),
                    ));
                }
                let n = bytes.len() as u64;
                stderr_buf.extend_from_slice(&bytes);
                stack.push(VmValue::Int {
                    width: IntWidth::I64,
                    signed: true,
                    bits: n,
                });
            }
            StdlibBuiltinOp::AllocBytes => {
                let sz = pop_i64_int(stack.pop().expect("stack"));
                let handle = if sz <= 0 {
                    mem.alloc(1, 8, AllocKind::Heap, false, source)?
                } else {
                    mem.alloc(sz as usize, 8, AllocKind::Heap, false, source)?
                };
                stack.push(VmValue::Pointer { handle });
            }
            StdlibBuiltinOp::ReallocBytes => {
                let new_sz = pop_i64_int(stack.pop().expect("stack")).max(1) as usize;
                let VmValue::Pointer { handle: old } = stack.pop().expect("stack") else {
                    unreachable!()
                };
                let new_h = mem.alloc(new_sz, 8, AllocKind::Heap, false, source)?;
                if !old.is_null() {
                    let old_sz = mem.check_live(old, source)?.size;
                    let copy_len = old_sz.min(new_sz);
                    if copy_len > 0 {
                        mem.copy_within_or_between(new_h, old, copy_len, source)?;
                    }
                    mem.free(old, source)?;
                }
                stack.push(VmValue::Pointer { handle: new_h });
            }
            StdlibBuiltinOp::FreeBytes => {
                let VmValue::Pointer { handle } = stack.pop().expect("stack") else {
                    unreachable!()
                };
                mem.free(handle, source)?;
            }
            StdlibBuiltinOp::MemCopy => {
                let n = pop_i64_int(stack.pop().expect("stack"));
                let VmValue::Pointer { handle: src } = stack.pop().expect("stack") else {
                    unreachable!()
                };
                let VmValue::Pointer { handle: dst } = stack.pop().expect("stack") else {
                    unreachable!()
                };
                if n > 0 {
                    mem.copy_within_or_between(dst, src, n as usize, source)?;
                }
                stack.push(VmValue::Pointer { handle: dst });
            }
            StdlibBuiltinOp::MathSqrt
            | StdlibBuiltinOp::MathFloor
            | StdlibBuiltinOp::MathCeil
            | StdlibBuiltinOp::MathFabs
            | StdlibBuiltinOp::MathSin
            | StdlibBuiltinOp::MathCos
            | StdlibBuiltinOp::MathLog
            | StdlibBuiltinOp::MathExp
            | StdlibBuiltinOp::MathTan
            | StdlibBuiltinOp::MathRound
            | StdlibBuiltinOp::MathTrunc => {
                let VmValue::Float64 { bits } = stack.pop().expect("stack") else {
                    unreachable!()
                };
                let x = f64::from_bits(bits);
                let y = match op {
                    StdlibBuiltinOp::MathSqrt => x.sqrt(),
                    StdlibBuiltinOp::MathFloor => x.floor(),
                    StdlibBuiltinOp::MathCeil => x.ceil(),
                    StdlibBuiltinOp::MathFabs => x.abs(),
                    StdlibBuiltinOp::MathSin => x.sin(),
                    StdlibBuiltinOp::MathCos => x.cos(),
                    StdlibBuiltinOp::MathLog => x.ln(),
                    StdlibBuiltinOp::MathExp => x.exp(),
                    StdlibBuiltinOp::MathTan => x.tan(),
                    StdlibBuiltinOp::MathRound => x.round(),
                    StdlibBuiltinOp::MathTrunc => x.trunc(),
                    _ => unreachable!(),
                };
                stack.push(VmValue::Float64 {
                    bits: canonicalize_f64(y),
                });
            }
            StdlibBuiltinOp::MathPow | StdlibBuiltinOp::MathFmod | StdlibBuiltinOp::MathAtan2 => {
                let VmValue::Float64 { bits: rb } = stack.pop().expect("stack") else {
                    unreachable!()
                };
                let VmValue::Float64 { bits: lb } = stack.pop().expect("stack") else {
                    unreachable!()
                };
                let (a, b) = (f64::from_bits(lb), f64::from_bits(rb));
                let y = match op {
                    StdlibBuiltinOp::MathPow => a.powf(b),
                    StdlibBuiltinOp::MathFmod => a % b,
                    StdlibBuiltinOp::MathAtan2 => a.atan2(b),
                    _ => unreachable!(),
                };
                stack.push(VmValue::Float64 {
                    bits: canonicalize_f64(y),
                });
            }
            _ => step_builtin_text(op, stack)?,
        },
        _ => unreachable!("builtin dispatch"),
    }
    Ok(())
}

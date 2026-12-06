use super::diag::{int_fault_diag, to_num_cmp, to_num_float_op, to_num_int_op};
use super::numeric_cast::eval_cast;
use super::numeric_complex::eval_complex_inst;
use super::state::VmState;
use super::value_eq::vm_values_equal;
use super::*;

pub(super) fn step_numeric(
    verified: &VerifiedIrV2,
    st: &mut VmState,
    inst: &InstructionV2,
) -> DiagnosticResult<()> {
    let program = verified.program();
    let table = &program.type_table;
    let VmState { mem, stack, .. } = st;
    match inst {
        InstructionV2::IntOpAt {
            ty,
            op,
            overflow,
            source,
        } => {
            let TypeKind::Int { width, signed } = *table.get(*ty).expect("verified ty") else {
                unreachable!()
            };
            let policy = match overflow {
                OverflowMode::Checked => IntOverflowPolicy::C11SignedChecked,
                OverflowMode::UnsignedWrap => IntOverflowPolicy::C11UnsignedWrap,
                OverflowMode::Wrapping => IntOverflowPolicy::GoWrapping,
            };
            let (lhs_bits, rhs_bits) = match op {
                IntOp::Neg | IntOp::BitNot => {
                    let VmValue::Int { bits, .. } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    (bits, 0)
                }
                IntOp::Shl | IntOp::Shr => {
                    let VmValue::Int {
                        width: rw,
                        signed: rs,
                        bits: rb,
                    } = stack.pop().expect("stack")
                    else {
                        unreachable!()
                    };
                    let VmValue::Int { bits: lb, .. } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let shift_i64: u64 = if rs {
                        sign_extend(rb, rw.bits()) as u64
                    } else {
                        truncate_bits(rb, rw.bits()).min(64)
                    };
                    (lb, shift_i64)
                }
                _ => {
                    let VmValue::Int { bits: rb, .. } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let VmValue::Int { bits: lb, .. } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    (lb, rb)
                }
            };
            let res = eval_int_op(
                width.bits(),
                signed,
                to_num_int_op(*op),
                policy,
                lhs_bits,
                rhs_bits,
            )
            .map_err(|fault| int_fault_diag(fault, source))?;
            stack.push(VmValue::Int {
                width,
                signed,
                bits: res,
            });
        }
        InstructionV2::FloatOpAt { ty, op, .. } => match *table.get(*ty).expect("verified ty") {
            TypeKind::Float {
                width: FloatWidth::F32,
            } => {
                let (l, r) = if *op == FloatOp::Neg {
                    let VmValue::Float32 { bits } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    (bits, 0)
                } else {
                    let VmValue::Float32 { bits: rb } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let VmValue::Float32 { bits: lb } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    (lb, rb)
                };
                stack.push(VmValue::Float32 {
                    bits: eval_f32_op(to_num_float_op(*op), l, r),
                });
            }
            TypeKind::Float {
                width: FloatWidth::F64,
            } => {
                let (l, r) = if *op == FloatOp::Neg {
                    let VmValue::Float64 { bits } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    (bits, 0)
                } else {
                    let VmValue::Float64 { bits: rb } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let VmValue::Float64 { bits: lb } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    (lb, rb)
                };
                stack.push(VmValue::Float64 {
                    bits: eval_f64_op(to_num_float_op(*op), l, r),
                });
            }
            _ => unreachable!(),
        },
        InstructionV2::ComplexOpAt { ty, op, .. } => {
            let TypeKind::Complex { elem } = *table.get(*ty).expect("verified ty") else {
                unreachable!()
            };
            eval_complex_inst(elem, *op, stack);
        }
        InstructionV2::CompareAt { ty, op, source } => {
            let rhs = stack.pop().expect("stack");
            let lhs = stack.pop().expect("stack");
            let res = match op {
                CompareOpV2::Eq => vm_values_equal(&lhs, &rhs),
                CompareOpV2::Ne => !vm_values_equal(&lhs, &rhs),
                _ => {
                    let cmp = to_num_cmp(*op);
                    let resolved = table.unwrap_named(*ty);
                    match (table.get(resolved).expect("verified ty"), lhs, rhs) {
                        (
                            TypeKind::Int { width, signed },
                            VmValue::Int { bits: l, .. },
                            VmValue::Int { bits: r, .. },
                        ) => eval_int_cmp(width.bits(), *signed, cmp, l, r),
                        (
                            TypeKind::Float {
                                width: FloatWidth::F32,
                            },
                            VmValue::Float32 { bits: l },
                            VmValue::Float32 { bits: r },
                        ) => eval_f32_cmp(cmp, l, r),
                        (
                            TypeKind::Float {
                                width: FloatWidth::F64,
                            },
                            VmValue::Float64 { bits: l },
                            VmValue::Float64 { bits: r },
                        ) => eval_f64_cmp(cmp, l, r),
                        (
                            TypeKind::String,
                            VmValue::String { bytes: l },
                            VmValue::String { bytes: r },
                        ) => match op {
                            CompareOpV2::Lt => l < r,
                            CompareOpV2::Le => l <= r,
                            CompareOpV2::Gt => l > r,
                            CompareOpV2::Ge => l >= r,
                            _ => unreachable!(),
                        },
                        (
                            TypeKind::Pointer { .. },
                            VmValue::Pointer { handle: l },
                            VmValue::Pointer { handle: r },
                        ) => {
                            let diff = mem.ptr_diff_bytes(l, r, source)?;
                            match op {
                                CompareOpV2::Lt => diff < 0,
                                CompareOpV2::Le => diff <= 0,
                                CompareOpV2::Gt => diff > 0,
                                CompareOpV2::Ge => diff >= 0,
                                _ => unreachable!(),
                            }
                        }
                        _ => unreachable!(),
                    }
                }
            };
            stack.push(VmValue::Bool { value: res });
        }
        InstructionV2::Not => {
            let VmValue::Bool { value } = stack.pop().expect("stack") else {
                unreachable!()
            };
            stack.push(VmValue::Bool { value: !value });
        }
        InstructionV2::CastAt {
            to, mode, source, ..
        } => {
            let val = stack.pop().expect("stack");
            let to_kind = table.get(*to).expect("verified to");
            let converted = eval_cast(table, &mut *mem, val, to_kind, *mode, source)?;
            stack.push(converted);
        }
        _ => unreachable!("numeric dispatch"),
    }
    Ok(())
}

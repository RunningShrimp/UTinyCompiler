use super::diag::to_num_complex_op;
use super::*;

pub(super) fn eval_complex_inst(elem: FloatWidth, op: ComplexOp, stack: &mut Vec<VmValue>) {
    match (elem, op) {
        (FloatWidth::F32, ComplexOp::Make) => {
            let VmValue::Float32 { bits: im } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let VmValue::Float32 { bits: re } = stack.pop().expect("stack") else {
                unreachable!()
            };
            stack.push(VmValue::Complex64 {
                re_bits: re,
                im_bits: im,
            });
        }
        (FloatWidth::F64, ComplexOp::Make) => {
            let VmValue::Float64 { bits: im } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let VmValue::Float64 { bits: re } = stack.pop().expect("stack") else {
                unreachable!()
            };
            stack.push(VmValue::Complex128 {
                re_bits: re,
                im_bits: im,
            });
        }
        (FloatWidth::F32, ComplexOp::Real) => {
            let VmValue::Complex64 { re_bits, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            stack.push(VmValue::Float32 { bits: re_bits });
        }
        (FloatWidth::F32, ComplexOp::Imag) => {
            let VmValue::Complex64 { im_bits, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            stack.push(VmValue::Float32 { bits: im_bits });
        }
        (FloatWidth::F64, ComplexOp::Real) => {
            let VmValue::Complex128 { re_bits, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            stack.push(VmValue::Float64 { bits: re_bits });
        }
        (FloatWidth::F64, ComplexOp::Imag) => {
            let VmValue::Complex128 { im_bits, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            stack.push(VmValue::Float64 { bits: im_bits });
        }
        (FloatWidth::F32, ComplexOp::Neg) => {
            let VmValue::Complex64 { re_bits, im_bits } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let (re, im) = eval_complex64_op(NumericComplexOp::Neg, (re_bits, im_bits), (0, 0));
            stack.push(VmValue::Complex64 {
                re_bits: re,
                im_bits: im,
            });
        }
        (FloatWidth::F64, ComplexOp::Neg) => {
            let VmValue::Complex128 { re_bits, im_bits } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let (re, im) = eval_complex128_op(NumericComplexOp::Neg, (re_bits, im_bits), (0, 0));
            stack.push(VmValue::Complex128 {
                re_bits: re,
                im_bits: im,
            });
        }
        (FloatWidth::F32, op) => {
            let VmValue::Complex64 {
                re_bits: rr,
                im_bits: ri,
            } = stack.pop().expect("stack")
            else {
                unreachable!()
            };
            let VmValue::Complex64 {
                re_bits: lr,
                im_bits: li,
            } = stack.pop().expect("stack")
            else {
                unreachable!()
            };
            let (re, im) = eval_complex64_op(to_num_complex_op(op), (lr, li), (rr, ri));
            stack.push(VmValue::Complex64 {
                re_bits: re,
                im_bits: im,
            });
        }
        (FloatWidth::F64, op) => {
            let VmValue::Complex128 {
                re_bits: rr,
                im_bits: ri,
            } = stack.pop().expect("stack")
            else {
                unreachable!()
            };
            let VmValue::Complex128 {
                re_bits: lr,
                im_bits: li,
            } = stack.pop().expect("stack")
            else {
                unreachable!()
            };
            let (re, im) = eval_complex128_op(to_num_complex_op(op), (lr, li), (rr, ri));
            stack.push(VmValue::Complex128 {
                re_bits: re,
                im_bits: im,
            });
        }
    }
}

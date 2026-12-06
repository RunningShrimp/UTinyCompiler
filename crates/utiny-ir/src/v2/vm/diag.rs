use super::*;

pub(super) fn int_fault_diag(fault: IntFault, source: &SourceSpan) -> Box<Diagnostic> {
    match fault {
        IntFault::DivideByZero => Diagnostic::runtime_fault(
            "E-VM-DIVIDE-BY-ZERO",
            "integer division or remainder by zero",
            "use a nonzero divisor",
            Some(source),
        ),
        IntFault::Overflow => Diagnostic::runtime_fault(
            "E-VM-OVERFLOW",
            "signed integer operation overflowed",
            "use operands whose result fits in the target signed integer width",
            Some(source),
        ),
        IntFault::ShiftOverflow => Diagnostic::runtime_fault(
            "E-VM-SHIFT-OVERFLOW",
            "shift count is negative or >= operand bit width",
            "use a shift count in 0..bit_width",
            Some(source),
        ),
        IntFault::NegativeShift => Diagnostic::runtime_fault(
            "E-VM-NEGATIVE-SHIFT",
            "shift count cannot be negative",
            "use a non-negative shift count",
            Some(source),
        ),
    }
}

pub(super) fn to_num_int_op(op: IntOp) -> NumericIntOp {
    match op {
        IntOp::Add => NumericIntOp::Add,
        IntOp::Sub => NumericIntOp::Sub,
        IntOp::Mul => NumericIntOp::Mul,
        IntOp::Div => NumericIntOp::Div,
        IntOp::Rem => NumericIntOp::Rem,
        IntOp::Neg => NumericIntOp::Neg,
        IntOp::BitAnd => NumericIntOp::BitAnd,
        IntOp::BitOr => NumericIntOp::BitOr,
        IntOp::BitXor => NumericIntOp::BitXor,
        IntOp::BitNot => NumericIntOp::BitNot,
        IntOp::Shl => NumericIntOp::Shl,
        IntOp::Shr => NumericIntOp::Shr,
    }
}

pub(super) fn to_num_float_op(op: FloatOp) -> NumericFloatOp {
    match op {
        FloatOp::Add => NumericFloatOp::Add,
        FloatOp::Sub => NumericFloatOp::Sub,
        FloatOp::Mul => NumericFloatOp::Mul,
        FloatOp::Div => NumericFloatOp::Div,
        FloatOp::Neg => NumericFloatOp::Neg,
    }
}

pub(super) fn to_num_complex_op(op: ComplexOp) -> NumericComplexOp {
    match op {
        ComplexOp::Add => NumericComplexOp::Add,
        ComplexOp::Sub => NumericComplexOp::Sub,
        ComplexOp::Mul => NumericComplexOp::Mul,
        ComplexOp::Div => NumericComplexOp::Div,
        ComplexOp::Neg => NumericComplexOp::Neg,
        _ => unreachable!(),
    }
}

pub(super) fn to_num_cmp(op: CompareOpV2) -> NumericCmp {
    match op {
        CompareOpV2::Eq => NumericCmp::Eq,
        CompareOpV2::Ne => NumericCmp::Ne,
        CompareOpV2::Lt => NumericCmp::Lt,
        CompareOpV2::Le => NumericCmp::Le,
        CompareOpV2::Gt => NumericCmp::Gt,
        CompareOpV2::Ge => NumericCmp::Ge,
    }
}

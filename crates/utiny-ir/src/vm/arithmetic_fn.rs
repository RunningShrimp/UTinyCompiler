use super::*;

pub(super) fn arithmetic(
    stack: &mut Vec<Value>,
    op: I32Op,
    overflow: Overflow,
    source: Option<&SourceSpan>,
) -> DiagnosticResult<()> {
    let right = int(pop(stack));
    let left = if op == I32Op::Neg { 0 } else { int(pop(stack)) };
    if right == 0 && matches!(op, I32Op::Div | I32Op::Rem) {
        return Err(Diagnostic::runtime_fault(
            "E-VM-DIVIDE-BY-ZERO",
            "integer division or remainder by zero",
            "use a nonzero divisor",
            source,
        ));
    }
    let value = match (overflow, op) {
        (Overflow::Checked, I32Op::Add) => left.checked_add(right),
        (Overflow::Checked, I32Op::Sub | I32Op::Neg) => left.checked_sub(right),
        (Overflow::Checked, I32Op::Mul) => left.checked_mul(right),
        (Overflow::Checked, I32Op::Div) => left.checked_div(right),
        (Overflow::Checked, I32Op::Rem) => left.checked_rem(right),
        (Overflow::Wrapping, I32Op::Add) => Some(left.wrapping_add(right)),
        (Overflow::Wrapping, I32Op::Sub | I32Op::Neg) => Some(left.wrapping_sub(right)),
        (Overflow::Wrapping, I32Op::Mul) => Some(left.wrapping_mul(right)),
        (Overflow::Wrapping, I32Op::Div) => Some(left.wrapping_div(right)),
        (Overflow::Wrapping, I32Op::Rem) => Some(left.wrapping_rem(right)),
    }
    .ok_or_else(|| {
        Diagnostic::runtime_fault(
            "E-VM-OVERFLOW",
            "integer operation overflowed",
            "use operands with a result representable as i32",
            source,
        )
    })?;
    stack.push(Value::I32(value));
    Ok(())
}

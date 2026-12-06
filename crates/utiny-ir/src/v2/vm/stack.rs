use super::*;

pub(super) fn pop_i64_int(val: VmValue) -> i64 {
    let VmValue::Int {
        width,
        signed,
        bits,
    } = val
    else {
        unreachable!("verified integer operand")
    };
    if signed {
        sign_extend(bits, width.bits())
    } else {
        truncate_bits(bits, width.bits()) as i64
    }
}

pub(super) fn pop_bounds_index(
    val: VmValue,
    len: usize,
    code: &str,
    source: &SourceSpan,
) -> DiagnosticResult<usize> {
    let VmValue::Int {
        width,
        signed,
        bits,
    } = val
    else {
        unreachable!("verified integer index")
    };
    let oob = || {
        Diagnostic::runtime_fault(
            code,
            format!("index out of bounds for length {len}"),
            "ensure index satisfies 0 <= index < length",
            Some(source),
        )
    };
    if signed {
        let idx = sign_extend(bits, width.bits());
        if idx < 0 || (idx as u64) >= (len as u64) {
            return Err(oob());
        }
        Ok(idx as usize)
    } else {
        let idx = truncate_bits(bits, width.bits());
        if idx >= (len as u64) {
            return Err(oob());
        }
        Ok(idx as usize)
    }
}

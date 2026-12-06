//! Shared runtime diagnostics for the dynamic arena.

use crate::v2::bigint::BigIntError;
use utiny_core::diagnostic::{Diagnostic, SourceSpan};

pub(super) fn dyn_type_err(msg: &str, source: &SourceSpan) -> Box<Diagnostic> {
    Diagnostic::runtime_fault(
        "E-VM-DYN-TYPE",
        msg,
        "ensure dynamic values match the expected runtime types",
        Some(source),
    )
}

pub(super) fn div_zero_err(source: &SourceSpan) -> Box<Diagnostic> {
    Diagnostic::runtime_fault(
        "E-VM-DIVIDE-BY-ZERO",
        "division or modulo by zero",
        "ensure divisor is non-zero",
        Some(source),
    )
}

pub(super) fn bigint_err(err: BigIntError, source: &SourceSpan) -> Box<Diagnostic> {
    match err {
        BigIntError::DivisionByZero => div_zero_err(source),
        BigIntError::NegativeShift => Diagnostic::runtime_fault(
            "E-VM-NEGATIVE-SHIFT",
            "negative shift count",
            "use a non-negative shift count",
            Some(source),
        ),
        BigIntError::BudgetExceeded => Diagnostic::runtime_fault(
            "E-VM-MEMORY-BUDGET",
            "arbitrary-precision integer exceeds 65,536-bit budget",
            "reduce integer bit length",
            Some(source),
        ),
        BigIntError::InvalidLiteral => dyn_type_err("invalid integer literal", source),
    }
}

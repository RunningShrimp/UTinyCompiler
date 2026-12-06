//! Pure-`std` deterministic arbitrary-precision signed integer (`DetBigInt`, `ADR-017 §2.2`).
//!
//! Uses canonical sign-magnitude representation with little-endian base-`2^32` limbs,
//! zero leading zero limbs, non-negative zero, and hard `MAX_BIGINT_BITS = 65_536` cap.

use serde::{Deserialize, Serialize};

pub const MAX_BIGINT_BITS: usize = 65_536;
const MAX_LIMBS: usize = MAX_BIGINT_BITS / 32;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DetBigInt {
    neg: bool,
    /// Little-endian base-2^32 magnitude limbs, normalized (no trailing zero limbs).
    limbs: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BigIntError {
    BudgetExceeded,
    DivisionByZero,
    NegativeShift,
    InvalidLiteral,
}

mod addition;
mod bits;
mod comparison;
mod construction;
mod division;
mod formatting;
mod multiplication;
mod parsing;

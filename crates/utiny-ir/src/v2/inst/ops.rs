//! Block terminators and opcode enums for IR v2 (T12 split of the former
//! single-file inst.rs; review r2 decision 25).

use serde::{Deserialize, Serialize};

use super::program::ProgramIrV2;
use crate::v2::types::TypeId;
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TerminatorV2 {
    Return {
        count: usize,
    },
    Jump {
        target: usize,
    },
    Branch {
        if_true: usize,
        if_false: usize,
    },
    /// `asm goto` (AG-2): control may leave for any of `targets` (with
    /// `targets[i]` bound to the source label `labels[i]`, kept verbatim for
    /// the c11-emit rendering and for the IR digest) or fall through to
    /// `fallthrough`. The fallthrough block is the one the frontend continues
    /// in after the asm statement; it is not necessarily the physically next
    /// block in the function's block list.
    AsmGoto {
        targets: Vec<usize>,
        labels: Vec<String>,
        fallthrough: usize,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Neg,
    BitAnd,
    BitOr,
    BitXor,
    BitNot,
    Shl,
    Shr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FloatOp {
    Add,
    Sub,
    Mul,
    Div,
    Neg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComplexOp {
    Add,
    Sub,
    Mul,
    Div,
    Neg,
    Real,
    Imag,
    Make,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverflowMode {
    Checked,
    UnsignedWrap,
    Wrapping,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompareOpV2 {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CastMode {
    IntToInt,
    IntToFloat,
    FloatToIntC11,
    FloatToIntGo,
    FloatToFloat,
    ScalarToBool,
    BoolToInt,
    FloatToComplex,
    ComplexToComplex,
    PtrToPtr,
    PtrToInt,
    IntToPtr,
    BytesToString,
    StringToBytes,
    RunesToString,
    StringToRunes,
    RuneToString,
    /// C string literal decay: materialize the string value as an immutable
    /// global buffer and hand out its address (cpp lane StrLit -> char*).
    StrToPtr,
    ChanToDir,
}

/// One GNU inline-assembly operand (user ruling 2026-12-14, `c11-native/0.5`).
/// Output operands carry the lvalue's pointer on the stack, input operands
/// carry their value; the mid end treats every operand as an opaque barrier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AsmOperandV2 {
    /// Optional `[symbol]` operand name from the source.
    pub name: Option<String>,
    /// Constraint letters as written (for example `=r`, `+r`, `0`, `i`).
    pub constraint: String,
    /// IR type of the stack value backing the operand.
    pub ty: TypeId,
    /// True for output operands (stack slot holds a pointer).
    pub is_output: bool,
}

#[derive(Debug, Clone)]
pub struct VerifiedIrV2 {
    pub(crate) program: ProgramIrV2,
    pub(crate) local_counts: Vec<usize>,
    pub(crate) language_profile: String,
}

impl VerifiedIrV2 {
    pub fn program(&self) -> &ProgramIrV2 {
        &self.program
    }

    pub fn language_profile(&self) -> &str {
        &self.language_profile
    }

    /// Wrap a modified program copy with this verification context. Only the
    /// artifact side-table split uses it: the replacement keeps every
    /// main-table function and merely drops `lazy_functions`, so the cached
    /// per-function local counts stay valid.
    pub fn with_program(&self, program: ProgramIrV2) -> Self {
        Self {
            program,
            local_counts: self.local_counts.clone(),
            language_profile: self.language_profile.clone(),
        }
    }

    pub(crate) fn local_count(&self, function: usize) -> usize {
        self.local_counts[function]
    }
}

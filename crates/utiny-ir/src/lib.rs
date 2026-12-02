use serde::{Deserialize, Serialize};

use utiny_core::diagnostic::SourceSpan;

pub mod artifact;
pub mod v2;
mod verify;
pub mod vm;

pub use verify::{verify_ir, verify_ir_go0};
pub use vm::{RunLimits, RunOutcome, execute, execute_with_frame_limit};

pub const MAX_LOCAL_SLOTS: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueType {
    I32,
    Bool,
    Unit,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProgramIr {
    pub target: String,
    pub snapshot_id: String,
    pub functions: Vec<FunctionIr>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FunctionIr {
    pub name: String,
    pub params: Vec<ValueType>,
    pub return_type: ValueType,
    pub entry: usize,
    pub blocks: Vec<BlockIr>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlockIr {
    pub instructions: Vec<Instruction>,
    pub terminator: Terminator,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value")]
pub enum Instruction {
    ConstI32(i32),
    ConstBool(bool),
    Local(usize, ValueType),
    LoadLocal(usize),
    StoreLocal(usize),
    I32Op {
        op: I32Op,
        overflow: Overflow,
    },
    I32OpAt {
        op: I32Op,
        overflow: Overflow,
        source: SourceSpan,
    },
    Compare(CompareOp),
    Not,
    Call {
        function: usize,
    },
    Drop,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum Terminator {
    Return,
    Jump { target: usize },
    Branch { if_true: usize, if_false: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum I32Op {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Neg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Overflow {
    Checked,
    Wrapping,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CompareOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone)]
pub struct VerifiedIr {
    program: ProgramIr,
    local_counts: Vec<usize>,
}

impl VerifiedIr {
    pub fn program(&self) -> &ProgramIr {
        &self.program
    }

    pub(crate) fn local_count(&self, function: usize) -> usize {
        self.local_counts[function]
    }
}

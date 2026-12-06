use super::*;

/// An SSA virtual register (unique value name). Parameters occupy `Reg(0..n)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Reg(pub u32);

/// Minimal scalar type for the SSA pipeline (widened in later phases).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LirType {
    Bool,
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    F32,
    F64,
    Ptr,
}

/// Binary operator kinds (subset; extended as the pipeline grows).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BinOpKind {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    And,
    Or,
    Xor,
    Shl,
    Shr,
}

/// Unary operator kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnOpKind {
    Neg,
    Not,
}

/// Comparison operator kinds (result is a `Bool`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CmpOpKind {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

/// Explicit value conversions between scalar LIR types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CastKind {
    Trunc,
    Sext,
    Zext,
    Bitcast,
    IntToFloat,
    FloatToInt,
    FloatToFloat,
}

/// A single SSA instruction (each `dst` is a fresh SSA definition).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "inst", rename_all = "snake_case")]
pub enum LirInst {
    ConstInt {
        dst: Reg,
        ty: LirType,
        bits: u64,
    },
    ConstBool {
        dst: Reg,
        value: bool,
    },
    ConstFloat {
        dst: Reg,
        ty: LirType,
        bits: u64,
    },
    /// A stack slot of `size * count` bytes; `dst` is a `Ptr`.
    Alloca {
        dst: Reg,
        size: u64,
        count: Reg,
    },
    BinOp {
        dst: Reg,
        op: BinOpKind,
        ty: LirType,
        lhs: Reg,
        rhs: Reg,
        /// Trap when the result does not fit `ty` (checked overflow).
        checked: bool,
    },
    UnOp {
        dst: Reg,
        op: UnOpKind,
        ty: LirType,
        src: Reg,
        /// Trap when the result does not fit `ty` (checked overflow).
        checked: bool,
    },
    /// Comparison of two `ty` operands producing a `Bool` in `dst`.
    Cmp {
        dst: Reg,
        op: CmpOpKind,
        ty: LirType,
        lhs: Reg,
        rhs: Reg,
    },
    /// Explicit conversion of `src` from `from` to `to`.
    Cast {
        dst: Reg,
        kind: CastKind,
        from: LirType,
        to: LirType,
        src: Reg,
    },
    /// `dst = base + index * scale` byte address arithmetic; `dst` is a `Ptr`.
    Gep {
        dst: Reg,
        base: Reg,
        index: Reg,
        scale: u64,
    },
    /// `dst = (lhs - rhs) / scale` as an integer.
    PtrDiff {
        dst: Reg,
        ty: LirType,
        lhs: Reg,
        rhs: Reg,
        scale: u64,
    },
    Load {
        dst: Reg,
        ty: LirType,
        addr: Reg,
    },
    Store {
        ty: LirType,
        addr: Reg,
        src: Reg,
    },
    Call {
        dst: Option<Reg>,
        ty: Option<LirType>,
        callee: String,
        args: Vec<Reg>,
    },
    Phi {
        dst: Reg,
        ty: LirType,
        /// `(predecessor_block_id, incoming_reg)` pairs.
        incomings: Vec<(usize, Reg)>,
    },
}

/// Block terminator (exactly one per block).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LirTerminator {
    Jump(usize),
    Branch {
        cond: Reg,
        if_true: usize,
        if_false: usize,
    },
    Return(Vec<Reg>),
    /// Runtime fault: the backend decides how to abort, `code` names the reason.
    Trap {
        code: String,
    },
    Unreachable,
}

/// A basic block: a straight-line instruction sequence + one terminator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LirBlock {
    pub id: usize,
    pub insts: Vec<LirInst>,
    pub terminator: LirTerminator,
}

/// An SSA function: parameters `Reg(0..n)`, basic blocks, and an entry block id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LirFunction {
    pub name: String,
    pub params: Vec<LirType>,
    pub results: Vec<LirType>,
    pub entry: usize,
    pub blocks: Vec<LirBlock>,
}

impl LirFunction {
    /// The entry block (must exist).
    pub fn entry_block(&self) -> Option<&LirBlock> {
        self.blocks.iter().find(|b| b.id == self.entry)
    }

    pub(crate) fn block(&self, id: usize) -> Option<&LirBlock> {
        self.blocks.iter().find(|b| b.id == id)
    }
}

// ============================================================================
// verify_lir_ssa
// ============================================================================

impl LirInst {
    /// The SSA register this instruction defines (if any).
    pub(crate) fn def(&self) -> Option<Reg> {
        match self {
            LirInst::ConstInt { dst, .. }
            | LirInst::ConstBool { dst, .. }
            | LirInst::ConstFloat { dst, .. }
            | LirInst::Alloca { dst, .. }
            | LirInst::BinOp { dst, .. }
            | LirInst::UnOp { dst, .. }
            | LirInst::Cmp { dst, .. }
            | LirInst::Cast { dst, .. }
            | LirInst::Gep { dst, .. }
            | LirInst::PtrDiff { dst, .. }
            | LirInst::Load { dst, .. }
            | LirInst::Phi { dst, .. } => Some(*dst),
            LirInst::Call { dst, .. } => *dst,
            LirInst::Store { .. } => None,
        }
    }

    /// The SSA registers this instruction reads.
    pub(crate) fn uses(&self) -> Vec<Reg> {
        match self {
            LirInst::ConstInt { .. } | LirInst::ConstBool { .. } | LirInst::ConstFloat { .. } => {
                Vec::new()
            }
            LirInst::Alloca { count, .. } => vec![*count],
            LirInst::BinOp { lhs, rhs, .. } => vec![*lhs, *rhs],
            LirInst::UnOp { src, .. } => vec![*src],
            LirInst::Cmp { lhs, rhs, .. } => vec![*lhs, *rhs],
            LirInst::Cast { src, .. } => vec![*src],
            LirInst::Gep { base, index, .. } => vec![*base, *index],
            LirInst::PtrDiff { lhs, rhs, .. } => vec![*lhs, *rhs],
            LirInst::Load { addr, .. } => vec![*addr],
            LirInst::Store { addr, src, .. } => vec![*addr, *src],
            LirInst::Call { args, .. } => args.clone(),
            LirInst::Phi { incomings, .. } => incomings.iter().map(|(_, r)| *r).collect(),
        }
    }

    /// The declared result type of the defined register (if typed).
    pub(crate) fn result_ty(&self) -> Option<LirType> {
        match self {
            LirInst::ConstInt { ty, .. } | LirInst::ConstFloat { ty, .. } => Some(*ty),
            LirInst::ConstBool { .. } => Some(LirType::Bool),
            LirInst::Alloca { .. } | LirInst::Gep { .. } => Some(LirType::Ptr),
            LirInst::BinOp { ty, .. }
            | LirInst::UnOp { ty, .. }
            | LirInst::Load { ty, .. }
            | LirInst::PtrDiff { ty, .. } => Some(*ty),
            LirInst::Cast { to, .. } => Some(*to),
            LirInst::Cmp { .. } => Some(LirType::Bool),
            LirInst::Call { ty, .. } => *ty,
            LirInst::Phi { ty, .. } => Some(*ty),
            LirInst::Store { .. } => None,
        }
    }
}

use super::*;

mod asm_ops;
mod chan_ops;
mod dyn_ops;
mod exception_ops;
mod inst;
mod inst_ops;
mod interface_ops;
mod map_ops;
mod select_ops;
mod slice_ops;
mod spawn;
mod str_ops;

pub use asm_ops::LirAsmOperand;
pub use chan_ops::LirChanOp;
pub use dyn_ops::{LirDynBinaryOp, LirDynContainerOp, LirDynLiteral, LirDynUnaryOp};
pub use exception_ops::LirExceptionOp;
pub use inst::LirInst;
pub use interface_ops::{LirIfaceMethod, LirIfaceMethodSig, LirIfaceTarget, LirInterfaceOp};
pub use map_ops::LirMapOp;
pub use select_ops::LirSelectCase;
pub use slice_ops::LirSliceOp;
pub use spawn::LirSpawnTarget;
pub use str_ops::LirStrOp;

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
    /// An opaque 8-byte dynamic-value handle: the LIR representation of a
    /// runtime boxed value (IR v2 `TypeKind::DynValue`, and `String`). Passes
    /// treat it as an ordinary scalar; only dynamic-value and string
    /// instructions may produce or consume it.
    Dyn,
    /// An opaque slice descriptor (data pointer, length, capacity). The LIR
    /// keeps it opaque; only slice instructions produce or consume it, and
    /// c11-emit refuses it because the native slice runtime is not modelled
    /// there yet.
    Slice,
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
    /// `asm goto`: the block's `LirInst::Asm` may jump to any of `targets`
    /// (with `labels[i]` the source label bound to `targets[i]`) or fall
    /// through to `fallthrough`. The block holds exactly one asm instruction
    /// and the fallthrough edge is explicit, never textual adjacency.
    AsmGoto {
        targets: Vec<usize>,
        labels: Vec<String>,
        fallthrough: usize,
    },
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
    /// Optional source anchor for `#line` mapping on emission. Filled by the
    /// lowerer from the first spanned IR instruction of the block; `None` for
    /// optimizer-rebuilt blocks and safety traps (a wrong anchor is worse than
    /// no anchor, so late passes never guess). Absent from serialized `.ulir`
    /// when `None`, keeping artifacts byte-stable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<utiny_core::diagnostic::SourceSpan>,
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

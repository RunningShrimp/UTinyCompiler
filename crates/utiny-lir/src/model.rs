use super::*;

mod dyn_ops;
mod inst_ops;
mod map_ops;
mod slice_ops;
mod str_ops;

pub use dyn_ops::{LirDynBinaryOp, LirDynContainerOp, LirDynLiteral, LirDynUnaryOp};
pub use map_ops::LirMapOp;
pub use slice_ops::LirSliceOp;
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
    /// Materialize a dynamic-value literal; `dst` is a `Dyn` handle. Reads no
    /// registers. It is a pure constant (removable when unused) but, unlike the
    /// scalar constants, it is not an arithmetic constant the optimizers fold.
    ConstDyn {
        dst: Reg,
        lit: LirDynLiteral,
    },
    /// Materialize the address of function `function` as a `Ptr` (a plain
    /// function value, not a closure).
    ConstFunc {
        dst: Reg,
        function: usize,
    },
    /// Box a concrete scalar/pointer value into a fresh `Dyn` handle.
    DynBox {
        dst: Reg,
        src: Reg,
    },
    /// Unbox a `Dyn` handle to the concrete type `to`.
    DynUnbox {
        dst: Reg,
        to: LirType,
        src: Reg,
    },
    /// Apply a dynamic unary operator; the result type comes from the op.
    DynUnary {
        dst: Reg,
        op: LirDynUnaryOp,
        src: Reg,
    },
    /// Apply a dynamic binary operator; the result type comes from the op.
    DynBinary {
        dst: Reg,
        op: LirDynBinaryOp,
        lhs: Reg,
        rhs: Reg,
    },
    /// Apply a dynamic container/attribute operator. `args` are in operand
    /// push order; pure-effect ops define no register.
    DynContainer {
        dst: Option<Reg>,
        op: LirDynContainerOp,
        args: Vec<Reg>,
    },
    /// Apply an opaque slice operation. `args` are in operand-push order and
    /// the result type comes from the op; `Set` defines no register.
    Slice {
        dst: Option<Reg>,
        op: LirSliceOp,
        args: Vec<Reg>,
    },
    /// Apply a string operation. `args` are in operand-push order; the result
    /// type comes from the op.
    Str {
        dst: Reg,
        op: LirStrOp,
        args: Vec<Reg>,
    },
    /// Apply an opaque map operation; a map handle is a `Ptr` and the result type comes from the op.
    Map {
        dst: Option<Reg>,
        op: LirMapOp,
        args: Vec<Reg>,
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

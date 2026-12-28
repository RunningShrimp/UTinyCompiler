//! Orthogonal machine-level SSA instructions and terminators (33 variants <= 35).

use serde::{Deserialize, Serialize};
use utiny_base::diagnostic::SourceSpan;

use crate::ssa::arena::{BlockId, FuncId, SymbolRef, TypeId, ValueId};

/// Architectural ceiling on orthogonal `Inst` variants (`AC-V2-03`).
pub const MAX_SSA_INST_VARIANTS: usize = 35;

/// Exact count of `Inst` variants in SSA IR v3.
pub const SSA_INST_VARIANT_COUNT: usize = 33;

/// Binary integer and floating-point arithmetic/bitwise operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    SDiv,
    UDiv,
    SRem,
    URem,
    And,
    Or,
    Xor,
    Shl,
    LShr,
    AShr,
    FAdd,
    FSub,
    FMul,
    FDiv,
    FRem,
}

impl BinOp {
    pub fn is_float(self) -> bool {
        matches!(
            self,
            BinOp::FAdd | BinOp::FSub | BinOp::FMul | BinOp::FDiv | BinOp::FRem
        )
    }
}

/// Unary integer and floating-point operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum UnaryOp {
    FNeg,
    BitNot,
}

/// Integer comparison predicates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ICmpPred {
    Eq,
    Ne,
    Slt,
    Sle,
    Sgt,
    Sge,
    Ult,
    Ule,
    Ugt,
    Uge,
}

/// Floating-point comparison predicates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FCmpPred {
    Oeq,
    One,
    Olt,
    Ole,
    Ogt,
    Oge,
    Une,
    Ord,
    Uno,
}

/// Floating-point conversion kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FpCastOp {
    FpTrunc,
    FpExt,
    SIToFp,
    UIToFp,
    FpToSI,
    FpToUI,
}

/// Memory ordering for atomic instructions and fences.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AtomicOrdering {
    Relaxed,
    Acquire,
    Release,
    AcqRel,
    SeqCst,
}

/// Atomic read-modify-write binary operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AtomicRmwOp {
    Xchg,
    Add,
    Sub,
    And,
    Or,
    Xor,
    Min,
    Max,
    UMin,
    UMax,
}

/// Inline assembly syntax dialect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AsmDialect {
    Att,
    Intel,
}

/// Deterministic runtime trap reasons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TrapCode {
    Unreachable,
    DivByZero,
    IntOverflow,
    NullDeref,
    BoundsCheck,
    ExplicitTrap,
}

/// Module-level symbol linkage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Linkage {
    External,
    Internal,
    Weak,
    ExternDecl,
    ExternWeak,
}

/// Function calling convention.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CallingConv {
    C,
    Fast,
    Wasm,
}

/// Single step in a `Gep` (GetElementPtr) path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GepIndex {
    Field(u32),
    Elem(ValueId),
}

/// Inline assembly payload shared by `Inst::InlineAsm` and `Term::CallBr`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InlineAsmPayload {
    pub template: String,
    pub constraints: String,
    pub args: Vec<ValueId>,
    pub arg_types: Vec<TypeId>,
    #[serde(default)]
    pub arg_elem_types: Vec<Option<TypeId>>,
    pub side_effects: bool,
    pub align_stack: bool,
    pub dialect: AsmDialect,
}

/// Source debug location carried for DWARF5 emission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DebugLoc {
    pub file: String,
    pub line: u32,
    pub column: u32,
}

/// Variadic argument list control operations (`va_start`, `va_end`, `va_copy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum VaOp {
    Start,
    End,
    Copy,
}

/// Single orthogonal machine-level SSA instruction (33 variants).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Inst {
    ConstInt {
        ty: TypeId,
        value: u128,
    },
    ConstFloat {
        ty: TypeId,
        bits: u128,
    },
    ConstNull,
    ConstAddr {
        sym: SymbolRef,
    },
    BinOp {
        op: BinOp,
        lhs: ValueId,
        rhs: ValueId,
    },
    UnaryOp {
        op: UnaryOp,
        operand: ValueId,
    },
    ICmp {
        pred: ICmpPred,
        lhs: ValueId,
        rhs: ValueId,
    },
    FCmp {
        pred: FCmpPred,
        lhs: ValueId,
        rhs: ValueId,
    },
    Select {
        cond: ValueId,
        then_val: ValueId,
        else_val: ValueId,
    },
    Trunc {
        val: ValueId,
        to: TypeId,
    },
    ZExt {
        val: ValueId,
        to: TypeId,
    },
    SExt {
        val: ValueId,
        to: TypeId,
    },
    FpCast {
        op: FpCastOp,
        val: ValueId,
        to: TypeId,
    },
    BitCast {
        val: ValueId,
        to: TypeId,
    },
    PtrToInt {
        val: ValueId,
        to: TypeId,
    },
    IntToPtr {
        val: ValueId,
        to: TypeId,
    },
    Alloca {
        ty: TypeId,
        align: u32,
        count: Option<ValueId>,
    },
    Load {
        ptr: ValueId,
        ty: TypeId,
        align: u32,
        volatile: bool,
        atomic: Option<AtomicOrdering>,
    },
    Store {
        ptr: ValueId,
        val: ValueId,
        align: u32,
        volatile: bool,
        atomic: Option<AtomicOrdering>,
    },
    AtomicRmw {
        op: AtomicRmwOp,
        ptr: ValueId,
        val: ValueId,
        ordering: AtomicOrdering,
    },
    CmpXchg {
        ptr: ValueId,
        expected: ValueId,
        new_val: ValueId,
        success: AtomicOrdering,
        failure: AtomicOrdering,
    },
    Fence {
        ordering: AtomicOrdering,
    },
    Gep {
        base: ValueId,
        base_ty: TypeId,
        indices: Vec<GepIndex>,
    },
    ExtractValue {
        agg: ValueId,
        agg_ty: TypeId,
        indices: Vec<u32>,
    },
    InsertValue {
        agg: ValueId,
        agg_ty: TypeId,
        val: ValueId,
        indices: Vec<u32>,
    },
    Memcpy {
        dst: ValueId,
        src: ValueId,
        len: ValueId,
        volatile: bool,
        allow_overlap: bool,
    },
    Memset {
        dst: ValueId,
        val: ValueId,
        len: ValueId,
        volatile: bool,
    },
    Call {
        callee: FuncId,
        args: Vec<ValueId>,
    },
    CallIndirect {
        callee: ValueId,
        sig: TypeId,
        args: Vec<ValueId>,
    },
    Phi {
        incoming: Vec<(BlockId, ValueId)>,
    },
    VaCtl {
        op: VaOp,
        ap: ValueId,
        src: Option<ValueId>,
    },
    VaArg {
        ap: ValueId,
        ty: TypeId,
    },
    InlineAsm(InlineAsmPayload),
}

/// Positioned SSA instruction paired with its defined value, type, and debug info.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstNode {
    pub inst: Inst,
    pub result: ValueId,
    pub result_ty: TypeId,
    pub span: Option<SourceSpan>,
    pub debug_loc: Option<DebugLoc>,
}

/// Basic block terminator instruction (7 variants, including `CallBr` for `asm goto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Term {
    Br(BlockId),
    CondBr {
        cond: ValueId,
        then_bb: BlockId,
        else_bb: BlockId,
    },
    Switch {
        scrutinee: ValueId,
        default_bb: BlockId,
        cases: Vec<(u128, BlockId)>,
    },
    CallBr {
        asm: InlineAsmPayload,
        ret_ty: TypeId,
        result: ValueId,
        normal: BlockId,
        indirect: Vec<BlockId>,
    },
    Ret(Option<ValueId>),
    Unreachable,
    Trap(TrapCode),
}

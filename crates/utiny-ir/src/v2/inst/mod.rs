//! IR v2 instruction/program surface (T12 split of the former 733-line
//! single-file inst.rs; review r2 decision 25). Re-exports keep every
//! crate::v2::inst::X path stable for downstream consumers.

mod instruction;
mod ops;
mod program;

pub use instruction::InstructionV2;
pub use ops::{
    AsmOperandV2, CastMode, CompareOpV2, ComplexOp, FloatOp, IntOp, OverflowMode, TerminatorV2,
    VerifiedIrV2,
};
pub use program::{
    BlockIrV2, DynBinaryOp, DynContainerOp, DynLiteral, DynUnaryOp, FunctionIrV2, ITableDef,
    ProgramIrV2, SelectCaseOp, StdlibBuiltinOp,
};

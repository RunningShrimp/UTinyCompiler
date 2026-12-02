pub mod artifact;
pub mod inst;
pub mod memory;
pub mod types;
pub mod verify;
pub mod vm;

pub use artifact::{ARTIFACT_FORMAT_V2, AnyVerifiedArtifact, ArtifactV2, VerifiedArtifactV2};
pub use inst::{
    BlockIrV2, CastMode, CompareOpV2, ComplexOp, FloatOp, FunctionIrV2, ITableDef, InstructionV2,
    IntOp, OverflowMode, ProgramIrV2, SelectCaseOp, TerminatorV2, VerifiedIrV2,
};
pub use memory::{AllocKind, MemoryStore, PtrHandle};
pub use types::{
    BitFieldSpec, ChanDir, FloatWidth, IntWidth, InterfaceMethodSig, MAX_BY_VALUE_AGGREGATE_BYTES,
    MAX_TYPE_DEPTH, MAX_TYPE_TABLE_ENTRIES, NominalId, Qualifiers, StructFieldDef, TypeId,
    TypeKind, TypeTable, UnionFieldDef,
};
pub use verify::verify_ir_v2;
pub use vm::{RunLimitsV2, VmValue, execute_v2, execute_v2_function};

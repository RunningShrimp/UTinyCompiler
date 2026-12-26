pub mod analysis;
pub mod inst;
pub mod inst_span;
pub use inst_span::instruction_span;
pub mod linker;
pub mod module;
pub mod types;
pub(crate) mod unwind_scan;
pub mod verify;

pub use inst::{
    BlockIrV2, CastMode, CompareOpV2, ComplexOp, DynBinaryOp, DynContainerOp, DynLiteral,
    DynUnaryOp, FloatOp, FunctionIrV2, ITableDef, InstructionV2, IntOp, OverflowMode, ProgramIrV2,
    SelectCaseOp, StdlibBuiltinOp, TerminatorV2, VerifiedIrV2,
};
pub use linker::{link_modules_v2, link_modules_v2_bag, link_modules_v2_bag_extern};
pub use module::{
    ExportFunc, ImportFunc, LIBRARY_FORMAT_V1, LibraryArchive, MODULE_FORMAT_V1, ModuleArtifact,
    ModuleIrV2, VerifiedLibraryArchive, VerifiedModuleIrV2, verify_module_ir_v2,
};
pub use types::{
    BitFieldSpec, ChanDir, FloatWidth, IntWidth, InterfaceMethodSig, MAX_BY_VALUE_AGGREGATE_BYTES,
    MAX_TYPE_DEPTH, MAX_TYPE_TABLE_ENTRIES, NominalId, Qualifiers, StructFieldDef,
    TaggedVariantDef, TypeId, TypeKind, TypeTable, UnionFieldDef,
};
pub use verify::{default_entry_policy, verify_ir_v2, verify_ir_v2_with_policy};

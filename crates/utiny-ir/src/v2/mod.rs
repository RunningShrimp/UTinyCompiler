pub mod analysis;
pub mod artifact;
pub mod asm_unit;
pub mod bigint;
pub mod dyn_runtime;
pub mod init_fn;
pub mod inst;
pub mod inst_span;
pub use init_fn::{
    is_globals_init, is_globals_init_linked, is_globals_init_linked_name, is_globals_init_name,
    is_reserved_globals_init_user_name, mentions_globals_init_marker,
};
pub use inst_span::instruction_span;
pub mod lift_v1;
pub mod linker;
pub mod materialize;
pub mod memory;
pub mod module;
pub mod types;
pub(crate) mod unwind_scan;
pub mod verify;
pub mod vm;

pub use artifact::{ARTIFACT_FORMAT_V2, AnyVerifiedArtifact, ArtifactV2, VerifiedArtifactV2};
pub use asm_unit::AsmUnitV2;
pub use bigint::{BigIntError, DetBigInt, MAX_BIGINT_BITS};
pub use dyn_runtime::{DynHashKey, DynVal};
pub use inst::{
    BlockIrV2, CastMode, CompareOpV2, ComplexOp, DynBinaryOp, DynContainerOp, DynLiteral,
    DynUnaryOp, FloatOp, FunctionIrV2, ITableDef, InstructionV2, IntOp, OverflowMode, ProgramIrV2,
    SelectCaseOp, StdlibBuiltinOp, TerminatorV2, VerifiedIrV2,
};
pub use lift_v1::lift_v1_program_to_v2;
pub use linker::{link_modules_v2, link_modules_v2_bag, link_modules_v2_bag_extern};
pub use materialize::{has_lazy_stubs, materialize_lazy_functions};
pub use memory::{AllocKind, MemoryStore, PtrHandle};
pub use module::{
    ExportFunc, ImportFunc, LIBRARY_FORMAT_V1, LibraryArchive, MODULE_FORMAT_V1, ModuleArtifact,
    ModuleIrV2, VerifiedLibraryArchive, VerifiedModuleIrV2, verify_module_ir_v2,
};
pub use types::{
    BitFieldSpec, ChanDir, FloatWidth, IntWidth, InterfaceMethodSig, MAX_BY_VALUE_AGGREGATE_BYTES,
    MAX_TYPE_DEPTH, MAX_TYPE_TABLE_ENTRIES, NominalId, Qualifiers, StructFieldDef,
    TaggedVariantDef, TypeId, TypeKind, TypeTable, UnionFieldDef,
};
pub use verify::{check_module_undefined_behavior, verify_ir_v2};
pub use vm::{
    BlockedSite, DeadlockTrace, ExploreConfig, ExploreReport, RunLimitsV2, VmExecResult, VmValue,
    execute_v2, execute_v2_function, execute_v2_function_with_output, execute_v2_with_output,
    explore_concurrency_v2,
};

//! Narrow-waist LLVM 18 IR native backend consuming `SsaModule<Verified>`.

pub mod archive;
pub mod dwarf;
pub mod emit;
pub mod spi;
pub mod toolchain;

pub use archive::{
    ArchiveFormat, ArchiveMemberInput, ObjectSummary, build_static_archive, inspect_object,
    read_archive_symbols,
};
pub use emit::emit_ssa_module;
pub use spi::{
    DEFAULT_BACKEND, EmitKind, EmitOpts, EmittedUnit, LlvmSsaEmitter, NativeEmitter,
    emit_ssa_c_header, emit_ssa_c_header_manifest, native_explain_rules, validate_sanitizers,
};
pub use toolchain::{
    CompileObjectOpts, HostToolchain, LinkInput, LinkOpts, ProcessToolchainPort, ToolchainCmd,
    ToolchainConfig, ToolchainOutput, ToolchainPort,
};

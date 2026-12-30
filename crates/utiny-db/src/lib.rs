//! Real red-green Salsa + BLAKE3 incremental compilation database (`utiny-db`).

pub mod disk;
pub mod inputs;
pub mod queries;

pub use disk::{DISK_ENVELOPE_SCHEMA_VERSION, DiskCache, DiskEnvelope};
pub use inputs::{FlagsInput, HeaderInput, SourceInput, UnitHeaderDepsInput, WorkspaceInput};
pub use queries::{
    CompilationDb, CompilerHooks, Db, TrackedOutput, compile_unit_ir, compile_unit_ir_scoped,
    emit_object, emit_object_scoped, flags_digest, header_closure_digest, parse_unit,
    parse_unit_scoped, source_digest, unit_cache_key, unit_header_closure_digest,
    unit_interface_digest_scoped,
};
pub use salsa::Setter;

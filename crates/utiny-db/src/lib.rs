//! Real red-green Salsa + BLAKE3 incremental compilation database (`utiny-db`).

pub mod disk;
pub mod inputs;
pub mod queries;

pub use disk::{DISK_ENVELOPE_SCHEMA_VERSION, DiskCache, DiskEnvelope};
pub use inputs::{FlagsInput, HeaderInput, SourceInput, WorkspaceInput};
pub use queries::{
    CompilationDb, CompilerHooks, Db, TrackedOutput, compile_unit_ir, emit_object, flags_digest,
    header_closure_digest, parse_unit, source_digest, unit_cache_key,
};
pub use salsa::Setter;

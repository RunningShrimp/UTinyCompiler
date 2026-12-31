//! Real red-green Salsa + BLAKE3 incremental compilation database (`utiny-db`).

pub mod disk;
pub mod queries;

/// Salsa input structs for incremental compilation tracking.
pub mod inputs {
    /// Single logical source file tracked by `utiny-db`.
    #[salsa::input]
    pub struct SourceInput {
        #[returns(ref)]
        pub logical_path: String,
        #[returns(ref)]
        pub bytes: Vec<u8>,
    }

    /// Single logical header file included in the workspace closure.
    #[salsa::input]
    pub struct HeaderInput {
        #[returns(ref)]
        pub logical_path: String,
        #[returns(ref)]
        pub bytes: Vec<u8>,
    }

    /// Complete compilation flag, macro, target, and toolchain fingerprint input.
    #[salsa::input]
    pub struct FlagsInput {
        #[returns(ref)]
        pub profile: String,
        #[returns(ref)]
        pub target_triple: String,
        #[returns(ref)]
        pub defines: Vec<(String, Option<String>)>,
        #[returns(ref)]
        pub include_dirs: Vec<String>,
        #[returns(ref)]
        pub forced_includes: Vec<String>,
        #[returns(copy)]
        pub opt_level: u8,
        #[returns(copy)]
        pub debug: bool,
        #[returns(ref)]
        pub sanitizers: Vec<String>,
        #[returns(ref)]
        pub toolchain_fp: String,
    }

    /// Complete workspace closure combining sources, headers, and flags.
    #[salsa::input]
    pub struct WorkspaceInput {
        #[returns(ref)]
        pub sources: Vec<SourceInput>,
        #[returns(ref)]
        pub headers: Vec<HeaderInput>,
        #[returns(copy)]
        pub flags: FlagsInput,
    }

    /// Per-translation-unit workspace header closure plus workspace header-path set digest
    /// (covers `__has_include` and new-header shadowing without subscribing to unrelated header bytes).
    #[salsa::input]
    pub struct UnitHeaderDepsInput {
        #[returns(ref)]
        pub headers: Option<Vec<HeaderInput>>,
        #[returns(copy)]
        pub header_paths_digest: [u8; 32],
    }
}

pub use disk::{DISK_ENVELOPE_SCHEMA_VERSION, DiskCache, DiskEnvelope};
pub use inputs::{FlagsInput, HeaderInput, SourceInput, UnitHeaderDepsInput, WorkspaceInput};
pub use queries::{
    CompilationDb, CompilerHooks, Db, TrackedOutput, compile_unit_ir, compile_unit_ir_scoped,
    emit_object, emit_object_scoped, flags_digest, header_closure_digest, parse_unit,
    parse_unit_scoped, source_digest, unit_cache_key, unit_header_closure_digest,
    unit_interface_digest_scoped,
};
pub use salsa::Setter;

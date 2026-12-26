pub mod ssa;
pub mod v2;

/// Maximum local slots per function across IR v2 verification and frontends.
pub const MAX_LOCAL_SLOTS: usize = 1024;

/// Maximum encoded artifact size in bytes (16 MiB).
pub const MAX_ARTIFACT_BYTES: usize = 16 * 1024 * 1024;

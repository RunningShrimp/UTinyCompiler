//! utiny-query — ADR-018 pillar 6 red-green fine-grained incremental query core.
//!
//! Phase 4 (0.9-P4) first deliverable: content fingerprints (FNV-1a), input
//! stamps, red-green verification (Green = reuse memoized cell, Red =
//! recompute) and a dependency tracker. Layered reuse (signature / body /
//! HIR / LIR / .o) wires the real pipeline into this core in later steps.
//! Zero third-party dependencies (R5): std only.

mod db;
mod stamp;
mod track;

pub use db::{QueryDb, QueryKey, Verify};
pub use stamp::{InputStamp, fingerprint_bytes, fingerprint_str};
pub use track::Tracker;

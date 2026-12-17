//! Preprocess-only assembly frontend `asm-cpp/0.1` (FEAT-F-04, user ruling
//! 2026-12-16): utiny's C preprocessor runs on `.S` sources and the verified
//! text is assembled by the downstream `asm-emit` backend. The mid end never
//! participates.

pub use crate::adapters::AsmCppFrontend;

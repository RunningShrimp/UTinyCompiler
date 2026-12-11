//! Enterprise acceptance harness for UTinyCompiler.
//!
//! The harness drives the real `utiny` binary and compares what it produces
//! against a ground truth established by upstream reference toolchains
//! (`scripts/build-reference.sh`). It never reimplements compiler behaviour
//! and never records an unrun check as passed.
//!
//! It depends on the standard library only: AGENTS.md R5 forbids adding a
//! third-party crate without human approval, and a harness that perturbs the
//! workspace it measures cannot be trusted.

pub mod cases;
pub mod cli;
pub mod env;
pub mod fixture;
pub mod json;
pub mod json_write;
pub mod proc;
pub mod report;
pub mod utiny;
pub mod verdict;

pub use env::{Baseline, Context};
pub use proc::{Invocation, RunOutcome};
pub use report::Report;
pub use verdict::{Status, Verdict};

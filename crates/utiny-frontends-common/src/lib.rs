//! Shared parser-infrastructure kernels for the utiny frontends.
//!
//! ADR-018 Phase 4 extracts the machinery every language parser
//! re-implements into one dependency-light crate: today the bounded
//! recovery budget and the nesting-depth guard. Language crates depend
//! on this crate instead of carrying per-frontend copies; the facade
//! `utiny-frontends` and the layers above it stay untouched.
//!
//! The crate depends only on `utiny-core` (for the diagnostic limits
//! that parameterize the recovery budget) and never on a language
//! crate, so the dependency graph stays acyclic below the SPI.

mod depth_guard;
mod recovery_budget;

pub use depth_guard::DepthGuard;
pub use recovery_budget::RecoveryBudget;

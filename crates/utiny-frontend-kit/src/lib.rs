//! Shared infrastructure kit for UTinyCompiler language frontends.
//!
//! Replaces the minimal `utiny-frontends-common` crate with reusable,
//! zero-IO, zero-`unsafe` building blocks shared across C, C++, Go, Python,
//! and Rust frontends:
//! - [`depth`]: `DepthGuard` and `RecoveryBudget`
//! - [`scope`]: `ScopeStack` with innermost-first typo suggestion lookup
//! - [`token_stream`]: generic `TokenStream` with checkpoint/rewind and bounded sync
//! - [`layout`]: `TargetSpec`-backed struct/union layout helpers
//! - [`diag`]: single-source-of-truth Levenshtein/suggestion and diagnostic builders

pub mod depth;
pub mod diag;
pub mod layout;
pub mod scope;
pub mod token_stream;

pub use depth::{DepthGuard, RecoveryBudget};
pub use diag::{
    bind_error, did_you_mean_message, edit_distance, suggest_identifier, syntax_error, type_error,
};
pub use layout::{
    FieldSpec, StructLayout, UnionLayout, align_up, compute_struct_layout, compute_union_layout,
    ptr_layout, scalar_int_layout,
};
pub use scope::ScopeStack;
pub use token_stream::TokenStream;
pub use utiny_abi::TargetSpec;

//! Pure Rust 2024 downstream code generation infrastructure (`SPEC-NATIVE-001`, `ADR-018`).
//!
//! This crate is strictly downstream: it consumes only verified IR from `utiny-ir`
//! and never depends on any language frontend AST.

mod abi_symbol_collision;

pub mod abi_header;
pub mod abi_manifest;
pub mod codegen;
pub mod driver;
pub mod llvm_ir;
pub mod pipeline;
pub mod registry;
pub mod runtime;
pub mod spi;

pub use driver::{ToolchainDriver, ToolchainOptions};
pub use registry::BackendRegistry;
pub use spi::{BackendDescriptor, CodegenBackend, CodegenOptions, CodegenOutput, EmitKind};

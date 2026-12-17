//! Pure Rust 2024 downstream code generation infrastructure (`SPEC-NATIVE-001`, `ADR-018`).
//!
//! This crate is strictly downstream: it consumes only verified IR from `utiny-ir`
//! or the SSA LIR that `utiny-lir` lowers from it, and never depends on any
//! language frontend AST.

mod abi_symbol_collision;

pub mod abi_header;
pub mod abi_manifest;
pub mod asm_emit;
pub mod c11;
pub mod codegen;
pub mod driver;
pub mod llvm_ir;
pub mod pipeline;
pub mod registry;
pub mod runtime;
pub mod spi;

pub use asm_emit::AsmEmitBackend;
pub use c11::C11EmitBackend;
pub use driver::{ToolchainDriver, ToolchainOptions};
pub use registry::BackendRegistry;
pub use spi::{
    BackendDescriptor, CodegenBackend, CodegenOptions, CodegenOutput, EmitKind, PipelineInput,
};

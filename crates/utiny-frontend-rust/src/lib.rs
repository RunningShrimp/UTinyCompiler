//! Rust 2024 (`rust2024/0.1`) language frontend: lexer -> macro expansion -> parser ->
//! module/visibility resolution -> type/trait/exhaustiveness checking -> ownership & borrow
//! checking -> deterministic Drop/TaggedEnum/Rc/RefCell IR v2 lowering (`SPEC-RUST-001`).

pub mod ast;
pub mod borrowck;
pub mod exhaustiveness;
pub mod explain;
pub mod lexer;
pub mod lower;
pub mod macro_expand;
pub mod parser;
pub mod prelude;
pub mod sema;
pub mod types;

use sema::{CrateRoot, RustSourceFile, Sema};
use std::collections::{BTreeMap, BTreeSet};
use utiny_base::diagnostic::{Diagnostic, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::diagnostic_explain::ExplainRule;
use utiny_base::workspace_model::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_NATIVE,
};
use utiny_base::workspace_model::{ModuleSnapshot, WorkspaceSnapshot};
use utiny_frontend_spi::facts::AnalysisFacts;
use utiny_frontend_spi::profiles::RUST2024_PROFILE;
use utiny_frontend_spi::spi::{
    CompilationMode, DiagnosticCatalog, FrontendDependencyGraph, FrontendGraphEdge,
    FrontendGraphNode, FrontendMetadata, FrontendProgram, FrontendProjectOutput,
    FrontendUnitOutput, LanguageFrontend, ProjectCompileContext, ProjectCompiler, UnitCacheInput,
    UnitCompileContext, UnitCompiler, UnitGranularity, WorkspaceDiscoverer,
};

mod compile_rust_project_fn;
mod compile_rust_unit_fn;
mod compile_rust_unit_key;
mod rust2024_frontend;
#[cfg(test)]
mod rust2024_frontend_depgraph_test;

pub use compile_rust_project_fn::compile_rust_project;
pub use compile_rust_unit_fn::compile_rust_unit;
pub use compile_rust_unit_key::prepare_rust_unit_key;
pub use rust2024_frontend::{Rust2024Frontend, RustFrontend};

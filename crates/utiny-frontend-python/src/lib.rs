//! Python 3.12+ (`py3/0.1`) frontend: indentation-aware lexer, recovery parser, gradual
//! static checker, and `DynValue`-based IR v2 lowering with a deterministic virtual standard
//! library (`SPEC-PY-001`, `ADR-017`).

pub mod ast;
pub mod checker;
pub mod explain;
pub mod lexer;
pub mod lower;
pub mod parser;
pub mod pyrt;
pub mod runtime;

use ast::{PyModule, Stmt, StmtKind};
use checker::{ParsedModule, check_project};
use parser::parse_module;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult, SourceSpan};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_core::diagnostic_explain::ExplainRule;
use utiny_core::project::{
    EntrySignaturePolicy, IrVersion, PY3_PROFILE, ProfileDescriptor, ProjectInput, TARGET_VM64_V2,
};
use utiny_core::source::digest_bytes;
use utiny_core::workspace::WorkspaceSnapshot;
use utiny_frontend_spi::facts::AnalysisFacts;
use utiny_frontend_spi::spi::{
    CompilationMode, FrontendDependencyGraph, FrontendGraphEdge, FrontendGraphNode,
    FrontendProgram, FrontendProjectOutput, LanguageFrontend, ProjectCompileContext,
};
use utiny_stdlib::py3_stdlib::{
    PY_BUILTINS_RUNTIME, VIRTUAL_PY3_STDLIB_MODULES, is_virtual_py3_stdlib,
    virtual_py3_stdlib_source,
};

mod collect_imports_from_stmts_fn;
mod extract_py3_dependencies_fn;
mod py3_frontend;

use collect_imports_from_stmts_fn::{
    collect_imports_from_stmts, compute_package_interfaces, topo_stdlib,
};
use extract_py3_dependencies_fn::extract_py3_dependencies;
pub use py3_frontend::{Py3Frontend, file_to_py_module_name};

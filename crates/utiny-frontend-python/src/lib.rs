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
use utiny_base::diagnostic::{Diagnostic, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::diagnostic_explain::ExplainRule;
use utiny_base::source::digest_bytes;
use utiny_base::workspace_model::WorkspaceSnapshot;
use utiny_base::workspace_model::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_NATIVE,
};
use utiny_frontend_spi::facts::AnalysisFacts;
use utiny_frontend_spi::spi::{
    CompilationMode, DiagnosticCatalog, FrontendDependencyGraph, FrontendGraphEdge,
    FrontendGraphNode, FrontendMetadata, FrontendProgram, FrontendProjectOutput, LanguageFrontend,
    ProjectCompileContext, ProjectCompiler, WorkspaceDiscoverer,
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
pub use py3_frontend::{Py3Frontend, PythonFrontend, file_to_py_module_name};

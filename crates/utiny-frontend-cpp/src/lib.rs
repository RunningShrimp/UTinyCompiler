//! ISO C++20/23 (`cpp20/0.1`) Language Frontend (`SPEC-CPP-001`).
//!
//! Pipeline: `CMakeLists.txt` / `compile_commands.json` discovery
//! → `utiny_frontend_cpreproc` (read-only, C++ virtual STL headers + `__cplusplus`)
//! → lexer → parser → sema (decl + body) → IR v2 lowering → `.utmod`.

pub mod ast;
pub mod check;
pub mod check_expr;
pub mod explain;
pub mod lexer;
pub mod lower;
pub mod parser;
pub mod sema;
pub mod types;

use std::collections::{BTreeMap, BTreeSet};
use utiny_base::diagnostic::{Diagnostic, DiagnosticSuggestion, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::diagnostic_explain::ExplainRule;
use utiny_base::source::{Snapshot, digest_bytes};
use utiny_base::workspace_model::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_NATIVE,
};
use utiny_base::workspace_model::{ModuleSnapshot, WorkspaceSnapshot};
use utiny_frontend_spi::facts::AnalysisFacts;
use utiny_frontend_spi::profiles::CPP20_PROFILE;
use utiny_frontend_spi::spi::{
    CompilationMode, DiagnosticCatalog, FrontendDependencyGraph, FrontendGraphEdge,
    FrontendGraphNode, FrontendMetadata, FrontendUnitOutput, LanguageFrontend, UnitCacheInput,
    UnitCompileContext, UnitCompiler, UnitGranularity, WorkspaceDiscoverer,
};
use utiny_ir::v2::VerifiedLibraryArchive;
use utiny_stdlib::cpp20_stdlib::{
    cpp20_stdlib_archive, is_unsupported_host_cpp_header, virtual_cpp20_headers,
};

mod cpp20_frontend;
mod prepare_cpp_unit_key_fn;

pub use cpp20_frontend::{Cpp20Frontend, CppFrontend};
use cpp20_frontend::{check_unsupported_includes, cpp_defines, cpp_header_map};
use prepare_cpp_unit_key_fn::{compile_cpp_unit, prepare_cpp_unit_key};

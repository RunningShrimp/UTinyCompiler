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
use std::path::Path;
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult, DiagnosticSuggestion, SourceSpan};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_core::diagnostic_explain::ExplainRule;
use utiny_core::project::{
    CPP20_PROFILE, EntrySignaturePolicy, IrVersion, ProfileDescriptor, ProjectInput, TARGET_VM64_V2,
};
use utiny_core::source::{Snapshot, digest_bytes};
use utiny_core::workspace::{ModuleSnapshot, WorkspaceSnapshot};
use utiny_frontend_spi::facts::AnalysisFacts;
use utiny_frontend_spi::spi::{
    CompilationMode, FrontendDependencyGraph, FrontendGraphEdge, FrontendGraphNode,
    FrontendUnitOutput, LanguageFrontend, UnitCacheInput, UnitCompileContext, UnitGranularity,
};
use utiny_ir::v2::VerifiedLibraryArchive;
use utiny_stdlib::cpp20_stdlib::{
    cpp20_stdlib_archive, is_unsupported_host_cpp_header, virtual_cpp20_headers,
};

mod cpp20_frontend;
mod prepare_cpp_unit_key_fn;

pub use cpp20_frontend::Cpp20Frontend;
use cpp20_frontend::{check_unsupported_includes, cpp_defines, cpp_header_map};
use prepare_cpp_unit_key_fn::{compile_cpp_unit, prepare_cpp_unit_key};

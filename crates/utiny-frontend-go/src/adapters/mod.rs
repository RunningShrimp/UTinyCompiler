//! Built-in Go frontend adapters (`go0/0.1`, `go1/0.2`, `go1/0.3`, `go1.27/0.4`) and their workspace helpers (`SPEC-SPI-001`, `ADR-014`).

use crate::go0;
use crate::go1;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use utiny_core::diagnostic::{
    Applicability, Diagnostic, DiagnosticResult, DiagnosticSuggestion, SourceSpan,
    SuggestionBuilder,
};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_core::diagnostic_explain::{ExplainExample, ExplainRule};
use utiny_core::project::{
    EntrySignaturePolicy, GO0_PROFILE, GO1_27_V4_PROFILE, GO1_PROFILE, GO1_V3_PROFILE, IrVersion,
    ProfileDescriptor, ProjectInput, TARGET, TARGET_VM64_V2,
};
use utiny_core::source::Snapshot;
use utiny_core::workspace::{ModuleSnapshot, WorkspaceSnapshot};
use utiny_frontend_spi::facts::AnalysisFacts;
use utiny_frontend_spi::graph::empty_module_deps;
use utiny_frontend_spi::spi::{
    CompilationMode, FrontendDependencyGraph, FrontendGraphEdge, FrontendGraphNode,
    FrontendProgram, FrontendProjectOutput, FrontendUnitOutput, LanguageFrontend,
    ProjectCompileContext, UnitCacheInput, UnitCompileContext, UnitGranularity,
};
use utiny_frontend_spi::{BodyCache, BodyCacheV2, LexCache};

mod compile_go_workspace_project_fn;
mod extract_go1_dependencies_fn;

use compile_go_workspace_project_fn::go1_explain_rules;
pub use compile_go_workspace_project_fn::{Go1V3Frontend, Go127V4Frontend};
pub use extract_go1_dependencies_fn::{Go0Frontend, Go1V2Frontend};
use extract_go1_dependencies_fn::{build_go1_v3_suggestion, extract_go1_dependencies};

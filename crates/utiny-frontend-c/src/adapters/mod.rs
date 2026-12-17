//! Built-in C frontend adapters (`c0-safe/0.1`, `c11/0.2`, `c11/0.3`,
//! `c23/0.4`, `c11-native/0.5`) and their unit helpers (`SPEC-SPI-001`,
//! `ADR-014`).

use crate::c0;
use crate::c11;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use utiny_core::diagnostic::{
    Applicability, Diagnostic, DiagnosticResult, DiagnosticSuggestion, SuggestionBuilder,
};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_core::diagnostic_explain::{ExplainExample, ExplainRule};
use utiny_core::project::{
    ASM_CPP_PROFILE, C0_PROFILE, C11_NATIVE_V5_PROFILE, C11_PROFILE, C11_V3_PROFILE,
    C23_V4_PROFILE, EntrySignaturePolicy, IrVersion, ProfileDescriptor, ProjectInput, TARGET,
    TARGET_VM64_V2,
};
use utiny_core::source::{Snapshot, digest_bytes};
use utiny_core::workspace::{ModuleSnapshot, WorkspaceSnapshot};
use utiny_frontend_spi::facts::AnalysisFacts;
use utiny_frontend_spi::graph::empty_module_deps;
use utiny_frontend_spi::spi::{
    CompilationMode, FrontendDependencyGraph, FrontendGraphEdge, FrontendGraphNode,
    FrontendProgram, FrontendProjectOutput, FrontendUnitOutput, LanguageFrontend,
    ProjectCompileContext, UnitCacheInput, UnitCompileContext, UnitGranularity,
};
use utiny_frontend_spi::{BodyCache, BodyCacheV2, LexCache};
use utiny_ir::v2::VerifiedLibraryArchive;

mod asm_cpp_frontend;
mod c11_header_map_fn;
mod c11_native_frontend;
mod c11_unit_inlining_fn;
mod c11_v2_frontend;
mod c11_v3_frontend;

pub use asm_cpp_frontend::AsmCppFrontend;
pub use c11_header_map_fn::{C0Frontend, C11V2Frontend};
use c11_header_map_fn::{
    build_c_semicolon_suggestion, c11_header_map, extract_c_dependencies_with_mode,
    extract_c11_dependencies,
};
pub use c11_native_frontend::C11NativeFrontend;
pub use c11_v2_frontend::C11V3Frontend;
use c11_v2_frontend::{compile_c_unit, prepare_c_unit_key};
pub use c11_v3_frontend::C23V4Frontend;
use c11_v3_frontend::c11_explain_rules;

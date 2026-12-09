//! Unified multi-language frontend SPI (`SPEC-SPI-001`, `ADR-014`, `ADR-015`).

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use utiny_core::diagnostic::{
    Diagnostic, DiagnosticLimits, DiagnosticResult, DiagnosticSuggestion, SourceSpan,
};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_core::diagnostic_explain::ExplainRule;
use utiny_core::project::{ProfileDescriptor, ProjectInput};
use utiny_core::source::Snapshot;
use utiny_core::workspace::{ModuleSnapshot, WorkspaceSnapshot};
use utiny_ir::ProgramIr;
use utiny_ir::v2::{ModuleIrV2, ProgramIrV2, VerifiedLibraryArchive, VerifiedModuleIrV2};

use crate::facts::AnalysisFacts;
use crate::{BodyCache, BodyCacheV2, LexCache};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompilationMode {
    WholeProjectV1,
    WholeProjectV2,
    ModularV2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitGranularity {
    /// Each `ModuleSnapshot` compiles as one `.utmod` unit (e.g. modular languages like `minilang/0.1`).
    PerModule,
    /// Each source file within a module compiles as an independent translation unit `.utmod` (e.g. ISO C11).
    PerFile,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct FrontendGraphNode {
    pub id: String,
    pub kind: &'static str,
    pub label: String,
    pub path: Option<String>,
    pub module_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct FrontendGraphEdge {
    pub from: String,
    pub to: String,
    pub kind: &'static str,
    pub source: Option<SourceSpan>,
}

#[derive(Debug, Clone, Default)]
pub struct FrontendDependencyGraph {
    pub extra_nodes: Vec<FrontendGraphNode>,
    pub extra_edges: Vec<FrontendGraphEdge>,
    pub module_deps: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone)]
pub struct UnitCacheInput {
    pub source_digest: String,
    pub cache_key_material: Vec<u8>,
}

pub struct UnitCompileContext<'a> {
    pub workspace: &'a WorkspaceSnapshot,
    pub module: &'a ModuleSnapshot,
    pub target: &'a str,
    pub snapshot_id: &'a str,
    pub dep_interfaces: &'a BTreeMap<String, String>,
    pub dep_exports: &'a BTreeMap<String, VerifiedModuleIrV2>,
    pub collect_facts: bool,
    pub limits: DiagnosticLimits,
}

#[derive(Debug, Clone)]
pub struct FrontendUnitOutput {
    pub module_id: String,
    pub source_digest: String,
    pub interface_digest: String,
    pub module_ir: Option<ModuleIrV2>,
    pub facts: AnalysisFacts,
    pub diagnostics: DiagnosticBag,
}

/// Outcome of a whole-project frontend compilation: one program per unit of
/// work, never stored in hot collections. `ProgramIrV2` carries the full type
/// table by value, so boxing it would change the SPI contract for no gain.
#[allow(clippy::large_enum_variant)]
pub enum FrontendProgram {
    None,
    V1(ProgramIr),
    V2(ProgramIrV2),
}

pub struct ProjectCompileContext<'a> {
    pub workspace: &'a WorkspaceSnapshot,
    pub target: &'a str,
    pub snapshot_id: &'a str,
    pub require_entry: bool,
    pub collect_facts: bool,
    pub jobs: usize,
    pub limits: DiagnosticLimits,
    pub lex_cache: Option<&'a mut dyn LexCache>,
    pub body_cache_v1: Option<&'a mut dyn BodyCache>,
    pub body_cache_v2: Option<&'a mut dyn BodyCacheV2>,
}

pub struct FrontendProjectOutput {
    pub program: FrontendProgram,
    pub facts: AnalysisFacts,
    pub diagnostics: DiagnosticBag,
    pub package_interfaces: BTreeMap<String, (String, String)>,
}

pub trait LanguageFrontend: Send + Sync {
    fn descriptor(&self) -> ProfileDescriptor;

    fn compilation_mode(&self) -> CompilationMode;

    /// Optional workspace auto-discovery hook (e.g. `go.mod`, `compile_commands.json`).
    fn discover_workspace(&self, _root: &Path) -> Option<DiagnosticResult<ProjectInput>> {
        None
    }

    /// Extracts module/file/header/stdlib dependency edges for `utiny graph`
    /// and wave-parallel scheduling.
    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag>;

    /// Granularity for `CompilationMode::ModularV2` wave compilation.
    fn unit_granularity(&self) -> UnitGranularity {
        UnitGranularity::PerModule
    }

    /// Whether this frontend can compile the whole workspace through the
    /// modular unit pipeline. A `ModularV2` frontend whose workspace shape
    /// needs whole-project resolution (e.g. go1 imports that reach another
    /// workspace module) overrides this so those workspaces keep the old
    /// single-program path instead of failing per-unit import resolution.
    fn supports_modular_workspace(&self, _ws: &WorkspaceSnapshot) -> bool {
        true
    }

    /// `ModularV2` mode: computes per-module cache key material (including direct
    /// dependency `InterfaceDigest`s for Early Cutoff).
    fn prepare_unit_key(
        &self,
        _ws: &WorkspaceSnapshot,
        _module: &ModuleSnapshot,
        _dep_interfaces: &BTreeMap<String, String>,
    ) -> Result<UnitCacheInput, DiagnosticBag> {
        Err(DiagnosticBag::from_single(*Diagnostic::project_config(
            "E-SPI-MODE",
            "frontend does not implement ModularV2 unit compilation",
            "use compile_project for whole-project frontends",
        )))
    }

    /// `ModularV2` mode: compiles a single module into `ModuleIrV2` and `DiagnosticBag`.
    fn compile_unit(&self, _ctx: &UnitCompileContext<'_>) -> FrontendUnitOutput {
        unreachable!("only called when CompilationMode::ModularV2")
    }

    /// `WholeProjectV1` / `WholeProjectV2` mode: compiles the entire project.
    fn compile_project(&self, _ctx: &mut ProjectCompileContext<'_>) -> FrontendProjectOutput {
        unreachable!("only called for WholeProjectV1/WholeProjectV2")
    }

    /// Optional virtual stdlib archives pulled on demand by the generic IR v2 linker.
    fn stdlib_archives(&self, _ws: &WorkspaceSnapshot) -> Vec<&'static VerifiedLibraryArchive> {
        Vec::new()
    }

    fn entry_symbol(&self) -> &'static str {
        "main"
    }

    /// Registers language-specific diagnostic explanation rules for `utiny --explain CODE`.
    fn explain_rules(&self) -> Vec<ExplainRule> {
        Vec::new()
    }

    /// Generates an optional concise single-span source replacement suggestion for a diagnostic.
    fn build_suggestion(
        &self,
        _diagnostic: &Diagnostic,
        _snapshot: &Snapshot,
    ) -> Option<DiagnosticSuggestion> {
        None
    }
}

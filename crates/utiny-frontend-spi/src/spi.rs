//! Unified, segregated multi-language frontend SPI (`SPEC-SPI-001`, `ADR-014`, `ADR-015`).
//!
//! Decomposed into cohesive ISP traits (`FrontendMetadata`, `WorkspaceDiscoverer`,
//! `UnitCompiler`, `ProjectCompiler`, `DiagnosticCatalog`) with zero panicking
//! default methods.

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use utiny_base::diagnostic::{Diagnostic, DiagnosticLimits, DiagnosticSuggestion, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::diagnostic_explain::ExplainRule;
use utiny_base::source::Snapshot;
use utiny_base::workspace_model::{ModuleSnapshot, ProfileDescriptor, WorkspaceSnapshot};
use utiny_ir::ssa::{SsaModule, Verified};
use utiny_ir::v2::{ModuleIrV2, ProgramIrV2, VerifiedLibraryArchive, VerifiedModuleIrV2};

use crate::facts::AnalysisFacts;
use crate::{BodyCacheV2, LexCache};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompilationMode {
    WholeProjectV2,
    ModularV2,
    ModularSsaV3,
    NativeBridge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitGranularity {
    /// Each `ModuleSnapshot` compiles as one `.utmod` unit (e.g. modular package-based languages).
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
    pub body_cache_v2: Option<&'a mut dyn BodyCacheV2>,
}

pub struct FrontendProjectOutput {
    pub program: FrontendProgram,
    pub facts: AnalysisFacts,
    pub diagnostics: DiagnosticBag,
    pub package_interfaces: BTreeMap<String, (String, String)>,
}

/// Static identity, compilation strategy, and capability metadata for a frontend.
pub trait FrontendMetadata: Send + Sync {
    fn descriptor(&self) -> ProfileDescriptor;

    fn compilation_mode(&self) -> CompilationMode;

    /// Granularity for `CompilationMode::ModularV2` wave compilation.
    fn unit_granularity(&self) -> UnitGranularity {
        UnitGranularity::PerModule
    }

    /// Whether this frontend can compile the whole workspace through the
    /// modular unit pipeline.
    fn supports_modular_workspace(&self, _ws: &WorkspaceSnapshot) -> bool {
        true
    }

    /// Optional virtual stdlib archives pulled on demand by the generic IR v2 linker.
    fn stdlib_archives(&self, _ws: &WorkspaceSnapshot) -> Vec<&'static VerifiedLibraryArchive> {
        Vec::new()
    }

    fn entry_symbol(&self) -> &'static str {
        "main"
    }
}

/// Dependency-graph discovery contract for `utiny graph` and wave scheduling.
pub trait WorkspaceDiscoverer: Send + Sync {
    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag>;

    /// Fast module-level scheduling dependencies without full header graph expansion.
    fn extract_module_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<BTreeMap<String, Vec<String>>, DiagnosticBag> {
        Ok(self.extract_dependencies(ws)?.module_deps)
    }
}

/// Modular per-unit compilation capability (`CompilationMode::ModularV2`).
pub trait UnitCompiler: Send + Sync {
    fn prepare_unit_key(
        &self,
        ws: &WorkspaceSnapshot,
        module: &ModuleSnapshot,
        dep_interfaces: &BTreeMap<String, String>,
    ) -> Result<UnitCacheInput, DiagnosticBag>;

    fn compile_unit(&self, ctx: &UnitCompileContext<'_>) -> FrontendUnitOutput;
}

pub struct SsaUnitCompileContext<'a> {
    pub workspace: &'a WorkspaceSnapshot,
    pub module: &'a ModuleSnapshot,
    pub target_triple: &'a str,
    pub sysroot: Option<&'a str>,
    pub freestanding: bool,
    pub opt_level: u8,
    pub snapshot_id: &'a str,
    pub dep_interfaces: &'a BTreeMap<String, String>,
    pub shared_state: Option<&'a (dyn Any + Send + Sync)>,
    pub limits: DiagnosticLimits,
}

#[derive(Debug, Clone)]
pub struct FrontendSsaUnitOutput {
    pub module_id: String,
    pub source_digest: String,
    pub interface_digest: String,
    pub included_files: BTreeSet<String>,
    pub module: Option<SsaModule<Verified>>,
    pub diagnostics: DiagnosticBag,
}

#[derive(Debug, Clone, Default)]
pub struct UnitInlinedDiscovery {
    pub includer_to_siblings: BTreeMap<String, BTreeSet<String>>,
    pub included_files: BTreeSet<String>,
}

/// Modular per-unit compilation capability (`CompilationMode::ModularSsaV3`).
pub trait SsaUnitCompiler: Send + Sync {
    fn prepare_ssa_unit_key(
        &self,
        ws: &WorkspaceSnapshot,
        module: &ModuleSnapshot,
        target_triple: &str,
        sysroot: Option<&str>,
        dep_interfaces: &BTreeMap<String, String>,
    ) -> Result<UnitCacheInput, DiagnosticBag>;

    fn compile_ssa_unit(&self, ctx: &SsaUnitCompileContext<'_>) -> FrontendSsaUnitOutput;

    /// Discovers sibling source files actively included/inlined by `module`
    /// under the real frontend preprocessor semantics.
    #[allow(clippy::too_many_arguments)]
    fn discover_unit_inlined_deps(
        &self,
        _ws: &WorkspaceSnapshot,
        _module: &ModuleSnapshot,
        _target_triple: &str,
        _sysroot: Option<&str>,
        _freestanding: bool,
        _limits: DiagnosticLimits,
        _shared_state: Option<&(dyn Any + Send + Sync)>,
    ) -> UnitInlinedDiscovery {
        UnitInlinedDiscovery::default()
    }

    /// Seeds the resolved workspace-wide set of inlined sibling source files into
    /// `shared_state` before wave compilation begins.
    fn seed_inlined_sources(
        &self,
        _ws: &WorkspaceSnapshot,
        _target_triple: &str,
        _sysroot: Option<&str>,
        _freestanding: bool,
        _inlined: &BTreeSet<String>,
        _shared_state: Option<&(dyn Any + Send + Sync)>,
    ) {
    }
}

/// Whole-project compilation capability (`CompilationMode::WholeProjectV2`).
pub trait ProjectCompiler: Send + Sync {
    fn compile_project(&self, ctx: &mut ProjectCompileContext<'_>) -> FrontendProjectOutput;
}

/// Requested output form passed to an [`UpstreamBridge`] compiler.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BridgeBuildKind {
    #[default]
    CheckOnly,
    LlvmIr,
    Object,
    StaticLib,
    SharedLib,
    Executable,
}

/// Concrete narrow-waist artifact emitted by an [`UpstreamBridge`] frontend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeArtifact {
    Llvm18Ir {
        module_id: String,
        ir_text: String,
    },
    ForeignLlvmIr {
        module_id: String,
        llvm_major: u32,
        ir_text: String,
    },
    ObjectFile {
        name: String,
        bytes: Vec<u8>,
    },
    StaticArchive {
        name: String,
        bytes: Vec<u8>,
    },
    LinkedBinary {
        bytes: Vec<u8>,
    },
}

/// Canonical ABI type key and C header spelling reported across a bridge boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeAbiType {
    pub key: String,
    pub c_spelling: String,
}

/// Exported or imported function signature reported by an [`UpstreamBridge`] module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeAbiFunc {
    pub symbol: String,
    pub params: Vec<BridgeAbiType>,
    pub ret: Option<BridgeAbiType>,
    pub is_exported: bool,
    pub is_hidden: bool,
    #[serde(default)]
    pub is_weak: bool,
    pub source: Option<SourceSpan>,
}

/// Public ABI export/import surface of a single [`UpstreamBridge`] module.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeAbiSurface {
    pub module_id: String,
    pub language_profile: String,
    pub exports: Vec<BridgeAbiFunc>,
    pub imports: Vec<BridgeAbiFunc>,
    pub has_entry_main: bool,
}

/// Compilation inputs handed to [`UpstreamBridge::compile_bridge`].
pub struct BridgeCompileContext<'a> {
    pub workspace: &'a WorkspaceSnapshot,
    pub module: &'a ModuleSnapshot,
    pub target_triple: &'a str,
    pub sysroot: Option<&'a str>,
    pub freestanding: bool,
    pub opt_level: u8,
    pub debug: bool,
    pub pic: bool,
    pub lto: bool,
    pub build_kind: BridgeBuildKind,
    pub link_dirs: &'a [String],
    pub link_libs: &'a [String],
    pub sanitizers: &'a [String],
    pub snapshot_id: &'a str,
    pub dep_interfaces: &'a BTreeMap<String, String>,
    pub shared_state: Option<&'a (dyn Any + Send + Sync)>,
    pub is_mixed: bool,
    pub limits: DiagnosticLimits,
}

/// Output produced by [`UpstreamBridge::compile_bridge`].
#[derive(Debug, Clone)]
pub struct BridgeCompileOutput {
    pub module_id: String,
    pub source_digest: String,
    pub interface_digest: String,
    pub ssa_modules: Vec<SsaModule<Verified>>,
    pub artifacts: Vec<BridgeArtifact>,
    pub abi_surface: BridgeAbiSurface,
    pub extra_link_libs: Vec<String>,
    pub extra_link_args: Vec<String>,
    pub diagnostics: DiagnosticBag,
}

/// Thin upstream toolchain bridge capability (`CompilationMode::NativeBridge`).
pub trait UpstreamBridge: Send + Sync {
    fn compile_bridge(&self, ctx: &BridgeCompileContext<'_>) -> BridgeCompileOutput;
}

/// Frontend-contributed diagnostic explanation rules and fix-it suggestions.
pub trait DiagnosticCatalog: Send + Sync {
    fn explain_rules(&self) -> Vec<ExplainRule> {
        Vec::new()
    }

    fn build_suggestion(
        &self,
        _diagnostic: &Diagnostic,
        _snapshot: &Snapshot,
    ) -> Option<DiagnosticSuggestion> {
        None
    }
}

/// Object-safe frontend composition trait backed by segregated capabilities.
/// Frontends return `Some(self)` only for the compilation mode(s) they actually
/// implement — the driver checks the returned `Option` and reports `E-SPI-MODE`
/// cleanly on mismatch.
pub trait LanguageFrontend: FrontendMetadata + WorkspaceDiscoverer + DiagnosticCatalog {
    fn as_unit_compiler(&self) -> Option<&dyn UnitCompiler> {
        None
    }

    fn as_ssa_unit_compiler(&self) -> Option<&dyn SsaUnitCompiler> {
        None
    }

    fn as_project_compiler(&self) -> Option<&dyn ProjectCompiler> {
        None
    }

    fn as_upstream_bridge(&self) -> Option<&dyn UpstreamBridge> {
        None
    }

    /// Optional per-compilation shared read/cache state (e.g. cached lexed system headers).
    fn create_shared_state(&self) -> Option<Arc<dyn Any + Send + Sync>> {
        None
    }
}

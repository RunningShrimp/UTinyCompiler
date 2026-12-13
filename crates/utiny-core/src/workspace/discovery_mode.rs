use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryMode {
    #[default]
    Explicit,
    GoMod,
    CompileCommands,
    PyProject,
    CMake,
    CargoToml,
}

/// Declarative cross-module import of a schema_version 2 manifest (SPEC-ABI-001 7.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleImportSpec {
    pub symbol: String,
    pub module: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleSpec {
    pub id: String,
    #[serde(default)]
    pub dir: Option<String>,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub include_dirs: Vec<String>,
    #[serde(default)]
    pub defines: BTreeMap<String, String>,
    /// Language profile of this module; empty inherits the workspace profile.
    ///
    /// Only legal in a schema_version 2 manifest, where modules may use
    /// different profiles (SPEC-ABI-001 7.5 / BOUND-14).
    #[serde(default)]
    pub language_profile: String,
    /// Public symbols this module promises to export (schema_version 2 only).
    #[serde(default)]
    pub exports: Vec<String>,
    /// Symbols this module consumes from other modules (schema_version 2 only).
    #[serde(default)]
    pub imports: Vec<ModuleImportSpec>,
    /// Per-module target triple override; must equal the workspace triple
    /// (BOUND-15), so a differing value is an E-ABI-IDENT-MISMATCH.
    #[serde(default)]
    pub target_triple: Option<String>,
    /// Per-module abi id override; must equal the workspace abi id (BOUND-15).
    #[serde(default)]
    pub abi: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceConfig {
    #[serde(default)]
    pub discovery: DiscoveryMode,
    #[serde(default)]
    pub module_path: Option<String>,
    #[serde(default)]
    pub modules: Vec<ModuleSpec>,
    #[serde(default)]
    pub include_dirs: Vec<String>,
    #[serde(default)]
    pub defines: BTreeMap<String, String>,
    #[serde(default)]
    pub forced_includes: Vec<String>,
    #[serde(default = "default_true")]
    pub stdlib: bool,
    #[serde(default)]
    pub entry_module: Option<String>,
    /// Present only for a schema_version 2 mixed-language manifest.
    #[serde(default)]
    pub schema_version: Option<u32>,
    /// Workspace abi id from a schema_version 2 manifest.
    #[serde(default)]
    pub abi: Option<String>,
    /// Workspace target triple from a schema_version 2 manifest.
    #[serde(default)]
    pub target_triple: Option<String>,
}

pub(super) fn default_true() -> bool {
    true
}

#[derive(Debug, Clone)]
pub struct ModuleSnapshot {
    pub module_id: String,
    /// Resolved language profile of this module (workspace profile for v1).
    pub language_profile: String,
    pub dir: Option<String>,
    pub files: Vec<String>,
    pub include_dirs: Vec<String>,
    pub defines: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct WorkspaceSnapshot {
    pub snapshot: Snapshot,
    pub discovery: DiscoveryMode,
    pub module_path: Option<String>,
    pub modules: Vec<ModuleSnapshot>,
    pub headers: Vec<CapturedFile>,
    pub include_dirs: Vec<String>,
    pub defines: BTreeMap<String, String>,
    pub stdlib: bool,
    pub entry_module: Option<String>,
    pub forced_includes: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct CompileCommandEntry {
    pub(super) directory: String,
    pub(super) file: String,
    #[serde(default)]
    pub(super) arguments: Vec<String>,
    #[serde(default)]
    pub(super) command: Option<String>,
}

//! Pure zero-IO workspace, manifest, and profile descriptor models.
//!
//! Contains NO filesystem access, NO global mutable lock, and NO
//! language-specific profile identifiers.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::diagnostic::{Diagnostic, DiagnosticResult};
use crate::source::{CapturedFile, Snapshot};

/// Only supported compilation target in v2.0.
pub const TARGET_NATIVE: &str = "native";

/// IR representation version supported by a frontend profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IrVersion {
    V2,
    V3,
}

/// Entry-point signature contract for `main`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntrySignaturePolicy {
    I32Return,
    UnitReturn,
    AnyScalarOrUnit,
}

/// Static descriptor advertised by a language frontend (zero global state).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileDescriptor {
    pub profile: String,
    pub language_family: String,
    pub target: String,
    pub ir_version: IrVersion,
    pub supports_workspace_manifest: bool,
    pub allow_inserted_lex_spans: bool,
    pub header_extensions: Vec<String>,
    pub source_extensions: Vec<String>,
    pub entry_policy: EntrySignaturePolicy,
    pub supports_stdlib: bool,
    pub supports_parallel_modules: bool,
    pub supports_multi_error_recovery: bool,
}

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

/// Declarative cross-module import of a `schema_version: 2` manifest (SPEC-ABI-001 7.5).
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
    #[serde(default)]
    pub language_profile: String,
    #[serde(default)]
    pub exports: Vec<String>,
    #[serde(default)]
    pub imports: Vec<ModuleImportSpec>,
    #[serde(default)]
    pub target_triple: Option<String>,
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
    #[serde(default)]
    pub schema_version: Option<u32>,
    #[serde(default)]
    pub abi: Option<String>,
    #[serde(default)]
    pub target_triple: Option<String>,
    #[serde(default)]
    pub std: Option<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone)]
pub struct ModuleSnapshot {
    pub module_id: String,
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
    pub language_standard: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub language_profile: String,
    pub target: String,
    pub files: Vec<String>,
}

/// Validates that `target` is `"native"`, emitting migration hints for removed VMs.
pub fn validate_target(target: &str) -> DiagnosticResult<()> {
    match target {
        TARGET_NATIVE => Ok(()),
        other if other.starts_with("utiny-vm") => Err(Diagnostic::target_limitation(
            "E-TARGET-UNSUPPORTED",
            format!("target `{other}` has been removed with the built-in VM"),
            "use `native`",
        )),
        _ => Err(Diagnostic::target_limitation(
            "E-TARGET-UNSUPPORTED",
            format!("unsupported compilation target: {target}"),
            "use `native`",
        )),
    }
}

/// Validates that a manifest logical path is relative, normalized, and non-escaping.
pub fn validate_logical_path(path: &str) -> DiagnosticResult<()> {
    let invalid = path.is_empty()
        || path.contains('\\')
        || path.contains('\0')
        || path.starts_with('/')
        || (path.len() >= 2
            && path.as_bytes()[1] == b':'
            && path.as_bytes()[0].is_ascii_alphabetic())
        || path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..");
    if invalid {
        return Err(Diagnostic::project_config(
            "E-PROJECT-INVALID-PATH",
            format!("manifest path is not a safe root-relative file path: {path}"),
            "use a non-empty slash-separated path without '.', '..', '\\' or absolute prefixes",
        ));
    }
    Ok(())
}

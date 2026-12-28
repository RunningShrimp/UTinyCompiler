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
    #[serde(default)]
    pub freestanding: bool,
    #[serde(default)]
    pub unsigned_char: bool,
    #[serde(default)]
    pub short_wchar: bool,
    #[serde(default)]
    pub undefs: Vec<String>,
    #[serde(default)]
    pub codegen_flags: Vec<String>,
}

fn default_true() -> bool {
    true
}

/// Returns `true` when `flag` is in the strict allowlist of dialect/codegen flags
/// permitted for native LLVM object emission.
pub fn is_allowlisted_codegen_flag(flag: &str) -> bool {
    matches!(
        flag,
        "-mcmodel=kernel"
            | "-mcmodel=small"
            | "-mcmodel=medium"
            | "-mcmodel=large"
            | "-mno-red-zone"
            | "-mno-sse"
            | "-mno-mmx"
            | "-mno-sse2"
            | "-mno-3dnow"
            | "-mno-avx"
            | "-mno-avx2"
            | "-mno-80387"
            | "-mno-fp-ret-in-387"
            | "-mstack-alignment=8"
            | "-mstack-alignment=16"
            | "-mskip-rax-setup"
            | "-fno-PIE"
            | "-fno-pie"
            | "-fno-PIC"
            | "-fno-pic"
            | "-fPIE"
            | "-fpie"
            | "-fPIC"
            | "-fpic"
            | "-fno-asynchronous-unwind-tables"
            | "-fno-stack-protector"
            | "-fomit-frame-pointer"
            | "-fno-omit-frame-pointer"
            | "-fcf-protection=none"
            | "-fno-delete-null-pointer-checks"
            | "-ftrivial-auto-var-init=zero"
            | "-fno-strict-overflow"
            | "-fwrapv"
            | "-falign-functions=16"
            | "-falign-loops=1"
            | "-fno-function-sections"
            | "-fno-data-sections"
    )
}

/// Validates and deduplicates `codegen_flags` against [`is_allowlisted_codegen_flag`],
/// keeping the last occurrence so toggling flags (e.g. `-fno-PIE -fPIE`) preserves precedence.
pub fn validate_codegen_flags(flags: &[String]) -> DiagnosticResult<Vec<String>> {
    let mut out: Vec<String> = Vec::with_capacity(flags.len());
    for raw in flags {
        let f = raw.trim();
        if !is_allowlisted_codegen_flag(f) {
            return Err(Diagnostic::project_config(
                "E-PROJECT-CODEGEN-FLAG",
                format!("unsupported or disallowed codegen flag `{f}`"),
                "only allowlisted compiler dialect/codegen flags are permitted in `codegen_flags`",
            ));
        }
        out.retain(|existing| existing != f);
        out.push(f.to_owned());
    }
    Ok(out)
}

/// Returns `true` when the last PIC/PIE flag in `flags` explicitly disables PIC/PIE emission.
pub fn codegen_flags_disable_pic(flags: &[String]) -> bool {
    flags
        .iter()
        .rev()
        .find_map(|f| match f.as_str() {
            "-fno-PIE" | "-fno-pie" | "-fno-PIC" | "-fno-pic" => Some(true),
            "-fPIE" | "-fpie" | "-fPIC" | "-fpic" => Some(false),
            _ => None,
        })
        .unwrap_or(false)
}

/// Returns the ELF PIE level (`2` for `-fPIE`, `1` for `-fpie`, `0` otherwise)
/// determined by the last PIC/PIE flag in `flags`.
pub fn codegen_flags_pie_level(flags: &[String]) -> u8 {
    flags
        .iter()
        .rev()
        .find_map(|f| match f.as_str() {
            "-fPIE" => Some(2),
            "-fpie" => Some(1),
            "-fPIC" | "-fpic" | "-fno-PIE" | "-fno-pie" | "-fno-PIC" | "-fno-pic" => Some(0),
            _ => None,
        })
        .unwrap_or(0)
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
    pub freestanding: bool,
    pub unsigned_char: bool,
    pub short_wchar: bool,
    pub undefs: Vec<String>,
    pub codegen_flags: Vec<String>,
    pub root_dir: Option<String>,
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

#[cfg(test)]
mod tests {
    use crate::workspace_model::{
        codegen_flags_disable_pic, codegen_flags_pie_level, is_allowlisted_codegen_flag,
        validate_codegen_flags,
    };

    #[test]
    fn test_v2_3a4_22_pic_pie_codegen_flags_allowlist() {
        for flag in ["-fPIE", "-fpie", "-fPIC", "-fpic"] {
            assert!(
                is_allowlisted_codegen_flag(flag),
                "expected {flag} to be allowlisted"
            );
        }
        for bad in ["-O99", "-Wl,--as-needed", "-flto=full"] {
            assert!(
                !is_allowlisted_codegen_flag(bad),
                "expected {bad} to be rejected"
            );
        }
        assert!(codegen_flags_disable_pic(&["-fno-PIE".to_owned()]));
        assert!(!codegen_flags_disable_pic(&[
            "-fno-PIE".to_owned(),
            "-fPIE".to_owned()
        ]));
        assert!(codegen_flags_disable_pic(&[
            "-fPIE".to_owned(),
            "-fno-pie".to_owned()
        ]));
        assert!(!codegen_flags_disable_pic(&[
            "-fno-PIC".to_owned(),
            "-fpic".to_owned()
        ]));
        assert!(codegen_flags_disable_pic(&[
            "-fno-PIE".to_owned(),
            "-fPIE".to_owned(),
            "-fno-PIE".to_owned()
        ]));
        let validated = validate_codegen_flags(&[
            "-fno-PIE".to_owned(),
            "-fPIE".to_owned(),
            "-fno-PIE".to_owned(),
        ])
        .expect("validate toggling pic flags");
        assert!(codegen_flags_disable_pic(&validated));
        assert!(!codegen_flags_disable_pic(&[]));
    }

    #[test]
    fn test_v2_3a4_24_codegen_flags_pie_level() {
        assert_eq!(
            codegen_flags_pie_level(&["-fPIC".to_owned(), "-fPIE".to_owned()]),
            2
        );
        assert_eq!(
            codegen_flags_pie_level(&["-fPIE".to_owned(), "-fPIC".to_owned()]),
            0
        );
        assert_eq!(
            codegen_flags_pie_level(&["-fPIE".to_owned(), "-fno-PIE".to_owned()]),
            0
        );
        assert_eq!(
            codegen_flags_pie_level(&["-fno-PIE".to_owned(), "-fpie".to_owned()]),
            1
        );
        assert_eq!(codegen_flags_pie_level(&[]), 0);
    }
}

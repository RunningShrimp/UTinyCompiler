//! Manifest v1/v2 loading and validation.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use utiny_abi::{ABI_ID, SUPPORTED_TARGET_TRIPLES};
use utiny_base::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_base::workspace_model::{
    DiscoveryMode, Manifest, ModuleSpec, TARGET_NATIVE, WorkspaceConfig, validate_logical_path,
    validate_target,
};
use utiny_frontends::registry::FrontendRegistry;

use super::discovery::{
    discover_cargo_root, discover_cmake_root, discover_compile_commands, discover_go_mod_root,
    discover_pyproject_root,
};
use super::{
    ProjectInput, validate_profile_target_pair_with_registry, validate_profile_with_registry,
};

// --- manifest ---
// Manifest v1/v2 loading and validation.

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawWorkspaceManifest {
    pub(crate) language_profile: String,
    pub(crate) target: String,
    #[serde(default)]
    pub(crate) files: Vec<String>,
    #[serde(default)]
    pub(crate) discovery: Option<DiscoveryMode>,
    #[serde(default)]
    pub(crate) module_path: Option<String>,
    #[serde(default)]
    pub(crate) modules: Vec<ModuleSpec>,
    #[serde(default)]
    pub(crate) include_dirs: Vec<String>,
    #[serde(default)]
    pub(crate) defines: BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) forced_includes: Vec<String>,
    #[serde(default)]
    pub(crate) stdlib: Option<bool>,
    #[serde(default)]
    pub(crate) entry_module: Option<String>,
    #[serde(default)]
    pub(crate) schema_version: Option<u32>,
    #[serde(default)]
    pub(crate) abi: Option<String>,
    #[serde(default)]
    pub(crate) target_triple: Option<String>,
    #[serde(default)]
    pub(crate) std: Option<String>,
    #[serde(default)]
    pub(crate) freestanding: bool,
    #[serde(default)]
    pub(crate) unsigned_char: bool,
    #[serde(default)]
    pub(crate) short_wchar: bool,
    #[serde(default)]
    pub(crate) undefs: Vec<String>,
    #[serde(default)]
    pub(crate) codegen_flags: Vec<String>,
}

pub(crate) fn load_manifest_file(path: &Path) -> DiagnosticResult<ProjectInput> {
    load_manifest_file_with_registry(path, FrontendRegistry::builtin())
}

pub(crate) fn load_manifest_file_with_registry(
    path: &Path,
    registry: &FrontendRegistry,
) -> DiagnosticResult<ProjectInput> {
    let bytes = fs::read(path).map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-MANIFEST",
            format!("manifest cannot be read: {error}"),
            "provide a readable project.json manifest",
        )
    })?;
    let raw: RawWorkspaceManifest = serde_json::from_slice(&bytes).map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-MANIFEST",
            format!("manifest is not valid JSON or contains unknown fields: {error}"),
            "check manifest syntax against the language profile schema",
        )
    })?;
    let root = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();

    let schema_version = raw.schema_version.unwrap_or(1);
    if schema_version == MANIFEST_SCHEMA_VERSION {
        return load_v2(root, raw, registry);
    }
    if schema_version != 1 {
        return Err(version_missing(format!(
            "unsupported workspace manifest schema_version: {schema_version}"
        )));
    }
    load_v1(root, raw, registry)
}

/// Loads a v1 manifest: no schema_version, one language_profile for the whole
/// workspace, byte-identical to the pre-v2 behavior (BOUND-13).
pub(super) fn validate_language_standard(profile: &str, std_flag: &str) -> DiagnosticResult<()> {
    let std_flag = std_flag.trim();
    let canonical = utiny_frontends::profiles::canonical_profile(profile).0;
    match canonical {
        "c" => match std_flag {
            "c11" | "c23" | "gnu11" | "c11-native" => Ok(()),
            _ => Err(Diagnostic::project_config(
                "E-PROJECT-MANIFEST",
                format!("unsupported `--std {std_flag}` for language profile `{profile}`"),
                "supported C standards are `c11`, `c23`, `gnu11`, or `c11-native`",
            )),
        },
        "cpp" => match std_flag {
            "c++17" | "c++20" | "c++23" | "gnu++17" | "gnu++20" | "gnu++23" => Ok(()),
            _ => Err(Diagnostic::project_config(
                "E-PROJECT-MANIFEST",
                format!("unsupported `--std {std_flag}` for language profile `{profile}`"),
                "supported C++ standards are `c++17`, `c++20`, `c++23`, `gnu++17`, `gnu++20`, or `gnu++23`",
            )),
        },
        "go" => match std_flag {
            "go1.22" | "go122" | "go1.24" | "go124" | "go1.27" | "go127" => Ok(()),
            _ => Err(Diagnostic::project_config(
                "E-PROJECT-MANIFEST",
                format!("unsupported `--std {std_flag}` for language profile `{profile}`"),
                "supported Go standards are `go1.22`, `go122`, `go1.24`, `go124`, `go1.27`, or `go127`",
            )),
        },
        "rust" => match std_flag {
            "2024" | "2021" | "2018" | "rust2024" | "rust2021" => Ok(()),
            _ => Err(Diagnostic::project_config(
                "E-PROJECT-MANIFEST",
                format!("unsupported `--std {std_flag}` for language profile `{profile}`"),
                "supported Rust editions are `2024`, `2021`, `2018`, `rust2024`, or `rust2021`",
            )),
        },
        _ => Err(Diagnostic::project_config(
            "E-PROJECT-MANIFEST",
            format!("language profile `{profile}` does not support `--std {std_flag}`"),
            "omit `--std` for this language profile",
        )),
    }
}

fn load_v1(
    root: PathBuf,
    raw: RawWorkspaceManifest,
    registry: &FrontendRegistry,
) -> DiagnosticResult<ProjectInput> {
    let ws_canonical = utiny_frontends::profiles::canonical_profile(&raw.language_profile).0;
    let mixed_profiles = raw.modules.iter().any(|m| {
        !m.language_profile.is_empty()
            && utiny_frontends::profiles::canonical_profile(&m.language_profile).0 != ws_canonical
    });
    if mixed_profiles {
        return Err(version_missing(format!(
            "modules of this {} workspace use more than one language_profile; mixed-language workspaces require schema_version 2",
            raw.language_profile
        )));
    }
    let v2_only_fields = raw.abi.is_some()
        || raw.target_triple.is_some()
        || raw.modules.iter().any(|m| {
            !m.exports.is_empty()
                || !m.imports.is_empty()
                || m.target_triple.is_some()
                || m.abi.is_some()
        });
    if v2_only_fields {
        return Err(version_missing(
            "workspace manifest uses schema_version 2 ABI fields without declaring schema_version 2"
                .to_owned(),
        ));
    }

    let has_v3_fields = raw.discovery.is_some()
        || raw.module_path.is_some()
        || !raw.modules.is_empty()
        || !raw.include_dirs.is_empty()
        || !raw.defines.is_empty()
        || raw.stdlib.is_some()
        || raw.entry_module.is_some()
        || raw.std.is_some();

    let supports_ws = registry
        .lookup_descriptor(&raw.language_profile)
        .is_some_and(|d| d.supports_workspace_manifest);
    if !supports_ws {
        if has_v3_fields {
            return Err(Diagnostic::project_config(
                "E-PROJECT-MANIFEST",
                format!(
                    "0.3 workspace fields are not allowed in {} manifest",
                    raw.language_profile
                ),
                "use c11/0.3 or go1/0.3 for extended workspace fields, or remove them for 0.1/0.2",
            ));
        }
        return Ok(ProjectInput::from_manifest(
            root,
            Manifest {
                language_profile: raw.language_profile,
                target: raw.target,
                files: raw.files,
            },
        ));
    }

    validate_profile_with_registry(&raw.language_profile, registry)?;
    validate_target(&raw.target)?;
    validate_profile_target_pair_with_registry(&raw.language_profile, &raw.target, registry)?;
    if let Some(std_flag) = raw.std.as_deref() {
        validate_language_standard(&raw.language_profile, std_flag)?;
    }

    let std_override = raw.std;
    match raw.discovery.unwrap_or(DiscoveryMode::Explicit) {
        DiscoveryMode::GoMod => {
            discover_go_mod_root(root).map(|i| i.with_language_standard(std_override))
        }
        DiscoveryMode::CompileCommands => {
            let cc = root.join("compile_commands.json");
            discover_compile_commands(root, cc).map(|i| i.with_language_standard(std_override))
        }
        DiscoveryMode::PyProject => {
            discover_pyproject_root(root).map(|i| i.with_language_standard(std_override))
        }
        DiscoveryMode::CMake => {
            discover_cmake_root(root).map(|i| i.with_language_standard(std_override))
        }
        DiscoveryMode::CargoToml => {
            discover_cargo_root(root).map(|i| i.with_language_standard(std_override))
        }
        DiscoveryMode::Explicit => {
            let mut seen_ids = BTreeSet::new();
            let mut modules = raw.modules;
            if modules.is_empty() && !raw.files.is_empty() {
                modules.push(ModuleSpec {
                    id: raw.module_path.clone().unwrap_or_else(|| "main".to_owned()),
                    dir: None,
                    files: raw.files.clone(),
                    include_dirs: raw.include_dirs.clone(),
                    defines: raw.defines.clone(),
                    language_profile: raw.language_profile.clone(),
                    exports: Vec::new(),
                    imports: Vec::new(),
                    target_triple: None,
                    abi: None,
                });
            }
            let mut all_files = Vec::new();
            for m in &modules {
                if !seen_ids.insert(m.id.clone()) {
                    return Err(Diagnostic::project_config(
                        "E-PROJECT-MODULE-DUP",
                        format!("duplicate module id in workspace manifest: {}", m.id),
                        "assign each module a unique id",
                    ));
                }
                for f in &m.files {
                    validate_logical_path(f)?;
                    all_files.push(f.clone());
                }
                for inc in &m.include_dirs {
                    validate_logical_path(inc)?;
                }
            }
            for inc in &raw.include_dirs {
                validate_logical_path(inc)?;
            }
            for inc in &raw.forced_includes {
                validate_logical_path(inc)?;
            }
            if all_files.is_empty() {
                return Err(Diagnostic::project_config(
                    "E-PROJECT-EMPTY-MANIFEST",
                    "workspace manifest contains no source files",
                    "list source files in 'files' or 'modules'",
                ));
            }
            let codegen_flags =
                utiny_base::workspace_model::validate_codegen_flags(&raw.codegen_flags)?;
            let cfg = WorkspaceConfig {
                discovery: DiscoveryMode::Explicit,
                module_path: raw.module_path,
                modules,
                include_dirs: raw.include_dirs,
                defines: raw.defines,
                forced_includes: raw.forced_includes,
                stdlib: raw.stdlib.unwrap_or(true),
                entry_module: raw.entry_module,
                schema_version: None,
                abi: None,
                target_triple: None,
                std: std_override,
                freestanding: raw.freestanding,
                unsigned_char: raw.unsigned_char,
                short_wchar: raw.short_wchar,
                undefs: raw.undefs,
                codegen_flags,
            };
            Ok(ProjectInput {
                root,
                manifest: Manifest {
                    language_profile: raw.language_profile,
                    target: raw.target,
                    files: all_files,
                },
                workspace: Some(cfg),
            })
        }
    }
}

/// Workspace manifest schema that carries per-module language profiles.
pub(crate) const MANIFEST_SCHEMA_VERSION: u32 = 2;

pub(crate) fn abi_manifest_error(
    code: &str,
    stage: &str,
    message: String,
    help: String,
) -> Box<Diagnostic> {
    let mut diag = Diagnostic::project_config(code, message, help);
    diag.stage = stage.to_owned();
    diag
}

pub(crate) fn version_missing(message: String) -> Box<Diagnostic> {
    abi_manifest_error(
        "E-ABI-VERSION-MISSING",
        "module_load",
        message,
        "declare \"schema_version\": 2 and give every module an explicit language_profile for a mixed-language workspace (SPEC-ABI-001 7.5)"
            .to_owned(),
    )
}

fn ident_mismatch(message: String) -> Box<Diagnostic> {
    abi_manifest_error(
        "E-ABI-IDENT-MISMATCH",
        "link",
        message,
        "one workspace shares a single abi id and target triple; remove the per-module override (ABI-BOUND-15)"
            .to_owned(),
    )
}

pub(crate) fn manifest_error(message: String, help: &str) -> Box<Diagnostic> {
    Diagnostic::project_config("E-PROJECT-MANIFEST", message, help)
}

fn validate_target_triple(triple: &str) -> DiagnosticResult<()> {
    if SUPPORTED_TARGET_TRIPLES.contains(&triple) {
        return Ok(());
    }
    Err(abi_manifest_error(
        "E-ABI-TARGET-UNSUPPORTED",
        "link",
        format!("unsupported target triple in workspace manifest: {triple}"),
        format!("use one of: {}", SUPPORTED_TARGET_TRIPLES.join(", ")),
    ))
}

/// Builds the project input of a schema_version 2 mixed-language manifest.
///
/// Two shapes are legal (SPEC-ABI-001 7.5): an explicit `modules` list where
/// every module carries its own language_profile, or a `go_mod` /
/// `compile_commands` discovery whose discovered packages and translation
/// units become modules of the discovered profile under the workspace abi
/// identity. Other discovery modes keep the v1 single-profile shape.
pub(crate) fn load_v2(
    root: PathBuf,
    mut raw: RawWorkspaceManifest,
    registry: &FrontendRegistry,
) -> DiagnosticResult<ProjectInput> {
    let abi = raw.abi.clone().unwrap_or_else(|| ABI_ID.to_owned());
    if abi != ABI_ID {
        return Err(version_missing(format!(
            "unsupported abi id in workspace manifest: {abi:?}; this toolchain implements {ABI_ID}"
        )));
    }
    let workspace_triple = raw.target_triple.clone();
    let target = if raw.target == "native" {
        let triple = workspace_triple.as_deref().ok_or_else(|| {
            manifest_error(
                "target native requires a target_triple in a schema_version 2 manifest".to_owned(),
                &format!(
                    "add \"target_triple\": one of {}",
                    SUPPORTED_TARGET_TRIPLES.join(", ")
                ),
            )
        })?;
        validate_target_triple(triple)?;
        TARGET_NATIVE.to_owned()
    } else {
        validate_target(&raw.target)?;
        if let Some(triple) = workspace_triple.as_deref() {
            validate_target_triple(triple)?;
        }
        raw.target.clone()
    };
    validate_profile_with_registry(&raw.language_profile, registry)?;
    validate_profile_target_pair_with_registry(&raw.language_profile, &target, registry)?;

    match raw.discovery {
        Some(mode @ (DiscoveryMode::GoMod | DiscoveryMode::CompileCommands)) => {
            return load_v2_discovered(root, raw, mode, abi, target, workspace_triple, registry);
        }
        Some(DiscoveryMode::Explicit) | None => {}
        Some(mode) => {
            return Err(manifest_error(
                format!(
                    "schema_version 2 discovery supports \"go_mod\" and \"compile_commands\", not {mode:?}; other discovery modes stay on schema_version 1"
                ),
                "set discovery \"go_mod\" or \"compile_commands\" under schema_version 2, or drop schema_version for pyproject/cmake/cargo_toml discovery",
            ));
        }
    }

    if raw.modules.is_empty() && !raw.files.is_empty() {
        raw.modules.push(ModuleSpec {
            id: raw.module_path.clone().unwrap_or_else(|| "main".to_owned()),
            dir: None,
            files: raw.files.clone(),
            include_dirs: raw.include_dirs.clone(),
            defines: raw.defines.clone(),
            language_profile: raw.language_profile.clone(),
            exports: Vec::new(),
            imports: Vec::new(),
            target_triple: None,
            abi: None,
        });
    }
    if raw.modules.is_empty() {
        return Err(Diagnostic::project_config(
            "E-PROJECT-EMPTY-MANIFEST",
            "workspace manifest contains no modules or source files",
            "list modules with their files, or list source files in 'files'",
        ));
    }

    let mut profiles = Vec::with_capacity(raw.modules.len());
    for m in &raw.modules {
        let profile = if m.language_profile.is_empty() {
            raw.language_profile.clone()
        } else {
            m.language_profile.clone()
        };
        validate_profile_with_registry(&profile, registry)?;
        validate_profile_target_pair_with_registry(&profile, &target, registry)?;
        if let Some(triple) = m.target_triple.as_deref() {
            validate_target_triple(triple)?;
            if workspace_triple.as_deref() != Some(triple) {
                return Err(ident_mismatch(format!(
                    "module {:?} overrides target_triple {triple:?}, but the workspace shares {workspace_triple:?}",
                    m.id
                )));
            }
        }
        if let Some(module_abi) = m.abi.as_deref() {
            if module_abi != abi {
                return Err(ident_mismatch(format!(
                    "module {:?} overrides abi {module_abi:?}, but the workspace shares {abi:?}",
                    m.id
                )));
            }
        }
        profiles.push(profile);
    }

    let mut seen_ids = BTreeSet::new();
    let mut all_files = Vec::new();
    for (m, profile) in raw.modules.iter_mut().zip(profiles) {
        m.language_profile = profile;
        if !seen_ids.insert(m.id.clone()) {
            return Err(Diagnostic::project_config(
                "E-PROJECT-MODULE-DUP",
                format!("duplicate module id in workspace manifest: {}", m.id),
                "assign each module a unique id",
            ));
        }
        for f in &m.files {
            validate_logical_path(f)?;
            all_files.push(f.clone());
        }
        for inc in &m.include_dirs {
            validate_logical_path(inc)?;
        }
    }
    for inc in &raw.include_dirs {
        validate_logical_path(inc)?;
    }
    for inc in &raw.forced_includes {
        validate_logical_path(inc)?;
    }
    if all_files.is_empty() {
        return Err(Diagnostic::project_config(
            "E-PROJECT-EMPTY-MANIFEST",
            "workspace manifest contains no source files",
            "list source files in 'files' or 'modules'",
        ));
    }

    let entry_index = match raw.entry_module.as_deref() {
        Some(id) => raw.modules.iter().position(|m| m.id == id).ok_or_else(|| {
            manifest_error(
                format!("entry_module {id:?} does not name a listed module"),
                "set entry_module to one of the module ids in this manifest",
            )
        })?,
        None => 0,
    };
    let entry_profile = raw.modules[entry_index].language_profile.clone();
    if let Some(std_flag) = raw.std.as_deref() {
        validate_language_standard(&entry_profile, std_flag)?;
    }
    let codegen_flags = utiny_base::workspace_model::validate_codegen_flags(&raw.codegen_flags)?;
    let cfg = WorkspaceConfig {
        discovery: DiscoveryMode::Explicit,
        module_path: raw.module_path,
        modules: raw.modules,
        include_dirs: raw.include_dirs,
        defines: raw.defines,
        forced_includes: raw.forced_includes,
        stdlib: raw.stdlib.unwrap_or(true),
        entry_module: raw.entry_module,
        schema_version: Some(MANIFEST_SCHEMA_VERSION),
        abi: Some(abi),
        target_triple: workspace_triple,
        std: raw.std,
        freestanding: raw.freestanding,
        unsigned_char: raw.unsigned_char,
        short_wchar: raw.short_wchar,
        undefs: raw.undefs,
        codegen_flags,
    };
    Ok(ProjectInput {
        root,
        manifest: Manifest {
            language_profile: entry_profile,
            target,
            files: all_files,
        },
        workspace: Some(cfg),
    })
}

/// Upgrades a v1-shaped discovery result into the schema_version 2 shape:
/// the discovered packages or translation units all adopt the discovered
/// profile, and the workspace carries the v2 abi identity (SPEC-ABI-001 7.5).
pub(crate) fn load_v2_discovered(
    root: PathBuf,
    raw: RawWorkspaceManifest,
    mode: DiscoveryMode,
    abi: String,
    target: String,
    workspace_triple: Option<String>,
    registry: &FrontendRegistry,
) -> DiagnosticResult<ProjectInput> {
    if !raw.modules.is_empty() {
        return Err(manifest_error(
            "schema_version 2 discovery and explicit modules cannot be combined".to_owned(),
            "list modules explicitly and drop discovery, or keep discovery and drop \"modules\"",
        ));
    }
    if !raw.files.is_empty()
        || !raw.include_dirs.is_empty()
        || !raw.defines.is_empty()
        || !raw.forced_includes.is_empty()
    {
        return Err(manifest_error(
            "discovery scans the source tree; \"files\", \"include_dirs\", \"defines\" and \"forced_includes\" cannot be combined with it".to_owned(),
            "remove the explicit file lists, or list modules explicitly without discovery",
        ));
    }
    let mut input = if mode == DiscoveryMode::GoMod {
        discover_go_mod_root(root)
    } else {
        let cc_path = root.join("compile_commands.json");
        discover_compile_commands(root, cc_path)
    }?;
    let discovered_profile = input.manifest.language_profile.clone();
    validate_profile_with_registry(&discovered_profile, registry)?;
    validate_profile_target_pair_with_registry(&discovered_profile, &target, registry)?;
    if !raw.language_profile.is_empty()
        && utiny_frontends::profiles::canonical_profile(&raw.language_profile).0
            != utiny_frontends::profiles::canonical_profile(&discovered_profile).0
    {
        return Err(manifest_error(
            format!(
                "workspace language_profile {:?} does not match the {:?} profile that discovery produces",
                raw.language_profile, discovered_profile
            ),
            &format!(
                "declare \"language_profile\": {discovered_profile:?}, or drop the field to inherit the discovered profile"
            ),
        ));
    }
    let discovered_target = input.manifest.target.clone();
    if discovered_target != target {
        return Err(manifest_error(
            format!(
                "workspace target {target:?} does not match the {discovered_target:?} target that discovery produces"
            ),
            &format!(
                "drop \"target\" and \"target_triple\", or set \"target\": {discovered_target:?}"
            ),
        ));
    }
    let cfg = input
        .workspace
        .as_mut()
        .expect("discovery adapters always build a workspace config");
    for module in &mut cfg.modules {
        module.language_profile = discovered_profile.clone();
    }
    if let Some(entry) = raw.entry_module {
        if !cfg.modules.iter().any(|module| module.id == entry) {
            let ids = cfg
                .modules
                .iter()
                .map(|module| module.id.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(manifest_error(
                format!("entry_module {entry:?} does not name a discovered module"),
                &format!("set entry_module to one of the discovered modules: {ids}"),
            ));
        }
        cfg.entry_module = Some(entry);
    }
    if let Some(std_flag) = raw.std.as_deref() {
        validate_language_standard(&discovered_profile, std_flag)?;
    }
    cfg.stdlib = raw.stdlib.unwrap_or(true);
    cfg.schema_version = Some(MANIFEST_SCHEMA_VERSION);
    cfg.abi = Some(abi);
    cfg.target_triple = workspace_triple;
    cfg.std = raw.std;
    cfg.freestanding |= raw.freestanding;
    cfg.unsigned_char |= raw.unsigned_char;
    cfg.short_wchar |= raw.short_wchar;
    for u in raw.undefs {
        if !cfg.undefs.contains(&u) {
            cfg.undefs.push(u);
        }
    }
    let extra_cg = utiny_base::workspace_model::validate_codegen_flags(&raw.codegen_flags)?;
    for f in extra_cg {
        if !cfg.codegen_flags.contains(&f) {
            cfg.codegen_flags.push(f);
        }
    }
    Ok(input)
}

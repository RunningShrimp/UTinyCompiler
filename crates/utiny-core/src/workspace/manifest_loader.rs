use super::manifest_v2::{MANIFEST_SCHEMA_VERSION, load_v2, version_missing};
use super::*;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawWorkspaceManifest {
    pub(super) language_profile: String,
    pub(super) target: String,
    #[serde(default)]
    pub(super) files: Vec<String>,
    #[serde(default)]
    pub(super) discovery: Option<DiscoveryMode>,
    #[serde(default)]
    pub(super) module_path: Option<String>,
    #[serde(default)]
    pub(super) modules: Vec<ModuleSpec>,
    #[serde(default)]
    pub(super) include_dirs: Vec<String>,
    #[serde(default)]
    pub(super) defines: BTreeMap<String, String>,
    #[serde(default)]
    pub(super) forced_includes: Vec<String>,
    #[serde(default)]
    pub(super) stdlib: Option<bool>,
    #[serde(default)]
    pub(super) entry_module: Option<String>,
    #[serde(default)]
    pub(super) schema_version: Option<u32>,
    #[serde(default)]
    pub(super) abi: Option<String>,
    #[serde(default)]
    pub(super) target_triple: Option<String>,
}

pub(crate) fn load_manifest_file(path: &Path) -> DiagnosticResult<ProjectInput> {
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
        return load_v2(root, raw);
    }
    if schema_version != 1 {
        return Err(version_missing(format!(
            "unsupported workspace manifest schema_version: {schema_version}"
        )));
    }
    load_v1(root, raw)
}

/// Loads a v1 manifest: no schema_version, one language_profile for the whole
/// workspace, byte-identical to the pre-v2 behavior (BOUND-13).
fn load_v1(root: PathBuf, raw: RawWorkspaceManifest) -> DiagnosticResult<ProjectInput> {
    let mixed_profiles = raw
        .modules
        .iter()
        .any(|m| !m.language_profile.is_empty() && m.language_profile != raw.language_profile);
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
        || raw.entry_module.is_some();

    if !is_v3_profile(&raw.language_profile) {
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

    validate_profile(&raw.language_profile)?;
    validate_target(&raw.target)?;
    validate_profile_target_pair(&raw.language_profile, &raw.target)?;

    match raw.discovery.unwrap_or(DiscoveryMode::Explicit) {
        DiscoveryMode::GoMod => discover_go_mod_root(root),
        DiscoveryMode::CompileCommands => {
            let cc = root.join("compile_commands.json");
            discover_compile_commands(root, cc)
        }
        DiscoveryMode::PyProject => discover_pyproject_root(root),
        DiscoveryMode::CMake => discover_cmake_root(root),
        DiscoveryMode::CargoToml => discover_cargo_root(root),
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
                    validate_include_dir_path(inc)?;
                }
            }
            for inc in &raw.include_dirs {
                validate_include_dir_path(inc)?;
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

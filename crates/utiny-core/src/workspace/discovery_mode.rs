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
    #[serde(default = "default_true")]
    pub stdlib: bool,
    #[serde(default)]
    pub entry_module: Option<String>,
}

pub(super) fn default_true() -> bool {
    true
}

#[derive(Debug, Clone)]
pub struct ModuleSnapshot {
    pub module_id: String,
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
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawWorkspaceManifest {
    language_profile: String,
    target: String,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    discovery: Option<DiscoveryMode>,
    #[serde(default)]
    module_path: Option<String>,
    #[serde(default)]
    modules: Vec<ModuleSpec>,
    #[serde(default)]
    include_dirs: Vec<String>,
    #[serde(default)]
    defines: BTreeMap<String, String>,
    #[serde(default)]
    stdlib: Option<bool>,
    #[serde(default)]
    entry_module: Option<String>,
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
                stdlib: raw.stdlib.unwrap_or(true),
                entry_module: raw.entry_module,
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

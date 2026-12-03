use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::diagnostic::{Diagnostic, DiagnosticResult};
use crate::project::{
    C11_V3_PROFILE, CPP20_PROFILE, GO1_V3_PROFILE, Manifest, PY3_PROFILE, ProjectInput,
    RUST2024_PROFILE, TARGET_VM64_V2, is_v3_profile, lookup_profile, physical_file_key,
    read_stable_file, validate_logical_path, validate_profile, validate_profile_target_pair,
    validate_target,
};
use crate::source::{CapturedFile, Snapshot, digest_bytes};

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

fn default_true() -> bool {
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
struct RawWorkspaceManifest {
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
struct CompileCommandEntry {
    directory: String,
    file: String,
    #[serde(default)]
    arguments: Vec<String>,
    #[serde(default)]
    command: Option<String>,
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

pub(crate) fn discover_go_mod_root(root: PathBuf) -> DiagnosticResult<ProjectInput> {
    let canon_root = root.canonicalize().map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-ROOT",
            format!("project root cannot be read: {error}"),
            "provide an existing project directory",
        )
    })?;
    let gomod_path = canon_root.join("go.mod");
    let gomod_text = fs::read_to_string(&gomod_path).map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            format!("cannot read go.mod in project root: {error}"),
            "ensure go.mod exists at the workspace root",
        )
    })?;
    let module_path = parse_go_mod_module_path(&gomod_text).ok_or_else(|| {
        Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            "go.mod does not declare a valid module path",
            "add a `module <path>` directive to go.mod",
        )
    })?;

    let mut pkg_files: BTreeMap<String, Vec<String>> = BTreeMap::new();
    walk_go_packages(&canon_root, &canon_root, &mut pkg_files)?;

    if pkg_files.is_empty() {
        return Err(Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            "no Go source files discovered under go.mod root",
            "add at least one non-test .go source file",
        ));
    }

    let mut modules = Vec::new();
    let mut all_files = Vec::new();
    for (rel_dir, mut files) in pkg_files {
        files.sort();
        let mod_id = if rel_dir.is_empty() {
            module_path.clone()
        } else {
            format!("{module_path}/{rel_dir}")
        };
        all_files.extend(files.iter().cloned());
        modules.push(ModuleSpec {
            id: mod_id,
            dir: (!rel_dir.is_empty()).then_some(rel_dir),
            files,
            include_dirs: Vec::new(),
            defines: BTreeMap::new(),
        });
    }
    all_files.sort();

    Ok(ProjectInput {
        root: canon_root,
        manifest: Manifest {
            language_profile: GO1_V3_PROFILE.to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            files: all_files,
        },
        workspace: Some(WorkspaceConfig {
            discovery: DiscoveryMode::GoMod,
            module_path: Some(module_path),
            modules,
            include_dirs: Vec::new(),
            defines: BTreeMap::new(),
            stdlib: true,
            entry_module: None,
        }),
    })
}

pub(crate) fn discover_compile_commands(
    root: PathBuf,
    cc_path: PathBuf,
) -> DiagnosticResult<ProjectInput> {
    let canon_root = root.canonicalize().map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-ROOT",
            format!("project root cannot be read: {error}"),
            "provide an existing project directory",
        )
    })?;
    let bytes = fs::read(&cc_path).map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            format!("cannot read compile_commands.json: {error}"),
            "provide a valid compile_commands.json file",
        )
    })?;
    let entries: Vec<CompileCommandEntry> = serde_json::from_slice(&bytes).map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            format!("invalid compile_commands.json: {error}"),
            "ensure compile_commands.json is a valid JSON array of compilation database entries",
        )
    })?;
    if entries.is_empty() {
        return Err(Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            "compile_commands.json contains no translation units",
            "generate compile_commands.json with at least one C translation unit",
        ));
    }

    let mut modules = Vec::new();
    let mut all_files = Vec::new();
    let mut all_includes = BTreeSet::new();
    let mut all_defines = BTreeMap::new();
    let mut seen_mods = BTreeSet::new();
    let mut is_cpp = false;

    for entry in entries {
        let base_dir = PathBuf::from(&entry.directory);
        let raw_file = PathBuf::from(&entry.file);
        let joined = if raw_file.is_absolute() {
            raw_file
        } else {
            base_dir.join(raw_file)
        };
        let logical = canonical_relative_file(&canon_root, &joined)?;
        if is_cpp_source_ext(&logical) {
            is_cpp = true;
        }
        if !seen_mods.insert(logical.clone()) {
            return Err(Diagnostic::project_config(
                "E-PROJECT-MODULE-DUP",
                format!("compile_commands.json lists translation unit more than once: {logical}"),
                "remove duplicate entries for the same translation unit",
            ));
        }

        let argv = if !entry.arguments.is_empty() {
            entry.arguments
        } else if let Some(cmd) = entry.command {
            split_command_line(&cmd)
        } else {
            Vec::new()
        };
        if argv.iter().any(|a| {
            a.starts_with("-std=c++")
                || a.starts_with("-std=gnu++")
                || a.ends_with("clang++")
                || a.ends_with("g++")
                || a == "c++"
        }) {
            is_cpp = true;
        }

        let mut mod_includes = Vec::new();
        let mut mod_defines = BTreeMap::new();
        let mut i = 0;
        while i < argv.len() {
            let arg = &argv[i];
            if arg == "-I" {
                if let Some(inc) = argv.get(i + 1) {
                    if let Some(rel) = resolve_include_dir(&canon_root, &base_dir, inc)? {
                        all_includes.insert(rel.clone());
                        mod_includes.push(rel);
                    }
                    i += 2;
                    continue;
                }
            } else if let Some(rest) = arg.strip_prefix("-I") {
                if !rest.is_empty() {
                    if let Some(rel) = resolve_include_dir(&canon_root, &base_dir, rest)? {
                        all_includes.insert(rel.clone());
                        mod_includes.push(rel);
                    }
                }
            } else if arg == "-D" {
                if let Some(def) = argv.get(i + 1) {
                    let (k, v) = split_define(def);
                    mod_defines.insert(k.clone(), v.clone());
                    all_defines.insert(k, v);
                    i += 2;
                    continue;
                }
            } else if let Some(rest) = arg.strip_prefix("-D") {
                if !rest.is_empty() {
                    let (k, v) = split_define(rest);
                    mod_defines.insert(k.clone(), v.clone());
                    all_defines.insert(k, v);
                }
            } else if arg == "-U" {
                if let Some(name) = argv.get(i + 1) {
                    mod_defines.remove(name);
                    i += 2;
                    continue;
                }
            } else if let Some(rest) = arg.strip_prefix("-U") {
                mod_defines.remove(rest);
            }
            i += 1;
        }
        mod_includes.sort();
        mod_includes.dedup();
        all_files.push(logical.clone());
        modules.push(ModuleSpec {
            id: logical.clone(),
            dir: Path::new(&logical)
                .parent()
                .and_then(|p| p.to_str())
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            files: vec![logical],
            include_dirs: mod_includes,
            defines: mod_defines,
        });
    }

    modules.sort_by(|a, b| a.id.cmp(&b.id));
    all_files.sort();
    let include_dirs: Vec<String> = all_includes.into_iter().collect();

    Ok(ProjectInput {
        root: canon_root,
        manifest: Manifest {
            language_profile: if is_cpp {
                CPP20_PROFILE.to_owned()
            } else {
                C11_V3_PROFILE.to_owned()
            },
            target: TARGET_VM64_V2.to_owned(),
            files: all_files,
        },
        workspace: Some(WorkspaceConfig {
            discovery: DiscoveryMode::CompileCommands,
            module_path: None,
            modules,
            include_dirs,
            defines: all_defines,
            stdlib: true,
            entry_module: None,
        }),
    })
}

pub(crate) fn discover_pyproject_root(root: PathBuf) -> DiagnosticResult<ProjectInput> {
    let canon_root = root.canonicalize().map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-ROOT",
            format!("project root cannot be read: {error}"),
            "provide an existing project directory",
        )
    })?;
    let pyproject_path = canon_root.join("pyproject.toml");
    let toml_text = fs::read_to_string(&pyproject_path).map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            format!("cannot read pyproject.toml in project root: {error}"),
            "ensure pyproject.toml exists at the workspace root",
        )
    })?;
    let pkg_name = parse_toml_section_string(&toml_text, "project", "name");

    let mut py_files = Vec::new();
    walk_files_by_ext(
        &canon_root,
        &canon_root,
        &[".py"],
        &[
            "__pycache__",
            "venv",
            ".venv",
            "build",
            "dist",
            "tests",
            "test",
        ],
        &mut py_files,
    )?;
    if py_files.is_empty() {
        return Err(Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            "no Python source files discovered under pyproject.toml root",
            "add at least one .py source file",
        ));
    }
    py_files.sort();

    let mut modules = Vec::new();
    let mut seen_ids = BTreeSet::new();
    for rel in &py_files {
        let stripped = rel.strip_prefix("src/").unwrap_or(rel.as_str());
        let without_ext = stripped.strip_suffix(".py").unwrap_or(stripped);
        let mod_id = if let Some(pkg) = without_ext.strip_suffix("/__init__") {
            pkg.replace('/', ".")
        } else if without_ext == "__init__" {
            pkg_name.clone().unwrap_or_else(|| "main".to_owned())
        } else {
            without_ext.replace('/', ".")
        };
        if !seen_ids.insert(mod_id.clone()) {
            return Err(Diagnostic::project_config(
                "E-PROJECT-MODULE-DUP",
                format!("duplicate Python module id discovered: {mod_id}"),
                "ensure each Python module path is unique",
            ));
        }
        modules.push(ModuleSpec {
            id: mod_id,
            dir: Path::new(rel)
                .parent()
                .and_then(|p| p.to_str())
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            files: vec![rel.clone()],
            include_dirs: Vec::new(),
            defines: BTreeMap::new(),
        });
    }
    modules.sort_by(|a, b| a.id.cmp(&b.id));

    Ok(ProjectInput {
        root: canon_root,
        manifest: Manifest {
            language_profile: PY3_PROFILE.to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            files: py_files,
        },
        workspace: Some(WorkspaceConfig {
            discovery: DiscoveryMode::PyProject,
            module_path: pkg_name,
            modules,
            include_dirs: Vec::new(),
            defines: BTreeMap::new(),
            stdlib: true,
            entry_module: None,
        }),
    })
}

pub(crate) fn discover_cmake_root(root: PathBuf) -> DiagnosticResult<ProjectInput> {
    let canon_root = root.canonicalize().map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-ROOT",
            format!("project root cannot be read: {error}"),
            "provide an existing project directory",
        )
    })?;
    let cmake_path = canon_root.join("CMakeLists.txt");
    let cmake_text = fs::read_to_string(&cmake_path).map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            format!("cannot read CMakeLists.txt in project root: {error}"),
            "ensure CMakeLists.txt exists at the workspace root",
        )
    })?;

    let mut include_dirs_set: BTreeSet<String> = BTreeSet::new();
    let mut defines: BTreeMap<String, String> = BTreeMap::new();
    let mut discovered_sources: BTreeSet<String> = BTreeSet::new();

    for (cmd_name, args) in parse_cmake_commands(&cmake_text) {
        let lower = cmd_name.to_ascii_lowercase();
        match lower.as_str() {
            "include_directories" => {
                for a in args {
                    if is_cmake_keyword(&a) {
                        continue;
                    }
                    let cleaned = clean_cmake_path_arg(&a);
                    if let Some(rel) = resolve_include_dir(&canon_root, &canon_root, &cleaned)? {
                        include_dirs_set.insert(rel);
                    }
                }
            }
            "target_include_directories" => {
                for a in args.into_iter().skip(1) {
                    if is_cmake_keyword(&a) {
                        continue;
                    }
                    let cleaned = clean_cmake_path_arg(&a);
                    if let Some(rel) = resolve_include_dir(&canon_root, &canon_root, &cleaned)? {
                        include_dirs_set.insert(rel);
                    }
                }
            }
            "add_definitions" | "add_compile_definitions" => {
                for a in args {
                    let def = a.strip_prefix("-D").unwrap_or(&a);
                    if !def.is_empty() && !def.starts_with('-') {
                        let (k, v) = split_define(def);
                        defines.insert(k, v);
                    }
                }
            }
            "target_compile_definitions" => {
                for a in args.into_iter().skip(1) {
                    if is_cmake_keyword(&a) {
                        continue;
                    }
                    let def = a.strip_prefix("-D").unwrap_or(&a);
                    if !def.is_empty() && !def.starts_with('-') {
                        let (k, v) = split_define(def);
                        defines.insert(k, v);
                    }
                }
            }
            "add_executable" | "add_library" => {
                for a in args.into_iter().skip(1) {
                    if is_cmake_keyword(&a) {
                        continue;
                    }
                    let cleaned = clean_cmake_path_arg(&a);
                    if is_cpp_source_ext(&cleaned) {
                        let full = canon_root.join(&cleaned);
                        if full.is_file() {
                            let rel = canonical_relative_file(&canon_root, &full)?;
                            discovered_sources.insert(rel);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    if discovered_sources.is_empty() {
        let mut scanned = Vec::new();
        walk_files_by_ext(
            &canon_root,
            &canon_root,
            &[".cpp", ".cc", ".cxx"],
            &["build", "tests", "test", "examples", "bench"],
            &mut scanned,
        )?;
        for s in scanned {
            discovered_sources.insert(s);
        }
    }
    if discovered_sources.is_empty() {
        return Err(Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            "no C++ source files discovered under CMakeLists.txt root",
            "list .cpp/.cc/.cxx sources in CMakeLists.txt or provide a project.json manifest",
        ));
    }

    let include_dirs: Vec<String> = include_dirs_set.into_iter().collect();
    let all_files: Vec<String> = discovered_sources.into_iter().collect();
    let modules: Vec<ModuleSpec> = all_files
        .iter()
        .map(|f| ModuleSpec {
            id: f.clone(),
            dir: Path::new(f)
                .parent()
                .and_then(|p| p.to_str())
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            files: vec![f.clone()],
            include_dirs: include_dirs.clone(),
            defines: defines.clone(),
        })
        .collect();

    Ok(ProjectInput {
        root: canon_root,
        manifest: Manifest {
            language_profile: CPP20_PROFILE.to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            files: all_files,
        },
        workspace: Some(WorkspaceConfig {
            discovery: DiscoveryMode::CMake,
            module_path: None,
            modules,
            include_dirs,
            defines,
            stdlib: true,
            entry_module: None,
        }),
    })
}

pub(crate) fn discover_cargo_root(root: PathBuf) -> DiagnosticResult<ProjectInput> {
    let canon_root = root.canonicalize().map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-ROOT",
            format!("project root cannot be read: {error}"),
            "provide an existing project directory",
        )
    })?;
    let cargo_path = canon_root.join("Cargo.toml");
    let toml_text = fs::read_to_string(&cargo_path).map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            format!("cannot read Cargo.toml in project root: {error}"),
            "ensure Cargo.toml exists at the workspace root",
        )
    })?;
    let pkg_name = parse_toml_section_string(&toml_text, "package", "name");
    let workspace_members = parse_toml_string_array(&toml_text, "workspace", "members");

    let mut crate_dirs: Vec<(String, PathBuf)> = Vec::new();
    if !workspace_members.is_empty() {
        for member in workspace_members {
            let member_path = canon_root.join(&member);
            if member_path.is_dir() && member_path.join("Cargo.toml").is_file() {
                let member_toml =
                    fs::read_to_string(member_path.join("Cargo.toml")).unwrap_or_default();
                let mname = parse_toml_section_string(&member_toml, "package", "name")
                    .unwrap_or_else(|| member.replace('/', "_"));
                crate_dirs.push((mname, member_path));
            }
        }
    }
    if canon_root.join("src").is_dir() || crate_dirs.is_empty() {
        crate_dirs.push((
            pkg_name.clone().unwrap_or_else(|| "crate".to_owned()),
            canon_root.clone(),
        ));
    }

    let mut all_files_set: BTreeSet<String> = BTreeSet::new();
    let mut modules: Vec<ModuleSpec> = Vec::new();
    let mut seen_ids: BTreeSet<String> = BTreeSet::new();

    for (crate_name, cdir) in crate_dirs {
        let src_dir = cdir.join("src");
        let scan_root = if src_dir.is_dir() {
            src_dir
        } else {
            cdir.clone()
        };
        let mut rs_files = Vec::new();
        walk_files_by_ext(
            &canon_root,
            &scan_root,
            &[".rs"],
            &["target", "tests", "benches", "examples"],
            &mut rs_files,
        )?;
        rs_files.sort();
        if rs_files.is_empty() {
            continue;
        }
        let id = crate_name.clone();
        if seen_ids.insert(id.clone()) {
            for f in &rs_files {
                all_files_set.insert(f.clone());
            }
            let rel_dir = cdir
                .strip_prefix(&canon_root)
                .ok()
                .map(|p| {
                    p.components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("/")
                })
                .filter(|s| !s.is_empty());
            modules.push(ModuleSpec {
                id,
                dir: rel_dir,
                files: rs_files,
                include_dirs: Vec::new(),
                defines: BTreeMap::new(),
            });
        }
    }

    if all_files_set.is_empty() {
        return Err(Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            "no Rust source files discovered under Cargo.toml root",
            "add src/main.rs or src/lib.rs under the Cargo.toml root",
        ));
    }
    modules.sort_by(|a, b| a.id.cmp(&b.id));
    let all_files: Vec<String> = all_files_set.into_iter().collect();

    Ok(ProjectInput {
        root: canon_root,
        manifest: Manifest {
            language_profile: RUST2024_PROFILE.to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            files: all_files,
        },
        workspace: Some(WorkspaceConfig {
            discovery: DiscoveryMode::CargoToml,
            module_path: pkg_name,
            modules,
            include_dirs: Vec::new(),
            defines: BTreeMap::new(),
            stdlib: true,
            entry_module: None,
        }),
    })
}

pub(crate) fn discover_auto_root(root: PathBuf) -> DiagnosticResult<ProjectInput> {
    let manifest = root.join("project.json");
    if manifest.is_file() {
        return load_manifest_file(&manifest);
    }
    let gomod = root.join("go.mod");
    if gomod.is_file() {
        return discover_go_mod_root(root);
    }
    let cargo = root.join("Cargo.toml");
    if cargo.is_file() {
        return discover_cargo_root(root);
    }
    let pyproject = root.join("pyproject.toml");
    if pyproject.is_file() {
        return discover_pyproject_root(root);
    }
    let ccdb = root.join("compile_commands.json");
    if ccdb.is_file() {
        return discover_compile_commands(root, ccdb);
    }
    let cmake = root.join("CMakeLists.txt");
    if cmake.is_file() {
        return discover_cmake_root(root);
    }
    Err(Diagnostic::project_config(
        "E-PROJECT-DISCOVERY",
        "project root contains none of project.json, go.mod, Cargo.toml, pyproject.toml, compile_commands.json, or CMakeLists.txt",
        "provide --manifest, --compile-commands, or a supported workspace root",
    ))
}

pub(crate) fn capture_workspace(input: &ProjectInput) -> DiagnosticResult<WorkspaceSnapshot> {
    let Some(cfg) = &input.workspace else {
        let snapshot = input.capture_explicit()?;
        let files: Vec<String> = snapshot
            .files
            .iter()
            .map(|f| f.logical_path.clone())
            .collect();
        return Ok(WorkspaceSnapshot {
            snapshot,
            discovery: DiscoveryMode::Explicit,
            module_path: None,
            modules: vec![ModuleSnapshot {
                module_id: "main".to_owned(),
                dir: None,
                files,
                include_dirs: Vec::new(),
                defines: BTreeMap::new(),
            }],
            headers: Vec::new(),
            include_dirs: Vec::new(),
            defines: BTreeMap::new(),
            stdlib: false,
            entry_module: None,
        });
    };

    validate_profile(&input.manifest.language_profile)?;
    validate_target(&input.manifest.target)?;
    validate_profile_target_pair(&input.manifest.language_profile, &input.manifest.target)?;

    let canon_root = input.root.canonicalize().map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-ROOT",
            format!("project root cannot be read: {error}"),
            "provide an existing project directory",
        )
    })?;

    // Capture all listed source files safely
    let mut seen_logical = BTreeSet::new();
    let mut seen_physical = BTreeSet::new();
    let mut files = Vec::new();
    for logical_path in &input.manifest.files {
        validate_logical_path(logical_path)?;
        if !seen_logical.insert(logical_path.clone()) {
            return Err(Diagnostic::project_config(
                "E-PROJECT-DUPLICATE-FILE",
                format!("manifest lists file more than once: {logical_path}"),
                "remove duplicate entries",
            ));
        }
        files.push(capture_regular_file(
            &canon_root,
            logical_path,
            &mut seen_physical,
        )?);
    }
    files.sort_by(|a, b| a.logical_path.as_bytes().cmp(b.logical_path.as_bytes()));

    // For profiles declaring header extensions (e.g. C11 `.h`), capture all root-internal headers deterministically
    let mut headers = Vec::new();
    let header_exts: Vec<String> = lookup_profile(&input.manifest.language_profile)
        .map(|d| d.header_extensions)
        .unwrap_or_default();
    if !header_exts.is_empty() {
        let mut header_paths = BTreeSet::new();
        walk_headers_by_ext(&canon_root, &canon_root, &header_exts, &mut header_paths)?;
        let mut seen_h_phys = BTreeSet::new();
        for hrel in header_paths {
            headers.push(capture_regular_file(&canon_root, &hrel, &mut seen_h_phys)?);
        }
        headers.sort_by(|a, b| a.logical_path.as_bytes().cmp(b.logical_path.as_bytes()));
    }

    let mut modules: Vec<ModuleSnapshot> = cfg
        .modules
        .iter()
        .map(|m| {
            let mut mfiles = m.files.clone();
            mfiles.sort();
            let mut mincs = m.include_dirs.clone();
            mincs.sort();
            ModuleSnapshot {
                module_id: m.id.clone(),
                dir: m.dir.clone(),
                files: mfiles,
                include_dirs: mincs,
                defines: m.defines.clone(),
            }
        })
        .collect();
    modules.sort_by(|a, b| a.module_id.cmp(&b.module_id));

    let mut inc_dirs = cfg.include_dirs.clone();
    inc_dirs.sort();
    inc_dirs.dedup();

    // Compute canonical workspace SnapshotId covering sources + headers + modules + defines + includes
    let mut hasher = Sha256::new();
    hash_str(&mut hasher, "utiny.workspace.snapshot.v3");
    hash_str(&mut hasher, &input.manifest.language_profile);
    hash_str(&mut hasher, &input.manifest.target);
    hash_str(&mut hasher, cfg.module_path.as_deref().unwrap_or(""));
    hash_str(
        &mut hasher,
        if cfg.stdlib {
            "stdlib:on"
        } else {
            "stdlib:off"
        },
    );
    hash_str(&mut hasher, cfg.entry_module.as_deref().unwrap_or(""));
    for f in &files {
        hash_str(&mut hasher, "src");
        hash_str(&mut hasher, &f.logical_path);
        hash_str(&mut hasher, &f.digest);
    }
    for h in &headers {
        hash_str(&mut hasher, "hdr");
        hash_str(&mut hasher, &h.logical_path);
        hash_str(&mut hasher, &h.digest);
    }
    for inc in &inc_dirs {
        hash_str(&mut hasher, "inc");
        hash_str(&mut hasher, inc);
    }
    for (k, v) in &cfg.defines {
        hash_str(&mut hasher, "def");
        hash_str(&mut hasher, k);
        hash_str(&mut hasher, v);
    }
    for m in &modules {
        hash_str(&mut hasher, "mod");
        hash_str(&mut hasher, &m.module_id);
        for mf in &m.files {
            hash_str(&mut hasher, mf);
        }
        for mi in &m.include_dirs {
            hash_str(&mut hasher, mi);
        }
        for (dk, dv) in &m.defines {
            hash_str(&mut hasher, dk);
            hash_str(&mut hasher, dv);
        }
    }
    let id = format!("sha256:{:x}", hasher.finalize());

    let diagnostics = files
        .iter()
        .chain(&headers)
        .filter(|file| std::str::from_utf8(&file.bytes).is_err())
        .map(|file| {
            *Diagnostic::project_config(
                "E-INPUT-UTF8",
                format!("source file is not valid UTF-8: {}", file.logical_path),
                "save the listed source files as UTF-8 and retry",
            )
        })
        .collect();

    Ok(WorkspaceSnapshot {
        snapshot: Snapshot {
            id,
            files,
            diagnostics,
        },
        discovery: cfg.discovery,
        module_path: cfg.module_path.clone(),
        modules,
        headers,
        include_dirs: inc_dirs,
        defines: cfg.defines.clone(),
        stdlib: cfg.stdlib,
        entry_module: cfg.entry_module.clone(),
    })
}

fn capture_regular_file(
    canon_root: &Path,
    logical_path: &str,
    seen_physical: &mut BTreeSet<String>,
) -> DiagnosticResult<CapturedFile> {
    let path = canon_root.join(logical_path);
    let metadata = fs::symlink_metadata(&path).map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-MISSING-FILE",
            format!("listed file {logical_path} cannot be read: {error}"),
            "list an existing regular source file",
        )
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(Diagnostic::project_config(
            "E-PROJECT-NONREGULAR-FILE",
            format!("listed path is not a regular source file: {logical_path}"),
            "list regular files directly and avoid symlinks or directories",
        ));
    }
    let physical = path.canonicalize().map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-FILE-REALPATH",
            format!("listed file {logical_path} cannot be resolved: {error}"),
            "list a file contained within the project root",
        )
    })?;
    if !physical.starts_with(canon_root) {
        return Err(Diagnostic::project_config(
            "E-PROJECT-PATH-ESCAPE",
            format!("listed file escapes the project root: {logical_path}"),
            "use a root-relative path inside the project",
        ));
    }
    let pkey = physical_file_key(&metadata, &physical);
    if !seen_physical.insert(pkey) {
        return Err(Diagnostic::project_config(
            "E-PROJECT-DUPLICATE-PHYSICAL-FILE",
            format!("manifest entries resolve to the same file: {logical_path}"),
            "list each physical source file once",
        ));
    }
    let bytes = read_stable_file(&path, logical_path)?;
    let digest = digest_bytes(&bytes);
    Ok(CapturedFile {
        logical_path: logical_path.to_owned(),
        bytes,
        digest,
    })
}

fn canonical_relative_file(canon_root: &Path, candidate: &Path) -> DiagnosticResult<String> {
    let meta = fs::symlink_metadata(candidate).map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-MISSING-FILE",
            format!("file {} cannot be read: {error}", candidate.display()),
            "ensure all files in compile_commands.json exist within the project root",
        )
    })?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(Diagnostic::project_config(
            "E-PROJECT-NONREGULAR-FILE",
            format!("path is not a regular file: {}", candidate.display()),
            "avoid symlinks and non-regular files in workspace inputs",
        ));
    }
    let phys = candidate.canonicalize().map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-FILE-REALPATH",
            format!("file {} cannot be resolved: {error}", candidate.display()),
            "provide files inside the project root",
        )
    })?;
    let rel = phys.strip_prefix(canon_root).map_err(|_| {
        Diagnostic::project_config(
            "E-PROJECT-PATH-ESCAPE",
            format!("file escapes the project root: {}", candidate.display()),
            "keep all source files inside the project root",
        )
    })?;
    let logical = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/");
    validate_logical_path(&logical)?;
    Ok(logical)
}

fn resolve_include_dir(
    canon_root: &Path,
    base_dir: &Path,
    inc: &str,
) -> DiagnosticResult<Option<String>> {
    let raw = PathBuf::from(inc);
    let joined = if raw.is_absolute() {
        raw
    } else {
        base_dir.join(raw)
    };
    if !joined.exists() {
        return Ok(None);
    }
    let meta = fs::symlink_metadata(&joined).map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            format!("include dir {inc} cannot be read: {error}"),
            "check -I include directories",
        )
    })?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(Diagnostic::project_config(
            "E-PROJECT-NONREGULAR-FILE",
            format!("include path is not a regular directory: {inc}"),
            "avoid symlink include directories",
        ));
    }
    let phys = joined.canonicalize().map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-PATH-ESCAPE",
            format!("include dir {inc} cannot be resolved: {error}"),
            "keep include directories within the project root",
        )
    })?;
    let rel = phys.strip_prefix(canon_root).map_err(|_| {
        Diagnostic::project_config(
            "E-PROJECT-PATH-ESCAPE",
            format!("include dir escapes project root: {inc}"),
            "keep all -I include directories within the project root",
        )
    })?;
    let s = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/");
    if s.is_empty() {
        Ok(Some(".".to_owned()))
    } else {
        Ok(Some(s))
    }
}

fn parse_go_mod_module_path(text: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.split("//").next().unwrap_or("").trim();
        if let Some(rest) = trimmed.strip_prefix("module") {
            if rest.starts_with(char::is_whitespace) {
                let path = rest.trim().trim_matches('"');
                if !path.is_empty() && !path.contains(char::is_whitespace) {
                    return Some(path.to_owned());
                }
            }
        }
    }
    None
}

fn should_skip_dir_name(name: &str) -> bool {
    name.starts_with('.')
        || name.starts_with('_')
        || matches!(name, "vendor" | "testdata" | "target" | "node_modules")
}

fn walk_go_packages(
    canon_root: &Path,
    dir: &Path,
    out: &mut BTreeMap<String, Vec<String>>,
) -> DiagnosticResult<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-DISCOVERY",
                format!("cannot read directory {}: {error}", dir.display()),
                "ensure workspace directories are readable",
            )
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-DISCOVERY",
                format!("directory iteration failed: {error}"),
                "ensure workspace directories are readable",
            )
        })?;
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-DISCOVERY",
                format!("cannot stat {}: {error}", path.display()),
                "ensure workspace entries are accessible",
            )
        })?;
        if meta.file_type().is_symlink() {
            if name.ends_with(".go") || meta.is_dir() {
                return Err(Diagnostic::project_config(
                    "E-PROJECT-NONREGULAR-FILE",
                    format!("symlink is disallowed in workspace discovery: {name}"),
                    "replace symlinks with regular files inside the project root",
                ));
            }
            continue;
        }
        if meta.is_dir() {
            if should_skip_dir_name(&name) {
                continue;
            }
            walk_go_packages(canon_root, &path, out)?;
        } else if meta.is_file() && name.ends_with(".go") && !name.ends_with("_test.go") {
            let bytes = fs::read(&path).unwrap_or_default();
            if !go_build_tags_compatible(&bytes) {
                continue;
            }
            let rel_path = path
                .strip_prefix(canon_root)
                .expect("under root")
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            let rel_dir = path
                .parent()
                .and_then(|p| p.strip_prefix(canon_root).ok())
                .map(|p| {
                    p.components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("/")
                })
                .unwrap_or_default();
            out.entry(rel_dir).or_default().push(rel_path);
        }
    }
    Ok(())
}

fn go_build_tags_compatible(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return true;
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("package ") {
            break;
        }
        if let Some(expr) = trimmed.strip_prefix("//go:build ") {
            let e = expr.trim();
            let has_cgo = e
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .any(|tok| tok == "cgo");
            if e == "ignore"
                || e == "!go1.18"
                || e.contains("windows")
                || e.contains("plan9")
                || e.contains("js")
                || e.contains("wasm")
                || has_cgo
            {
                return false;
            }
        }
    }
    true
}

fn walk_headers_by_ext(
    canon_root: &Path,
    dir: &Path,
    header_exts: &[String],
    out: &mut BTreeSet<String>,
) -> DiagnosticResult<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-DISCOVERY",
                format!("cannot read directory {}: {error}", dir.display()),
                "ensure workspace directories are readable",
            )
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-DISCOVERY",
                format!("directory iteration failed: {error}"),
                "ensure workspace directories are readable",
            )
        })?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            if should_skip_dir_name(&name) {
                continue;
            }
            walk_headers_by_ext(canon_root, &path, header_exts, out)?;
        } else if meta.is_file() && header_exts.iter().any(|ext| name.ends_with(ext.as_str())) {
            let rel = path
                .strip_prefix(canon_root)
                .expect("under root")
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            out.insert(rel);
        }
    }
    Ok(())
}

fn split_define(raw: &str) -> (String, String) {
    if let Some((k, v)) = raw.split_once('=') {
        (k.to_owned(), v.to_owned())
    } else {
        (raw.to_owned(), "1".to_owned())
    }
}

fn split_command_line(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = cmd.chars();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {
                if c == '\\' {
                    if let Some(next) = chars.next() {
                        cur.push(next);
                    }
                } else {
                    cur.push(c);
                }
            }
            None if c == '\'' || c == '"' => quote = Some(c),
            None if c.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn hash_str(hasher: &mut Sha256, value: &str) {
    let bytes = value.as_bytes();
    hasher.update((bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
}

fn is_cpp_source_ext(path: &str) -> bool {
    path.ends_with(".cpp")
        || path.ends_with(".cc")
        || path.ends_with(".cxx")
        || path.ends_with(".C")
}

fn walk_files_by_ext(
    canon_root: &Path,
    dir: &Path,
    exts: &[&str],
    skip_dirs: &[&str],
    out: &mut Vec<String>,
) -> DiagnosticResult<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-DISCOVERY",
                format!("cannot read directory {}: {error}", dir.display()),
                "ensure workspace directories are readable",
            )
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-DISCOVERY",
                format!("directory iteration failed: {error}"),
                "ensure workspace directories are readable",
            )
        })?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-DISCOVERY",
                format!("cannot stat {}: {error}", path.display()),
                "ensure workspace entries are accessible",
            )
        })?;
        if meta.file_type().is_symlink() {
            if meta.is_dir() || exts.iter().any(|ext| name.ends_with(ext)) {
                return Err(Diagnostic::project_config(
                    "E-PROJECT-NONREGULAR-FILE",
                    format!("symlink is disallowed in workspace discovery: {name}"),
                    "replace symlinks with regular files inside the project root",
                ));
            }
            continue;
        }
        if meta.is_dir() {
            if should_skip_dir_name(&name) || skip_dirs.contains(&name.as_str()) {
                continue;
            }
            walk_files_by_ext(canon_root, &path, exts, skip_dirs, out)?;
        } else if meta.is_file() && exts.iter().any(|ext| name.ends_with(ext)) {
            let rel = path
                .strip_prefix(canon_root)
                .expect("under root")
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            out.push(rel);
        }
    }
    Ok(())
}

fn parse_toml_section_string(text: &str, section: &str, key: &str) -> Option<String> {
    let mut current_section = String::new();
    for line in text.lines() {
        let trimmed = line.split('#').next().unwrap_or("").trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(sec) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            current_section = sec.trim().to_owned();
            continue;
        }
        if current_section == section {
            if let Some((k, v)) = trimmed.split_once('=') {
                if k.trim() == key {
                    let val = v.trim();
                    if let Some(unq) = val
                        .strip_prefix('"')
                        .and_then(|s| s.strip_suffix('"'))
                        .or_else(|| val.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
                    {
                        return Some(unq.to_owned());
                    }
                }
            }
        }
    }
    None
}

fn parse_toml_string_array(text: &str, section: &str, key: &str) -> Vec<String> {
    let mut current_section = String::new();
    let mut collecting = false;
    let mut buf = String::new();
    for line in text.lines() {
        let trimmed = line.split('#').next().unwrap_or("").trim();
        if trimmed.is_empty() {
            continue;
        }
        if !collecting {
            if let Some(sec) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                current_section = sec.trim().to_owned();
                continue;
            }
            if current_section == section {
                if let Some((k, v)) = trimmed.split_once('=') {
                    if k.trim() == key {
                        buf.push_str(v.trim());
                        if v.contains(']') {
                            break;
                        }
                        collecting = true;
                    }
                }
            }
        } else {
            buf.push(' ');
            buf.push_str(trimmed);
            if trimmed.contains(']') {
                break;
            }
        }
    }
    let Some(start) = buf.find('[') else {
        return Vec::new();
    };
    let Some(end) = buf.rfind(']') else {
        return Vec::new();
    };
    buf[start + 1..end]
        .split(',')
        .filter_map(|item| {
            let t = item.trim();
            t.strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .or_else(|| t.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
                .map(ToOwned::to_owned)
        })
        .collect()
}

fn parse_cmake_commands(text: &str) -> Vec<(String, Vec<String>)> {
    let mut cleaned = String::new();
    for line in text.lines() {
        let no_comment = line.split('#').next().unwrap_or("");
        cleaned.push_str(no_comment);
        cleaned.push('\n');
    }
    let mut cmds = Vec::new();
    let bytes = cleaned.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let name_start = i;
        while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
            i += 1;
        }
        let name = cleaned[name_start..i].to_owned();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if !name.is_empty() && i < bytes.len() && bytes[i] == b'(' {
            i += 1;
            let arg_start = i;
            let mut depth = 1_usize;
            let mut in_quote = false;
            while i < bytes.len() && depth > 0 {
                let b = bytes[i];
                if b == b'"' && (i == 0 || bytes[i - 1] != b'\\') {
                    in_quote = !in_quote;
                } else if !in_quote {
                    if b == b'(' {
                        depth += 1;
                    } else if b == b')' {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                }
                i += 1;
            }
            let raw_args = &cleaned[arg_start..i];
            if i < bytes.len() && bytes[i] == b')' {
                i += 1;
            }
            cmds.push((name, split_command_line(raw_args)));
        } else {
            i += 1;
        }
    }
    cmds
}

fn is_cmake_keyword(arg: &str) -> bool {
    matches!(
        arg,
        "PUBLIC"
            | "PRIVATE"
            | "INTERFACE"
            | "STATIC"
            | "SHARED"
            | "MODULE"
            | "OBJECT"
            | "ALIAS"
            | "IMPORTED"
            | "SYSTEM"
            | "BEFORE"
            | "AFTER"
            | "WIN32"
            | "MACOSX_BUNDLE"
            | "EXCLUDE_FROM_ALL"
    )
}

fn clean_cmake_path_arg(arg: &str) -> String {
    let mut s = arg.trim().trim_matches('"').to_owned();
    for prefix in [
        "${CMAKE_CURRENT_SOURCE_DIR}/",
        "${PROJECT_SOURCE_DIR}/",
        "${CMAKE_SOURCE_DIR}/",
        "$<BUILD_INTERFACE:${CMAKE_CURRENT_SOURCE_DIR}/",
        "$<BUILD_INTERFACE:${PROJECT_SOURCE_DIR}/",
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim_end_matches('>').to_owned();
        }
    }
    if matches!(
        s.as_str(),
        "${CMAKE_CURRENT_SOURCE_DIR}" | "${PROJECT_SOURCE_DIR}" | "${CMAKE_SOURCE_DIR}"
    ) {
        return ".".to_owned();
    }
    s
}

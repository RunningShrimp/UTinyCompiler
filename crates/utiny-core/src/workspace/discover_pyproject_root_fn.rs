use super::*;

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
            language_profile: String::new(),
            exports: Vec::new(),
            imports: Vec::new(),
            target_triple: None,
            abi: None,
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
            forced_includes: Vec::new(),
            stdlib: true,
            entry_module: None,
            schema_version: None,
            abi: None,
            target_triple: None,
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
            language_profile: String::new(),
            exports: Vec::new(),
            imports: Vec::new(),
            target_triple: None,
            abi: None,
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
            forced_includes: Vec::new(),
            stdlib: true,
            entry_module: None,
            schema_version: None,
            abi: None,
            target_triple: None,
        }),
    })
}

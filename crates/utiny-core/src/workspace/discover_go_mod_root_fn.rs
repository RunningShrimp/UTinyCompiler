use super::*;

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
            language_profile: String::new(),
            exports: Vec::new(),
            imports: Vec::new(),
            target_triple: None,
            abi: None,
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
            forced_includes: Vec::new(),
            stdlib: true,
            entry_module: None,
            schema_version: None,
            abi: None,
            target_triple: None,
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
            language_profile: String::new(),
            exports: Vec::new(),
            imports: Vec::new(),
            target_triple: None,
            abi: None,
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
            forced_includes: Vec::new(),
            stdlib: true,
            entry_module: None,
            schema_version: None,
            abi: None,
            target_triple: None,
        }),
    })
}

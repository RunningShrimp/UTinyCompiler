use super::*;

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
                language_profile: String::new(),
                exports: Vec::new(),
                imports: Vec::new(),
                target_triple: None,
                abi: None,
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
            forced_includes: Vec::new(),
            stdlib: true,
            entry_module: None,
            schema_version: None,
            abi: None,
            target_triple: None,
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

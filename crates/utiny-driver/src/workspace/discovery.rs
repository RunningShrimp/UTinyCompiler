//! Build-system auto-discovery (`go.mod`, `compile_commands.json`, `pyproject.toml`, `CMakeLists.txt`, `Cargo.toml`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use utiny_base::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_base::workspace_model::{
    DiscoveryMode, Manifest, ModuleSpec, TARGET_NATIVE, WorkspaceConfig,
};
use utiny_frontends::profiles::{LANG_C, LANG_CPP, LANG_GO, LANG_PYTHON, LANG_RUST};

use super::capture::{canonical_relative_file, dedup_preserve_order};
use super::manifest::load_manifest_file;
use super::{ProjectInput, canonicalize_project_root};

// --- discovery ---
// Build-system auto-discovery (`go.mod`, `compile_commands.json`, `pyproject.toml`, `CMakeLists.txt`, `Cargo.toml`).

#[derive(Debug, Deserialize)]
struct CompileCommandEntry {
    directory: String,
    file: String,
    #[serde(default)]
    arguments: Vec<String>,
    #[serde(default)]
    command: Option<String>,
}

pub(crate) fn discover_cargo_root(root: PathBuf) -> DiagnosticResult<ProjectInput> {
    let canon_root = canonicalize_project_root(&root)?;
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
            language_profile: LANG_RUST.to_owned(),
            target: TARGET_NATIVE.to_owned(),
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
            std: None,
            freestanding: false,
            unsigned_char: false,
            short_wchar: false,
            undefs: Vec::new(),
            codegen_flags: Vec::new(),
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

pub(crate) fn discover_go_mod_root(root: PathBuf) -> DiagnosticResult<ProjectInput> {
    let canon_root = canonicalize_project_root(&root)?;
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
            language_profile: LANG_GO.to_owned(),
            target: TARGET_NATIVE.to_owned(),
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
            std: None,
            freestanding: false,
            unsigned_char: false,
            short_wchar: false,
            undefs: Vec::new(),
            codegen_flags: Vec::new(),
        }),
    })
}

pub(crate) fn discover_compile_commands(
    root: PathBuf,
    cc_path: PathBuf,
) -> DiagnosticResult<ProjectInput> {
    let canon_root = canonicalize_project_root(&root)?;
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
    let mut all_includes = Vec::new();
    let mut seen_all_includes = BTreeSet::new();
    let mut all_defines = BTreeMap::new();
    let mut all_undefs = Vec::new();
    let mut seen_undefs = BTreeSet::new();
    let mut all_forced_includes = Vec::new();
    let mut seen_forced_includes = BTreeSet::new();
    let mut all_codegen_flags = Vec::new();
    let mut seen_codegen_flags = BTreeSet::new();
    let mut stdlib = true;
    let mut freestanding = false;
    let mut unsigned_char = false;
    let mut short_wchar = false;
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
            if arg == "-I" || arg == "-isystem" {
                if let Some(inc) = argv.get(i + 1) {
                    if let Some(rel) = resolve_include_dir(&canon_root, &base_dir, inc)? {
                        if seen_all_includes.insert(rel.clone()) {
                            all_includes.push(rel.clone());
                        }
                        mod_includes.push(rel);
                    }
                    i += 2;
                    continue;
                }
            } else if let Some(rest) = arg.strip_prefix("-I") {
                if !rest.is_empty() {
                    if let Some(rel) = resolve_include_dir(&canon_root, &base_dir, rest)? {
                        if seen_all_includes.insert(rel.clone()) {
                            all_includes.push(rel.clone());
                        }
                        mod_includes.push(rel);
                    }
                }
            } else if let Some(rest) = arg.strip_prefix("-isystem") {
                if !rest.is_empty() {
                    if let Some(rel) = resolve_include_dir(&canon_root, &base_dir, rest)? {
                        if seen_all_includes.insert(rel.clone()) {
                            all_includes.push(rel.clone());
                        }
                        mod_includes.push(rel);
                    }
                }
            } else if arg == "-include" {
                if let Some(hdr) = argv.get(i + 1) {
                    let hpath = PathBuf::from(hdr);
                    let joined_h = if hpath.is_absolute() {
                        hpath
                    } else {
                        base_dir.join(hpath)
                    };
                    if let Ok(rel) = canonical_relative_file(&canon_root, &joined_h) {
                        if seen_forced_includes.insert(rel.clone()) {
                            all_forced_includes.push(rel);
                        }
                    }
                    i += 2;
                    continue;
                }
            } else if let Some(rest) = arg.strip_prefix("-include") {
                if !rest.is_empty() {
                    let hpath = PathBuf::from(rest);
                    let joined_h = if hpath.is_absolute() {
                        hpath
                    } else {
                        base_dir.join(hpath)
                    };
                    if let Ok(rel) = canonical_relative_file(&canon_root, &joined_h) {
                        if seen_forced_includes.insert(rel.clone()) {
                            all_forced_includes.push(rel);
                        }
                    }
                }
            } else if arg == "-nostdinc" {
                stdlib = false;
            } else if arg == "-ffreestanding" {
                freestanding = true;
            } else if arg == "-funsigned-char" {
                unsigned_char = true;
            } else if arg == "-fshort-wchar" {
                short_wchar = true;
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
                    if seen_undefs.insert(name.clone()) {
                        all_undefs.push(name.clone());
                    }
                    i += 2;
                    continue;
                }
            } else if let Some(rest) = arg.strip_prefix("-U") {
                if !rest.is_empty() {
                    mod_defines.remove(rest);
                    if seen_undefs.insert(rest.to_owned()) {
                        all_undefs.push(rest.to_owned());
                    }
                }
            } else if utiny_base::workspace_model::is_allowlisted_codegen_flag(arg)
                && seen_codegen_flags.insert(arg.clone())
            {
                all_codegen_flags.push(arg.clone());
            }
            i += 1;
        }
        dedup_preserve_order(&mut mod_includes);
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
    let include_dirs: Vec<String> = all_includes;

    Ok(ProjectInput {
        root: canon_root,
        manifest: Manifest {
            language_profile: if is_cpp {
                LANG_CPP.to_owned()
            } else {
                LANG_C.to_owned()
            },
            target: TARGET_NATIVE.to_owned(),
            files: all_files,
        },
        workspace: Some(WorkspaceConfig {
            discovery: DiscoveryMode::CompileCommands,
            module_path: None,
            modules,
            include_dirs,
            defines: all_defines,
            forced_includes: all_forced_includes,
            stdlib,
            entry_module: None,
            schema_version: None,
            abi: None,
            target_triple: None,
            std: None,
            freestanding,
            unsigned_char,
            short_wchar,
            undefs: all_undefs,
            codegen_flags: all_codegen_flags,
        }),
    })
}

pub(crate) fn discover_pyproject_root(root: PathBuf) -> DiagnosticResult<ProjectInput> {
    let canon_root = canonicalize_project_root(&root)?;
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
            language_profile: LANG_PYTHON.to_owned(),
            target: TARGET_NATIVE.to_owned(),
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
            std: None,
            freestanding: false,
            unsigned_char: false,
            short_wchar: false,
            undefs: Vec::new(),
            codegen_flags: Vec::new(),
        }),
    })
}

pub(crate) fn discover_cmake_root(root: PathBuf) -> DiagnosticResult<ProjectInput> {
    let canon_root = canonicalize_project_root(&root)?;
    let cmake_path = canon_root.join("CMakeLists.txt");
    let cmake_text = fs::read_to_string(&cmake_path).map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            format!("cannot read CMakeLists.txt in project root: {error}"),
            "ensure CMakeLists.txt exists at the workspace root",
        )
    })?;

    let mut include_dirs: Vec<String> = Vec::new();
    let mut seen_include_dirs: BTreeSet<String> = BTreeSet::new();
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
                        if seen_include_dirs.insert(rel.clone()) {
                            include_dirs.push(rel);
                        }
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
                        if seen_include_dirs.insert(rel.clone()) {
                            include_dirs.push(rel);
                        }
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
            language_profile: LANG_CPP.to_owned(),
            target: TARGET_NATIVE.to_owned(),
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
            std: None,
            freestanding: false,
            unsigned_char: false,
            short_wchar: false,
            undefs: Vec::new(),
            codegen_flags: Vec::new(),
        }),
    })
}

pub(crate) fn resolve_include_dir(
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

pub(crate) fn parse_go_mod_module_path(text: &str) -> Option<String> {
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

pub(crate) fn should_skip_dir_name(name: &str) -> bool {
    name.starts_with('.')
        || name.starts_with('_')
        || matches!(name, "vendor" | "testdata" | "target" | "node_modules")
}

pub(crate) fn walk_go_packages(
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

pub(crate) fn go_build_tags_compatible(bytes: &[u8]) -> bool {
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

pub(crate) fn split_define(raw: &str) -> (String, String) {
    if let Some((k, v)) = raw.split_once('=') {
        (k.to_owned(), v.to_owned())
    } else {
        (raw.to_owned(), "1".to_owned())
    }
}

pub(crate) fn split_command_line(cmd: &str) -> Vec<String> {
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

pub(crate) fn is_cpp_source_ext(path: &str) -> bool {
    path.ends_with(".cpp")
        || path.ends_with(".cc")
        || path.ends_with(".cxx")
        || path.ends_with(".C")
}

pub(crate) fn walk_files_by_ext(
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

pub(crate) fn parse_toml_section_string(text: &str, section: &str, key: &str) -> Option<String> {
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

pub(crate) fn parse_toml_string_array(text: &str, section: &str, key: &str) -> Vec<String> {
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

pub(crate) fn parse_cmake_commands(text: &str) -> Vec<(String, Vec<String>)> {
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

pub(crate) fn is_cmake_keyword(arg: &str) -> bool {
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

pub(crate) fn clean_cmake_path_arg(arg: &str) -> String {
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

#[cfg(test)]
mod tests {
    use crate::workspace::discovery::{
        clean_cmake_path_arg, discover_cargo_root, discover_cmake_root, discover_compile_commands,
        discover_pyproject_root, go_build_tags_compatible, parse_cmake_commands,
        parse_go_mod_module_path, parse_toml_section_string, parse_toml_string_array,
        resolve_include_dir, split_command_line, walk_files_by_ext, walk_go_packages,
    };
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Tmp(PathBuf);
    impl Tmp {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(1);
            let p = std::env::temp_dir().join(format!(
                "utiny-w7c-disc-{tag}-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn write(&self, rel: &str, text: &str) -> PathBuf {
            let p = self.0.join(rel);
            if let Some(par) = p.parent() {
                fs::create_dir_all(par).unwrap();
            }
            fs::write(&p, text).unwrap();
            p
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn test_v2_w7_cov_discovery_cargo_pyproject_and_cmake() {
        // Cargo: missing Cargo.toml, empty workspace, multi-member workspace with rootless crate.
        let empty = Tmp::new("cargo-empty");
        assert!(discover_cargo_root(empty.0.clone()).is_err());

        empty.write("Cargo.toml", "[package]\nname = \"empty\"\n");
        let err = discover_cargo_root(empty.0.clone()).unwrap_err();
        assert_eq!(err.code, "E-PROJECT-DISCOVERY");

        let ws = Tmp::new("cargo-ws");
        ws.write(
            "Cargo.toml",
            "[workspace]\nmembers = [\n  \"m_a\",\n  \"m_empty\",\n  \"m_flat\"\n]\n",
        );
        ws.write("m_a/Cargo.toml", "[package]\nname = \"m_a\"\n");
        ws.write("m_a/src/lib.rs", "pub fn a() -> i32 { 1 }\n");
        ws.write("m_empty/Cargo.toml", "[package]\nname = \"m_empty\"\n");
        ws.write("m_flat/Cargo.toml", "# no package name\n");
        ws.write("m_flat/lib.rs", "pub fn f() -> i32 { 2 }\n");
        let pi = discover_cargo_root(ws.0.clone()).unwrap();
        assert_eq!(pi.manifest.files, vec!["m_a/src/lib.rs", "m_flat/lib.rs"]);
        assert_eq!(pi.workspace.unwrap().modules.len(), 2);

        // PyProject: missing, empty, duplicate module id, root __init__.py.
        let py_empty = Tmp::new("py-empty");
        assert_eq!(
            discover_pyproject_root(py_empty.0.clone())
                .unwrap_err()
                .code,
            "E-PROJECT-DISCOVERY"
        );
        py_empty.write("pyproject.toml", "[project]\nname = 'demo'\n");
        assert_eq!(
            discover_pyproject_root(py_empty.0.clone())
                .unwrap_err()
                .code,
            "E-PROJECT-DISCOVERY"
        );
        py_empty.write("foo.py", "x = 1\n");
        py_empty.write("src/foo.py", "x = 2\n");
        assert_eq!(
            discover_pyproject_root(py_empty.0.clone())
                .unwrap_err()
                .code,
            "E-PROJECT-MODULE-DUP"
        );

        let py_ok = Tmp::new("py-ok");
        py_ok.write("pyproject.toml", "[project]\nname = \"mypkg\"\n");
        py_ok.write("__init__.py", "v = 1\n");
        py_ok.write("pkg/__init__.py", "v = 2\n");
        py_ok.write("src/util.py", "def f(): return 1\n");
        let py_pi = discover_pyproject_root(py_ok.0.clone()).unwrap();
        let py_mods: Vec<_> = py_pi
            .workspace
            .unwrap()
            .modules
            .into_iter()
            .map(|m| m.id)
            .collect();
        assert_eq!(py_mods, vec!["mypkg", "pkg", "util"]);

        // CMake: missing, empty, explicit commands + fallback walk.
        let cm_empty = Tmp::new("cm-empty");
        assert_eq!(
            discover_cmake_root(cm_empty.0.clone()).unwrap_err().code,
            "E-PROJECT-DISCOVERY"
        );
        cm_empty.write("CMakeLists.txt", "cmake_minimum_required(VERSION 3.20)\n");
        assert_eq!(
            discover_cmake_root(cm_empty.0.clone()).unwrap_err().code,
            "E-PROJECT-DISCOVERY"
        );

        let cm_fb = Tmp::new("cm-fallback");
        cm_fb.write(
            "CMakeLists.txt",
            "include_directories(PUBLIC inc)\nadd_definitions(-DFOO=2 -DBAR)\ntarget_compile_definitions(app PRIVATE BAZ=3)\n",
        );
        cm_fb.write("inc/h.hpp", "// header\n");
        cm_fb.write("src/a.cpp", "int a() { return 1; }\n");
        let fb_pi = discover_cmake_root(cm_fb.0.clone()).unwrap();
        assert_eq!(fb_pi.manifest.files, vec!["src/a.cpp"]);
        let fb_ws = fb_pi.workspace.unwrap();
        assert_eq!(fb_ws.include_dirs, vec!["inc"]);
        assert_eq!(fb_ws.defines.get("FOO").map(String::as_str), Some("2"));
        assert_eq!(fb_ws.defines.get("BAR").map(String::as_str), Some("1"));
        assert_eq!(fb_ws.defines.get("BAZ").map(String::as_str), Some("3"));

        let cm_exp = Tmp::new("cm-explicit");
        cm_exp.write(
            "CMakeLists.txt",
            "target_include_directories(app PUBLIC \"${CMAKE_CURRENT_SOURCE_DIR}/inc\")\nadd_executable(app src/main.cc)\nadd_library(lib STATIC src/lib.cxx)\n",
        );
        cm_exp.write("inc/h.hpp", "");
        cm_exp.write("src/main.cc", "int main() { return 0; }\n");
        cm_exp.write("src/lib.cxx", "int k() { return 1; }\n");
        let exp_pi = discover_cmake_root(cm_exp.0.clone()).unwrap();
        assert_eq!(exp_pi.manifest.files, vec!["src/lib.cxx", "src/main.cc"]);
    }

    #[test]
    fn test_v2_w7_cov_discovery_compile_commands_symlinks_and_parsers() {
        let tmp = Tmp::new("cc");
        tmp.write("inc/a.h", "");
        tmp.write("sys/b.h", "");
        tmp.write("force1.h", "");
        tmp.write("force2.h", "");
        tmp.write("src/unit.c", "int f(void) { return 0; }\n");
        let canon_root = tmp.0.canonicalize().unwrap();
        let abs_inc = canon_root.join("inc");
        let abs_force = canon_root.join("force1.h");
        let cc_json = serde_json::json!([
            {
                "directory": canon_root.to_string_lossy(),
                "file": "src/unit.c",
                "arguments": [
                    "cc",
                    "-I", abs_inc.to_string_lossy(),
                    "-Iinc",
                    "-isystemsys",
                    "-include", abs_force.to_string_lossy(),
                    "-includeforce2.h",
                    "-nostdinc",
                    "-ffreestanding",
                    "-funsigned-char",
                    "-fshort-wchar",
                    "-D", "A=1",
                    "-DB=2",
                    "-U", "A",
                    "-UB",
                    "-c", "src/unit.c"
                ]
            }
        ]);
        let cc_path = tmp.write("compile_commands.json", &cc_json.to_string());
        assert_eq!(
            discover_compile_commands(tmp.0.clone(), tmp.0.join("missing.json"))
                .unwrap_err()
                .code,
            "E-PROJECT-DISCOVERY"
        );
        let bad_cc = tmp.write("bad.json", "{");
        assert_eq!(
            discover_compile_commands(tmp.0.clone(), bad_cc)
                .unwrap_err()
                .code,
            "E-PROJECT-DISCOVERY"
        );
        let empty_cc = tmp.write("empty.json", "[]");
        assert_eq!(
            discover_compile_commands(tmp.0.clone(), empty_cc)
                .unwrap_err()
                .code,
            "E-PROJECT-DISCOVERY"
        );
        let pi = discover_compile_commands(tmp.0.clone(), cc_path).unwrap();
        let ws = pi.workspace.unwrap();
        assert!(!ws.stdlib);
        assert!(ws.freestanding);
        assert!(ws.unsigned_char);
        assert!(ws.short_wchar);
        assert_eq!(ws.include_dirs, vec!["inc", "sys"]);
        assert_eq!(ws.forced_includes, vec!["force1.h", "force2.h"]);
        assert_eq!(ws.undefs, vec!["A", "B"]);
        assert!(ws.modules[0].defines.is_empty());

        // resolve_include_dir: missing, root '.', escape, symlink.
        assert_eq!(
            resolve_include_dir(&canon_root, &canon_root, "no-such-dir").unwrap(),
            None
        );
        assert_eq!(
            resolve_include_dir(&canon_root, &canon_root, ".").unwrap(),
            Some(".".to_owned())
        );
        let outside = Tmp::new("outside");
        assert_eq!(
            resolve_include_dir(&canon_root, &canon_root, outside.0.to_str().unwrap())
                .unwrap_err()
                .code,
            "E-PROJECT-PATH-ESCAPE"
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.0.as_path(), tmp.0.join("sym_inc")).unwrap();
            assert_eq!(
                resolve_include_dir(&canon_root, &canon_root, "sym_inc")
                    .unwrap_err()
                    .code,
                "E-PROJECT-NONREGULAR-FILE"
            );
            tmp.write("real.go", "package p\n");
            std::os::unix::fs::symlink(tmp.0.join("real.go"), tmp.0.join("sym.go")).unwrap();
            let mut go_out = BTreeMap::new();
            assert_eq!(
                walk_go_packages(&canon_root, &canon_root, &mut go_out)
                    .unwrap_err()
                    .code,
                "E-PROJECT-NONREGULAR-FILE"
            );
            let mut rs_out = Vec::new();
            assert_eq!(
                walk_files_by_ext(&canon_root, &canon_root, &[".go"], &[], &mut rs_out)
                    .unwrap_err()
                    .code,
                "E-PROJECT-NONREGULAR-FILE"
            );
        }

        // Go build tags and module path parsing.
        assert!(go_build_tags_compatible(&[0xff, 0xfe]));
        for blocked in [
            b"//go:build ignore\npackage p\n".as_slice(),
            b"//go:build windows\npackage p\n".as_slice(),
            b"//go:build plan9\npackage p\n".as_slice(),
            b"//go:build js\npackage p\n".as_slice(),
            b"//go:build wasm\npackage p\n".as_slice(),
            b"//go:build cgo\npackage p\n".as_slice(),
        ] {
            assert!(!go_build_tags_compatible(blocked));
        }
        assert_eq!(
            parse_go_mod_module_path("module \"example.com/x\"\n").as_deref(),
            Some("example.com/x")
        );

        // split_command_line, TOML multiline array, CMake command parsing.
        assert_eq!(
            split_command_line(r#"-DMSG="a\"b" 'c d' plain"#),
            vec!["-DMSG=a\"b", "c d", "plain"]
        );
        assert_eq!(
            parse_toml_section_string("[project]\n\nname = 'single'\n", "project", "name")
                .as_deref(),
            Some("single")
        );
        assert_eq!(
            parse_toml_string_array(
                "[workspace]\n# c\nmembers = [\n  \"a\",\n  'b'\n]\n",
                "workspace",
                "members"
            ),
            vec!["a", "b"]
        );
        assert!(
            parse_toml_string_array("[workspace]\nmembers = \"bad\"\n", "workspace", "members")
                .is_empty()
        );
        assert_eq!(
            parse_cmake_commands("# comment\nadd_library(foo \"a (b).cpp\")\n"),
            vec![(
                "add_library".to_owned(),
                vec!["foo".to_owned(), "a (b).cpp".to_owned()]
            )]
        );
        assert_eq!(clean_cmake_path_arg("${PROJECT_SOURCE_DIR}"), ".");
        assert_eq!(
            clean_cmake_path_arg("$<BUILD_INTERFACE:${CMAKE_CURRENT_SOURCE_DIR}/inc>"),
            "inc"
        );
    }
}

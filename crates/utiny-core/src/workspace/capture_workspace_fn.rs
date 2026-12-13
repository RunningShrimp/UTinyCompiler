use super::*;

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
                language_profile: input.manifest.language_profile.clone(),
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
            forced_includes: Vec::new(),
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

    // Capture the union of header extensions of every module profile: a mixed
    // schema_version 2 workspace may combine C and C++ headers.
    let workspace_profile = input.manifest.language_profile.clone();
    let mut module_profiles = BTreeSet::new();
    module_profiles.insert(workspace_profile.clone());
    for m in &cfg.modules {
        if !m.language_profile.is_empty() {
            module_profiles.insert(m.language_profile.clone());
        }
    }
    let mut header_exts = BTreeSet::new();
    for profile in &module_profiles {
        if let Some(descriptor) = lookup_profile(profile) {
            header_exts.extend(descriptor.header_extensions);
        }
    }
    let header_exts: Vec<String> = header_exts.into_iter().collect();
    let mut headers = Vec::new();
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
        .map(|m| -> DiagnosticResult<ModuleSnapshot> {
            let profile = if m.language_profile.is_empty() {
                workspace_profile.clone()
            } else {
                m.language_profile.clone()
            };
            validate_profile(&profile)?;
            validate_profile_target_pair(&profile, &input.manifest.target)?;
            let mut mfiles = m.files.clone();
            mfiles.sort();
            let mut mincs = m.include_dirs.clone();
            mincs.sort();
            Ok(ModuleSnapshot {
                module_id: m.id.clone(),
                language_profile: profile,
                dir: m.dir.clone(),
                files: mfiles,
                include_dirs: mincs,
                defines: m.defines.clone(),
            })
        })
        .collect::<DiagnosticResult<Vec<_>>>()?;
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
        hash_str(&mut hasher, &m.language_profile);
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
        forced_includes: cfg.forced_includes.clone(),
    })
}

pub(super) fn capture_regular_file(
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

pub(super) fn canonical_relative_file(
    canon_root: &Path,
    candidate: &Path,
) -> DiagnosticResult<String> {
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

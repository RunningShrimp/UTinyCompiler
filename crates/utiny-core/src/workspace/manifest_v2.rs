use super::manifest_loader::RawWorkspaceManifest;
use super::*;
use crate::abi::{ABI_ID, SUPPORTED_TARGET_TRIPLES};

/// Workspace manifest schema that carries per-module language profiles.
pub(super) const MANIFEST_SCHEMA_VERSION: u32 = 2;

pub(super) fn abi_manifest_error(
    code: &str,
    stage: &str,
    message: String,
    help: String,
) -> Box<Diagnostic> {
    let mut diag = Diagnostic::project_config(code, message, help);
    diag.stage = stage.to_owned();
    diag
}

pub(super) fn version_missing(message: String) -> Box<Diagnostic> {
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

pub(super) fn manifest_error(message: String, help: &str) -> Box<Diagnostic> {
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
pub(super) fn load_v2(
    root: PathBuf,
    mut raw: RawWorkspaceManifest,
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
        TARGET_VM64_V2.to_owned()
    } else {
        validate_target(&raw.target)?;
        if let Some(triple) = workspace_triple.as_deref() {
            validate_target_triple(triple)?;
        }
        raw.target.clone()
    };
    validate_profile(&raw.language_profile)?;
    validate_profile_target_pair(&raw.language_profile, &target)?;

    match raw.discovery {
        Some(mode @ (DiscoveryMode::GoMod | DiscoveryMode::CompileCommands)) => {
            return load_v2_discovered(root, raw, mode, abi, target, workspace_triple);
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
        validate_profile(&profile)?;
        validate_profile_target_pair(&profile, &target)?;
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
            validate_include_dir_path(inc)?;
        }
    }
    for inc in &raw.include_dirs {
        validate_include_dir_path(inc)?;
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

use super::manifest_loader::RawWorkspaceManifest;
use super::manifest_v2::{MANIFEST_SCHEMA_VERSION, manifest_error};
use super::*;

/// Upgrades a v1-shaped discovery result into the schema_version 2 shape:
/// the discovered packages or translation units all adopt the discovered
/// profile, and the workspace carries the v2 abi identity (SPEC-ABI-001 7.5).
pub(super) fn load_v2_discovered(
    root: PathBuf,
    raw: RawWorkspaceManifest,
    mode: DiscoveryMode,
    abi: String,
    target: String,
    workspace_triple: Option<String>,
) -> DiagnosticResult<ProjectInput> {
    if !raw.modules.is_empty() {
        return Err(manifest_error(
            "schema_version 2 discovery and explicit modules cannot be combined".to_owned(),
            "list modules explicitly and drop discovery, or keep discovery and drop \"modules\"",
        ));
    }
    if !raw.files.is_empty() || !raw.include_dirs.is_empty() || !raw.defines.is_empty() {
        return Err(manifest_error(
            "discovery scans the source tree; \"files\", \"include_dirs\" and \"defines\" cannot be combined with it".to_owned(),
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
    if !raw.language_profile.is_empty() && raw.language_profile != discovered_profile {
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
    cfg.stdlib = raw.stdlib.unwrap_or(true);
    cfg.schema_version = Some(MANIFEST_SCHEMA_VERSION);
    cfg.abi = Some(abi);
    cfg.target_triple = workspace_triple;
    Ok(input)
}

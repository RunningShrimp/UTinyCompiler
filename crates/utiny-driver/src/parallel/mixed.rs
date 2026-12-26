//! Mixed-language modular compilation: compile each language group with its
//! own frontend, then let the linker join the modules through utiny.abi.v1.
//!
//! A schema_version 2 workspace may carry several language profiles. The main
//! pipeline still resolves one frontend from the workspace entry profile; this
//! module is the extra step for the remaining profiles. Every module belongs to
//! exactly one group keyed by its resolved profile, groups compile with the
//! normal wave-parallel pipeline restricted to that group's modules and source
//! files (so per-file frontends never see another language's file), and the
//! merged verified modules stay in canonical module_id order.

use std::collections::{BTreeMap, BTreeSet};

use utiny_base::diagnostic::{Diagnostic, DiagnosticLimits};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::source::Snapshot;
use utiny_base::workspace_model::{ModuleSnapshot, WorkspaceSnapshot};
use utiny_frontends::facts::AnalysisFacts;
use utiny_frontends::registry::FrontendRegistry;
use utiny_frontends::spi::CompilationMode;
use utiny_ir::v2::{VerifiedLibraryArchive, VerifiedModuleIrV2};

use crate::cache::CacheAccess;

use super::compile::{ModularCompileOutcome, compile_modular_v2_parallel};

/// True when at least one module resolves to a profile other than the workspace
/// entry profile. A single-profile workspace keeps the byte-identical old path.
pub(crate) fn is_mixed_workspace(ws: &WorkspaceSnapshot, entry_profile: &str) -> bool {
    let entry_canon = utiny_frontends::profiles::canonical_profile(entry_profile).0;
    ws.modules.iter().any(|m| {
        !m.language_profile.is_empty()
            && utiny_frontends::profiles::canonical_profile(&m.language_profile).0 != entry_canon
    })
}

/// Compiles every language group of a mixed workspace and merges the results.
///
/// Group profiles are visited in sorted order and the merged modules are sorted
/// by module_id, so diagnostics and modules do not depend on the manifest order
/// or on `--jobs`. A profile whose frontend is not `ModularV2` is rejected with
/// `E-ABI-MIXED-UNSUPPORTED` before any group compiles, because a whole-project
/// frontend cannot hand the linker an independent module.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compile_mixed_modular_v2_parallel(
    registry: &FrontendRegistry,
    ws: &WorkspaceSnapshot,
    entry_profile: &str,
    target: &str,
    cache: &mut CacheAccess<'_>,
    jobs: usize,
    limits: DiagnosticLimits,
    collect_facts: bool,
) -> ModularCompileOutcome {
    let mut groups: BTreeMap<&str, Vec<ModuleSnapshot>> = BTreeMap::new();
    for module in &ws.modules {
        let profile = if module.language_profile.is_empty() {
            entry_profile
        } else {
            module.language_profile.as_str()
        };
        groups.entry(profile).or_default().push(module.clone());
    }

    let mut total_bag = DiagnosticBag::new(limits);
    for (profile, modules) in &groups {
        match registry.get(profile) {
            None => total_bag.push_boxed(unknown_profile(profile)),
            Some(frontend)
                if frontend.compilation_mode() != CompilationMode::ModularV2
                    || frontend.as_unit_compiler().is_none() =>
            {
                total_bag.push_boxed(unsupported_profile(profile, modules));
            }
            Some(frontend) => {
                let group_ws = group_workspace(ws, modules);
                if !frontend.supports_modular_workspace(&group_ws) {
                    total_bag.push_boxed(unsupported_profile(profile, modules));
                }
            }
        }
    }

    let mut facts = AnalysisFacts::default();
    let mut modules: Vec<VerifiedModuleIrV2> = Vec::new();
    if !total_bag.has_errors() {
        for (profile, group_modules) in &groups {
            let Some(frontend) = registry.get(profile) else {
                continue;
            };
            let Some(unit_compiler) = frontend.as_unit_compiler() else {
                continue;
            };
            let group_ws = group_workspace(ws, group_modules);
            let outcome = compile_modular_v2_parallel(
                frontend.as_ref(),
                unit_compiler,
                &group_ws,
                &group_ws.snapshot,
                profile,
                target,
                cache,
                jobs,
                limits,
                collect_facts,
            );
            modules.extend(outcome.modules);
            facts.entities.extend(outcome.facts.entities);
            facts.references.extend(outcome.facts.references);
            total_bag.merge(outcome.diagnostics);
        }
    }

    modules.sort_by(|a, b| a.module().module_id.cmp(&b.module().module_id));
    ModularCompileOutcome {
        modules,
        facts,
        diagnostics: total_bag,
    }
}

/// Union of the stdlib archives of every modular profile in the workspace,
/// deterministically ordered and deduplicated by (name, archive digest).
pub(crate) fn mixed_stdlib_archives(
    registry: &FrontendRegistry,
    ws: &WorkspaceSnapshot,
    entry_profile: &str,
) -> Vec<&'static VerifiedLibraryArchive> {
    let mut profiles: BTreeSet<&str> = BTreeSet::new();
    profiles.insert(entry_profile);
    for module in &ws.modules {
        if !module.language_profile.is_empty() {
            profiles.insert(module.language_profile.as_str());
        }
    }
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    let mut archives = Vec::new();
    for profile in profiles {
        let Some(frontend) = registry.get(profile) else {
            continue;
        };
        if frontend.compilation_mode() != CompilationMode::ModularV2 {
            continue;
        }
        for archive in frontend.stdlib_archives(ws) {
            if seen.insert((archive.name.clone(), archive.archive_digest.clone())) {
                archives.push(archive);
            }
        }
    }
    archives
}

/// A workspace narrowed to one language group: only that group's modules and
/// source files, while headers, include dirs, defines and the stdlib switch
/// stay workspace-wide so cross-language headers keep resolving.
fn group_workspace(ws: &WorkspaceSnapshot, modules: &[ModuleSnapshot]) -> WorkspaceSnapshot {
    let wanted: BTreeSet<&str> = modules
        .iter()
        .flat_map(|m| m.files.iter().map(String::as_str))
        .collect();
    let files = ws
        .snapshot
        .files
        .iter()
        .filter(|f| wanted.contains(f.logical_path.as_str()))
        .cloned()
        .collect();
    WorkspaceSnapshot {
        snapshot: Snapshot {
            id: ws.snapshot.id.clone(),
            files,
            diagnostics: ws.snapshot.diagnostics.clone(),
        },
        discovery: ws.discovery,
        module_path: ws.module_path.clone(),
        modules: modules.to_vec(),
        headers: ws.headers.clone(),
        include_dirs: ws.include_dirs.clone(),
        defines: ws.defines.clone(),
        stdlib: ws.stdlib,
        entry_module: ws.entry_module.clone(),
        forced_includes: ws.forced_includes.clone(),
        language_standard: ws.language_standard.clone(),
    }
}

fn unknown_profile(profile: &str) -> Box<Diagnostic> {
    Diagnostic::project_config(
        "E-PROJECT-UNKNOWN-PROFILE",
        format!("unsupported language profile in mixed workspace: {profile}"),
        "register a frontend for every module profile",
    )
}

fn unsupported_profile(profile: &str, modules: &[ModuleSnapshot]) -> Box<Diagnostic> {
    let mut ids: Vec<&str> = modules.iter().map(|m| m.module_id.as_str()).collect();
    ids.sort_unstable();
    let mut diag = Diagnostic::project_config(
        "E-ABI-MIXED-UNSUPPORTED",
        format!(
            "mixed workspace module(s) {} use profile {profile:?}, whose frontend is not module-compilable (ABI-BOUND-16)",
            ids.join(", ")
        ),
        "mixed workspaces need ModularV2 frontends (c11/0.3, c23/0.4, cpp20/0.1, rust2024/0.1, go1/0.3); expose a whole-project frontend through a C ABI static library instead",
    );
    diag.stage = "module_load".to_owned();
    diag.anchor = Some(format!("mixed:{profile}"));
    diag
}

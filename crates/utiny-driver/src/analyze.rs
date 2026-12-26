use std::collections::BTreeMap;

use crate::workspace::{
    validate_profile_target_pair_with_registry, validate_profile_with_registry,
};
use utiny_base::diagnostic::{Diagnostic, DiagnosticLimits};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::workspace_model::WorkspaceSnapshot;
use utiny_base::workspace_model::validate_target;
use utiny_frontends::registry::FrontendRegistry;
use utiny_frontends::spi::{CompilationMode, FrontendProgram, ProjectCompileContext};
use utiny_ir::v2::{ProgramIrV2, link_modules_v2_bag};

use crate::cache::CacheAccess;
use crate::diagnostics;
use crate::outcomes::{AnalysisOutcome, AnalyzedProgram};
use crate::parallel;

pub(crate) fn workspace_utf8_map(ws: &WorkspaceSnapshot) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for h in &ws.headers {
        if let Ok(text) = std::str::from_utf8(&h.bytes) {
            map.insert(h.logical_path.clone(), text.to_owned());
        }
    }
    for f in &ws.snapshot.files {
        if let Ok(text) = std::str::from_utf8(&f.bytes) {
            map.insert(f.logical_path.clone(), text.to_owned());
        }
    }
    map
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn analyze_workspace_bag(
    registry: &FrontendRegistry,
    profile: &str,
    target: &str,
    ws: &WorkspaceSnapshot,
    require_entry: bool,
    cache: &mut CacheAccess<'_>,
    limits: DiagnosticLimits,
    deny_warnings: bool,
    native_extern: bool,
) -> AnalysisOutcome {
    let sources = workspace_utf8_map(ws);
    if let Err(err) = validate_profile_with_registry(profile, registry)
        .and_then(|()| validate_target(target))
        .and_then(|()| validate_profile_target_pair_with_registry(profile, target, registry))
    {
        let mut bag = DiagnosticBag::new(limits);
        bag.push_boxed(err);
        let finalized = bag.finalize_with_options(&sources, deny_warnings);
        return AnalysisOutcome {
            program: AnalyzedProgram::V2(None),
            finalized,
            sources,
            modules: Vec::new(),
        };
    }

    let Some(frontend) = registry.get(profile) else {
        let mut bag = DiagnosticBag::new(limits);
        let err = validate_profile_with_registry(profile, registry)
            .err()
            .unwrap_or_else(|| {
                Diagnostic::project_config(
                    "E-PROJECT-UNKNOWN-PROFILE",
                    format!("unsupported language profile: {profile}"),
                    "use a registered language profile",
                )
            });
        bag.push_boxed(err);
        let finalized = bag.finalize_with_options(&sources, deny_warnings);
        return AnalysisOutcome {
            program: AnalyzedProgram::V2(None),
            finalized,
            sources,
            modules: Vec::new(),
        };
    };

    let mut mode = frontend.compilation_mode();
    if mode == CompilationMode::ModularV2
        && !parallel::is_mixed_workspace(ws, profile)
        && !frontend.supports_modular_workspace(ws)
    {
        // A ModularV2 frontend whose workspace shape needs whole-project
        // resolution (e.g. go1 imports reaching another workspace module)
        // keeps the old single-program path; mixed workspaces keep the
        // grouped path inside the ModularV2 arm below.
        mode = CompilationMode::WholeProjectV2;
    }
    let (program, mut bag, modules) = match mode {
        CompilationMode::WholeProjectV2 => {
            let Some(project_compiler) = frontend.as_project_compiler() else {
                let mut bag = DiagnosticBag::new(limits);
                bag.push_boxed(Diagnostic::project_config(
                    "E-SPI-MODE",
                    format!(
                        "frontend `{profile}` does not implement WholeProjectV2 project compilation"
                    ),
                    "implement `ProjectCompiler` and return `Some(self)` from `as_project_compiler()`",
                ));
                let finalized = bag.finalize_with_options(&sources, deny_warnings);
                return AnalysisOutcome {
                    program: AnalyzedProgram::V2(None),
                    finalized,
                    sources,
                    modules: Vec::new(),
                };
            };
            let jobs = cache.jobs;
            let out = cache.with_bodies_v2(&ws.snapshot, |lex, bodies| {
                let mut ctx = ProjectCompileContext {
                    workspace: ws,
                    target,
                    snapshot_id: &ws.snapshot.id,
                    require_entry,
                    collect_facts: false,
                    jobs,
                    limits,
                    lex_cache: Some(lex),
                    body_cache_v2: Some(bodies),
                };
                let out = project_compiler.compile_project(&mut ctx);
                if out.diagnostics.has_errors() {
                    Err(Box::new(out))
                } else {
                    Ok(out)
                }
            });
            let out = match out {
                Ok(o) => o,
                Err(o) => *o,
            };
            if !out.package_interfaces.is_empty() {
                parallel::record_package_interfaces(profile, &out.package_interfaces, cache);
            }
            let prog = match out.program {
                FrontendProgram::V2(p) => AnalyzedProgram::V2(Some(p)),
                _ => AnalyzedProgram::V2(None),
            };
            (prog, out.diagnostics, Vec::new())
        }
        CompilationMode::ModularV2 => {
            let jobs = cache.jobs;
            // A schema_version 2 workspace may mix language profiles; each
            // language group then compiles with its own ModularV2 frontend and
            // the linker joins them through utiny.abi.v1. A single-profile
            // workspace keeps the byte-identical old path.
            let mixed = parallel::is_mixed_workspace(ws, profile);
            let outcome = if mixed {
                parallel::compile_mixed_modular_v2_parallel(
                    registry, ws, profile, target, cache, jobs, limits, false,
                )
            } else {
                let Some(unit_compiler) = frontend.as_unit_compiler() else {
                    let mut bag = DiagnosticBag::new(limits);
                    bag.push_boxed(Diagnostic::project_config(
                        "E-SPI-MODE",
                        format!(
                            "frontend `{profile}` declares ModularV2 but does not implement UnitCompiler"
                        ),
                        "implement `UnitCompiler` and return `Some(self)` from `as_unit_compiler()`",
                    ));
                    let finalized = bag.finalize_with_options(&sources, deny_warnings);
                    return AnalysisOutcome {
                        program: AnalyzedProgram::V2(None),
                        finalized,
                        sources,
                        modules: Vec::new(),
                    };
                };
                parallel::compile_modular_v2_parallel(
                    frontend.as_ref(),
                    unit_compiler,
                    ws,
                    &ws.snapshot,
                    profile,
                    target,
                    cache,
                    jobs,
                    limits,
                    false,
                )
            };
            let mut bag = outcome.diagnostics;
            let mut linked_prog: Option<ProgramIrV2> = None;
            if !bag.has_errors() {
                let entry_sym = frontend.entry_symbol();
                let stdlib_libs = if mixed {
                    parallel::mixed_stdlib_archives(registry, ws, profile)
                } else {
                    frontend.stdlib_archives(ws)
                };
                let has_entry = outcome
                    .modules
                    .iter()
                    .any(|m| m.module().exports.iter().any(|e| e.symbol == entry_sym));
                if require_entry || has_entry {
                    // Layer split (N-30 follow-up): `check` (require_entry=false)
                    // verifies name resolution only -- an import with no defining
                    // module stays a native-extern placeholder (AC-NATIVE-07), so
                    // calls to declared-but-undefined functions (e.g. C++ friend
                    // declarations) resolve without a link diagnostic. `build`
                    // (require_entry=true) keeps strict resolution and reports
                    // E-LINK-UNRESOLVED-SYMBOL.
                    let link_result = if native_extern || !require_entry {
                        utiny_ir::v2::link_modules_v2_bag_extern(
                            profile,
                            target,
                            &ws.snapshot.id,
                            entry_sym,
                            &outcome.modules,
                            &stdlib_libs,
                            limits,
                            true,
                        )
                    } else {
                        link_modules_v2_bag(
                            profile,
                            target,
                            &ws.snapshot.id,
                            entry_sym,
                            &outcome.modules,
                            &stdlib_libs,
                            limits,
                        )
                    };
                    match link_result {
                        Ok(verified) => {
                            if require_entry {
                                linked_prog = Some(verified.program().clone());
                            }
                        }
                        Err(link_bag) => {
                            bag.merge(link_bag);
                        }
                    }
                }
            }
            (AnalyzedProgram::V2(linked_prog), bag, outcome.modules)
        }
    };

    if bag.is_empty() && !ws.snapshot.diagnostics.is_empty() {
        for d in &ws.snapshot.diagnostics {
            bag.push(d.clone());
        }
    }
    let mut finalized = bag.finalize_with_options(&sources, deny_warnings);
    diagnostics::enrich_diagnostics_for_profile(
        &mut finalized.diagnostics,
        &ws.snapshot,
        Some(profile),
        |d, s| frontend.build_suggestion(d, s),
    );
    AnalysisOutcome {
        program,
        finalized,
        sources,
        modules,
    }
}

use std::collections::BTreeMap;

use crate::workspace::ProjectInput;
use utiny_base::diagnostic::{Diagnostic, DiagnosticLimits};
use utiny_ir::ssa::{SsaModule, Verified, link_ssa_modules};
use utiny_ir::v2::{VerifiedModuleIrV2, default_entry_policy, verify_ir_v2_with_policy};

use crate::analyze::analyze_workspace_bag;
use crate::cache::CacheAccess;
use crate::outcomes::{AnalyzedProgram, CompileFailure, CompiledProgram};
use crate::parallel::{SsaBuildConfig, ssa_build_config_for_input};
use crate::session::Session;

pub(crate) type CompiledUnitResult = (CompiledProgram, Vec<Diagnostic>, BTreeMap<String, String>);

pub(crate) fn compile_any_with_session(
    session: &Session,
    input: &ProjectInput,
    cache: &mut CacheAccess<'_>,
) -> Result<CompiledUnitResult, Box<CompileFailure>> {
    let ssa_cfg = ssa_build_config_for_input(input, None);
    compile_any_with_session_extern(session, input, cache, session.native_extern, &ssa_cfg)
}

pub(crate) fn compile_any_with_session_extern(
    session: &Session,
    input: &ProjectInput,
    cache: &mut CacheAccess<'_>,
    native_extern: bool,
    ssa_cfg: &SsaBuildConfig,
) -> Result<CompiledUnitResult, Box<CompileFailure>> {
    let (snapshot_id, analyzed, warnings, sources, _modules, _ssa_modules) =
        analyze_any_with_session_extern(session, input, true, cache, native_extern, ssa_cfg)?;
    let profile = &input.manifest.language_profile;
    let target = input.manifest.target.clone();
    let verified = match analyzed {
        AnalyzedProgram::V2(program) => {
            let program = program.expect("executable v2 frontend mode produces IR on success");
            let policy = session
                .registry()
                .lookup_descriptor(profile)
                .map_or_else(|| default_entry_policy(profile), |d| d.entry_policy);
            verify_ir_v2_with_policy(program, profile, policy)
                .map(CompiledProgram::V2)
                .map_err(|diagnostic| {
                    Box::new(CompileFailure {
                        snapshot_id: Some(snapshot_id),
                        diagnostics: vec![*diagnostic],
                        sources: sources.clone(),
                        suppressed_cascade_count: 0,
                        truncation: None,
                    })
                })?
        }
        AnalyzedProgram::V3(mods) => {
            let linked = link_ssa_units(profile, mods, &snapshot_id, &sources)?;
            CompiledProgram::V3 {
                snapshot_id,
                target,
                module: linked,
            }
        }
        AnalyzedProgram::Mixed { v2, v3 } => {
            let linked_v3 = link_ssa_units(profile, v3, &snapshot_id, &sources)?;
            let Some(program) = v2 else {
                return Ok((
                    CompiledProgram::V3 {
                        snapshot_id,
                        target,
                        module: linked_v3,
                    },
                    warnings,
                    sources,
                ));
            };
            let entry_in_v3 = linked_v3
                .functions()
                .iter()
                .any(|(_, f)| !f.is_declaration && f.name == "main");
            let verify_res = if entry_in_v3 {
                utiny_ir::v2::verify_ir_v2_library(program, profile)
            } else {
                let policy = session
                    .registry()
                    .lookup_descriptor(profile)
                    .map_or_else(|| default_entry_policy(profile), |d| d.entry_policy);
                verify_ir_v2_with_policy(program, profile, policy)
            };
            let verified_v2 = verify_res.map_err(|diagnostic| {
                Box::new(CompileFailure {
                    snapshot_id: Some(snapshot_id.clone()),
                    diagnostics: vec![*diagnostic],
                    sources: sources.clone(),
                    suppressed_cascade_count: 0,
                    truncation: None,
                })
            })?;
            CompiledProgram::Mixed {
                v2: verified_v2,
                v3: linked_v3,
            }
        }
        AnalyzedProgram::Bridge { ssa, bridges } => {
            let linked_ssa = if ssa.is_empty() {
                None
            } else {
                Some(link_ssa_units(profile, ssa, &snapshot_id, &sources)?)
            };
            CompiledProgram::Bridge {
                snapshot_id,
                target,
                ssa: linked_ssa,
                bridges,
            }
        }
    };
    Ok((verified, warnings, sources))
}

fn link_ssa_units(
    profile: &str,
    mods: Vec<SsaModule<Verified>>,
    snapshot_id: &str,
    sources: &BTreeMap<String, String>,
) -> Result<SsaModule<Verified>, Box<CompileFailure>> {
    if mods.len() == 1 {
        return Ok(mods.into_iter().next().expect("single module exists"));
    }
    link_ssa_modules(profile, &mods).map_err(|bag| {
        Box::new(CompileFailure {
            snapshot_id: Some(snapshot_id.to_owned()),
            diagnostics: bag.items().to_vec(),
            sources: sources.clone(),
            suppressed_cascade_count: 0,
            truncation: None,
        })
    })
}

pub(crate) struct AnalyzedSessionOutput {
    pub(crate) snapshot_id: String,
    pub(crate) program: AnalyzedProgram,
    pub(crate) warnings: Vec<Diagnostic>,
    pub(crate) sources: BTreeMap<String, String>,
    pub(crate) modules: Vec<VerifiedModuleIrV2>,
    pub(crate) ssa_modules: Vec<SsaModule<Verified>>,
    pub(crate) abi_surfaces: Vec<utiny_frontends::spi::BridgeAbiSurface>,
}

pub(crate) fn analyze_any_with_session_full(
    session: &Session,
    input: &ProjectInput,
    require_entry: bool,
    cache: &mut CacheAccess<'_>,
) -> Result<AnalyzedSessionOutput, Box<CompileFailure>> {
    let ssa_cfg = ssa_build_config_for_input(input, None);
    analyze_any_with_session_extern_full(
        session,
        input,
        require_entry,
        cache,
        session.native_extern,
        &ssa_cfg,
    )
}

#[allow(clippy::type_complexity)]
pub(crate) fn analyze_any_with_session(
    session: &Session,
    input: &ProjectInput,
    require_entry: bool,
    cache: &mut CacheAccess<'_>,
) -> Result<
    (
        String,
        AnalyzedProgram,
        Vec<Diagnostic>,
        BTreeMap<String, String>,
        Vec<VerifiedModuleIrV2>,
        Vec<SsaModule<Verified>>,
    ),
    Box<CompileFailure>,
> {
    let out = analyze_any_with_session_full(session, input, require_entry, cache)?;
    Ok((
        out.snapshot_id,
        out.program,
        out.warnings,
        out.sources,
        out.modules,
        out.ssa_modules,
    ))
}

#[allow(clippy::type_complexity)]
pub(crate) fn analyze_any_with_session_extern(
    session: &Session,
    input: &ProjectInput,
    require_entry: bool,
    cache: &mut CacheAccess<'_>,
    native_extern: bool,
    ssa_cfg: &SsaBuildConfig,
) -> Result<
    (
        String,
        AnalyzedProgram,
        Vec<Diagnostic>,
        BTreeMap<String, String>,
        Vec<VerifiedModuleIrV2>,
        Vec<SsaModule<Verified>>,
    ),
    Box<CompileFailure>,
> {
    let out = analyze_any_with_session_extern_full(
        session,
        input,
        require_entry,
        cache,
        native_extern,
        ssa_cfg,
    )?;
    Ok((
        out.snapshot_id,
        out.program,
        out.warnings,
        out.sources,
        out.modules,
        out.ssa_modules,
    ))
}

pub(crate) fn analyze_any_with_session_extern_full(
    session: &Session,
    input: &ProjectInput,
    require_entry: bool,
    cache: &mut CacheAccess<'_>,
    native_extern: bool,
    ssa_cfg: &SsaBuildConfig,
) -> Result<AnalyzedSessionOutput, Box<CompileFailure>> {
    let ws = input
        .capture_workspace_with_registry(session.registry())
        .map_err(|diagnostic| Box::new(CompileFailure::single(None, diagnostic)))?;
    let limits = DiagnosticLimits::clamped(
        session.max_diagnostics,
        DiagnosticLimits::default().max_recovery_steps,
    );
    let outcome = analyze_workspace_bag(
        session.registry(),
        &input.manifest.language_profile,
        &input.manifest.target,
        &ws,
        require_entry,
        cache,
        limits,
        session.deny_warnings,
        native_extern,
        ssa_cfg,
    );
    if outcome.finalized.has_errors() {
        return Err(Box::new(CompileFailure {
            snapshot_id: Some(ws.snapshot.id),
            diagnostics: outcome.finalized.diagnostics,
            sources: outcome.sources,
            suppressed_cascade_count: outcome.finalized.suppressed_cascade_count,
            truncation: outcome
                .finalized
                .truncation
                .truncated
                .then_some(outcome.finalized.truncation),
        }));
    }
    Ok(AnalyzedSessionOutput {
        snapshot_id: ws.snapshot.id,
        program: outcome.program,
        warnings: outcome.finalized.diagnostics,
        sources: outcome.sources,
        modules: outcome.modules,
        ssa_modules: outcome.ssa_modules,
        abi_surfaces: outcome.abi_surfaces,
    })
}

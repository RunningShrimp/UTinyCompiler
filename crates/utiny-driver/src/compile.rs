use std::collections::BTreeMap;

use crate::workspace::ProjectInput;
use utiny_base::diagnostic::{Diagnostic, DiagnosticLimits};
use utiny_ir::ssa::{SsaModule, Verified, link_ssa_modules};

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
    compile_any_with_session_extern(session, input, cache, &ssa_cfg)
}

pub(crate) fn compile_any_with_session_extern(
    session: &Session,
    input: &ProjectInput,
    cache: &mut CacheAccess<'_>,
    ssa_cfg: &SsaBuildConfig,
) -> Result<CompiledUnitResult, Box<CompileFailure>> {
    let (snapshot_id, analyzed, warnings, sources, _ssa_modules) =
        analyze_any_with_session_extern(session, input, cache, ssa_cfg)?;
    let profile = &input.manifest.language_profile;
    let target = input.manifest.target.clone();
    let verified = match analyzed {
        AnalyzedProgram::V3(mods) => {
            let linked = link_ssa_units(profile, mods, &snapshot_id, &sources)?;
            CompiledProgram::V3 {
                snapshot_id,
                target,
                module: linked,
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
    pub(crate) ssa_modules: Vec<SsaModule<Verified>>,
    pub(crate) abi_surfaces: Vec<utiny_frontends::spi::BridgeAbiSurface>,
}

pub(crate) fn analyze_any_with_session_full(
    session: &Session,
    input: &ProjectInput,
    cache: &mut CacheAccess<'_>,
) -> Result<AnalyzedSessionOutput, Box<CompileFailure>> {
    let ssa_cfg = ssa_build_config_for_input(input, None);
    analyze_any_with_session_extern_full(session, input, cache, &ssa_cfg)
}

#[allow(clippy::type_complexity)]
pub(crate) fn analyze_any_with_session(
    session: &Session,
    input: &ProjectInput,
    cache: &mut CacheAccess<'_>,
) -> Result<
    (
        String,
        AnalyzedProgram,
        Vec<Diagnostic>,
        BTreeMap<String, String>,
        Vec<SsaModule<Verified>>,
    ),
    Box<CompileFailure>,
> {
    let out = analyze_any_with_session_full(session, input, cache)?;
    Ok((
        out.snapshot_id,
        out.program,
        out.warnings,
        out.sources,
        out.ssa_modules,
    ))
}

#[allow(clippy::type_complexity)]
pub(crate) fn analyze_any_with_session_extern(
    session: &Session,
    input: &ProjectInput,
    cache: &mut CacheAccess<'_>,
    ssa_cfg: &SsaBuildConfig,
) -> Result<
    (
        String,
        AnalyzedProgram,
        Vec<Diagnostic>,
        BTreeMap<String, String>,
        Vec<SsaModule<Verified>>,
    ),
    Box<CompileFailure>,
> {
    let out = analyze_any_with_session_extern_full(session, input, cache, ssa_cfg)?;
    Ok((
        out.snapshot_id,
        out.program,
        out.warnings,
        out.sources,
        out.ssa_modules,
    ))
}

pub(crate) fn analyze_any_with_session_extern_full(
    session: &Session,
    input: &ProjectInput,
    cache: &mut CacheAccess<'_>,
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
        cache,
        limits,
        session.deny_warnings,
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
        ssa_modules: outcome.ssa_modules,
        abi_surfaces: outcome.abi_surfaces,
    })
}

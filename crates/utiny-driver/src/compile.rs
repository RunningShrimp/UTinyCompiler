use std::collections::BTreeMap;

use crate::workspace::ProjectInput;
use utiny_base::diagnostic::{Diagnostic, DiagnosticLimits};
use utiny_ir::v2::{VerifiedModuleIrV2, default_entry_policy, verify_ir_v2_with_policy};

use crate::analyze::analyze_workspace_bag;
use crate::cache::CacheAccess;
use crate::outcomes::{AnalyzedProgram, CompileFailure, CompiledProgram};
use crate::session::Session;

pub(crate) type CompiledUnitResult = (CompiledProgram, Vec<Diagnostic>, BTreeMap<String, String>);

pub(crate) fn compile_any_with_session(
    session: &Session,
    input: &ProjectInput,
    cache: &mut CacheAccess<'_>,
) -> Result<CompiledUnitResult, Box<CompileFailure>> {
    compile_any_with_session_extern(session, input, cache, session.native_extern)
}

pub(crate) fn compile_any_with_session_extern(
    session: &Session,
    input: &ProjectInput,
    cache: &mut CacheAccess<'_>,
    native_extern: bool,
) -> Result<CompiledUnitResult, Box<CompileFailure>> {
    let (snapshot_id, analyzed, warnings, sources, _modules) =
        analyze_any_with_session_extern(session, input, true, cache, native_extern)?;
    let profile = &input.manifest.language_profile;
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
    };
    Ok((verified, warnings, sources))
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
    ),
    Box<CompileFailure>,
> {
    analyze_any_with_session_extern(session, input, require_entry, cache, session.native_extern)
}

#[allow(clippy::type_complexity)]
pub(crate) fn analyze_any_with_session_extern(
    session: &Session,
    input: &ProjectInput,
    require_entry: bool,
    cache: &mut CacheAccess<'_>,
    native_extern: bool,
) -> Result<
    (
        String,
        AnalyzedProgram,
        Vec<Diagnostic>,
        BTreeMap<String, String>,
        Vec<VerifiedModuleIrV2>,
    ),
    Box<CompileFailure>,
> {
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
    Ok((
        ws.snapshot.id,
        outcome.program,
        outcome.finalized.diagnostics,
        outcome.sources,
        outcome.modules,
    ))
}

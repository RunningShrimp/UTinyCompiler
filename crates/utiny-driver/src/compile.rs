use std::collections::BTreeMap;

use utiny_core::diagnostic::{Diagnostic, DiagnosticLimits};
use utiny_core::project::{EntrySignaturePolicy, ProjectInput};
use utiny_ir::v2::{VerifiedModuleIrV2, verify_ir_v2};
use utiny_ir::{ProgramIr, VerifiedIr, verify_ir, verify_ir_go0};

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
        analyze_any_with_session_extern(session, input, true, cache, native_extern, true)?;
    let profile = &input.manifest.language_profile;
    let verified = match analyzed {
        AnalyzedProgram::V1(program) => {
            let program = program.expect("executable frontend mode produces IR on success");
            let policy = session
                .registry()
                .get(profile)
                .map(|f| f.descriptor().entry_policy)
                .unwrap_or(EntrySignaturePolicy::UnitReturn);
            verify_v1_program(policy, program)
                .map(CompiledProgram::V1)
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
        AnalyzedProgram::V2(program) => {
            let program = program.expect("executable v2 frontend mode produces IR on success");
            verify_ir_v2(program, profile)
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
    analyze_any_with_session_extern(
        session,
        input,
        require_entry,
        cache,
        session.native_extern,
        true,
    )
}

#[allow(clippy::type_complexity)]
pub(crate) fn analyze_any_with_session_extern(
    session: &Session,
    input: &ProjectInput,
    require_entry: bool,
    cache: &mut CacheAccess<'_>,
    native_extern: bool,
    needs_whole_program: bool,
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
        .capture_workspace()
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
        needs_whole_program,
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

fn verify_v1_program(
    policy: EntrySignaturePolicy,
    program: ProgramIr,
) -> Result<VerifiedIr, Box<Diagnostic>> {
    match policy {
        EntrySignaturePolicy::I32Return => verify_ir(program),
        EntrySignaturePolicy::UnitReturn | EntrySignaturePolicy::AnyScalarOrUnit => {
            verify_ir_go0(program)
        }
        // asm-cpp (`AsmUnit`) is IR v2 only: its programs never reach the v1
        // verifier (FEAT-F-04).
        EntrySignaturePolicy::AsmUnit => {
            unreachable!("asm-cpp programs are IR v2 and never reach the v1 verifier")
        }
    }
}

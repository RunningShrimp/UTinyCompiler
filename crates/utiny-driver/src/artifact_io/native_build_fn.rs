//! `build_native_artifact` body, split out of `temp_sequence.rs` to stay under
//! the 300-line layout rule. N-01 (2026-12-18): the non-linked emit forms
//! (`obj`/`llvm-ir`/`c11`) on a program where no module exports the entry
//! symbol skip IR linking entirely and emit each verified module directly
//! (`SPEC-NATIVE-001` AC-NATIVE-12); linked forms keep the entry-mandatory
//! whole-program path.
use super::*;
use crate::outcomes::AnalyzedProgram;
use utiny_backend::spi::EmitKind;
/// True for the emit forms whose artifact is a linked whole program. The pure
/// text forms and the raw object form can be published without any link step,
/// so a program without an entry symbol does not enter the IR linker.
fn needs_whole_program(emit: EmitKind) -> bool {
    !matches!(emit, EmitKind::Object | EmitKind::LlvmIr | EmitKind::C11)
}
/// The multi-module refusal is a caller error (usage, exit code 2); every other
/// backend failure stays a build failure (exit code 1).
fn unlinked_err(d: Box<Diagnostic>) -> DiagnosticReport {
    if d.code == "E-NATIVE-OBJ-MULTI-MODULE" {
        DiagnosticReport::from(CommandError::Invalid(d))
    } else {
        DiagnosticReport::from(CommandError::Failed(d))
    }
}
pub(crate) fn build_native_artifact_with_request(
    session: &Session,
    input: &ProjectInput,
    output: &Path,
    request: &NativeBuildRequest,
) -> Result<BuildArtifactResult, DiagnosticReport> {
    // Native builds permit native-external imports (`-L DIR -l LIB` library
    // symbols survive whole-program linking as `extern_imports`, AC-NATIVE-07).
    let link = needs_whole_program(request.emit);
    let mut cache = session.cache_access(input);
    let (snapshot_id, analyzed, mut warnings, sources, modules) =
        crate::compile::analyze_any_with_session_extern(
            session, input, true, &mut cache, true, link,
        )
        .map_err(DiagnosticReport::from)?;
    let reuse = cache.reuse;
    // r19-c3: `stdlib == false` maps to the freestanding entry-less lane. The
    // explicit-manifest branch captures stdlib=false (`capture_workspace_fn`).
    let freestanding = input.workspace.as_ref().is_none_or(|w| !w.stdlib);
    let opts = utiny_backend::pipeline::NativeBuildOptions {
        cache_dir: request
            .cache_dir
            .clone()
            .unwrap_or_else(|| Path::new(".utiny/cache").to_path_buf()),
        debug: request.debug,
        opt_level: request.opt_level,
        safety_checks: request.safety_checks,
        sources: sources.clone(),
        cc_override: request.cc_override.clone(),
        linker_override: request.linker_override.clone(),
        link_dirs: request.link_dirs.clone(),
        link_libs: request.link_libs.clone(),
        target_triple: request.target_triple.clone(),
        cc_args: request.cc_args.clone(),
        freestanding,
    };
    let backend = utiny_backend::registry::BackendRegistry::builtin()
        .get(&request.backend)
        .map_err(|d| DiagnosticReport::from(CommandError::Invalid(d)))?;
    let profile = &input.manifest.language_profile;
    let info = match analyzed {
        AnalyzedProgram::V2(Some(program)) => {
            let verified = utiny_ir::v2::verify_ir_v2(program, profile).map_err(|diagnostic| {
                DiagnosticReport::from(CompileFailure {
                    snapshot_id: Some(snapshot_id.clone()),
                    diagnostics: vec![*diagnostic],
                    sources: sources.clone(),
                    suppressed_cascade_count: 0,
                    truncation: None,
                })
            })?;
            // Route C (design 2026-12-11 §3.2): native lowering consumes real
            // bodies — materialize lazy side-table stubs before codegen.
            let verified = utiny_ir::v2::materialize_lazy_functions(verified)
                .map_err(|d| DiagnosticReport::from(CommandError::Failed(d)))?;
            utiny_backend::pipeline::build_native_artifact_with_backend(
                &verified,
                output,
                request.emit,
                &opts,
                backend.as_ref(),
            )
            .map_err(|d| DiagnosticReport::from(CommandError::Failed(d)))?
        }
        AnalyzedProgram::V2(None) if !link && !modules.is_empty() => {
            utiny_backend::pipeline::build_native_unlinked_modules(
                &modules,
                output,
                request.emit,
                &opts,
                backend.as_ref(),
            )
            .map_err(unlinked_err)?
        }
        _ => {
            return Err(DiagnosticReport::from(CommandError::Invalid(
                Diagnostic::project_config(
                    "E-NATIVE-TARGET-MISMATCH",
                    "--target native requires a v2 IR language profile",
                    "use a c11/go1/c23/go1.27/py3/cpp20/rust2024 v2 profile for native builds",
                ),
            )));
        }
    };
    // AC-NATIVE-07: emit the suppressible W-NATIVE-SAFETY-DISABLED warning when
    // the user explicitly disables deterministic safety traps.
    if !request.safety_checks {
        let mut w = Diagnostic::project_config(
            "W-NATIVE-SAFETY-DISABLED",
            "deterministic runtime safety checks are disabled for this native build",
            "div-by-zero / overflow / bounds / null / shift / cast traps are suppressed; re-enable with `--safety-checks on` (default) to reproduce the VM's deterministic trap behavior",
        );
        w.severity = "warning".to_owned();
        warnings.push(*w);
    }
    // asm-cpp/0.1 (FEAT-F-04): audit note distinguishing the two stages —
    // stage 1 is utiny's preprocessor (the `--emit asm` text), stage 2 is
    // the downstream assembler invoked through the toolchain driver.
    if request.backend == "asm-emit" {
        let mut w = Diagnostic::project_config(
            "W-ASM-STAGES",
            "asm-cpp pipeline stages: utiny preprocesses, the downstream toolchain assembles",
            "the --emit asm text is utiny's stage-1 preprocessor output; the .o bytes are produced downstream by the assembler via the toolchain driver",
        );
        w.severity = "warning".to_owned();
        warnings.push(*w);
    }
    let artifact_bytes = std::fs::read(&info.artifact_path).unwrap_or_default();
    Ok(BuildArtifactResult {
        identity: ArtifactIdentity {
            snapshot_id,
            artifact_digest: digest_bytes(&artifact_bytes),
            target: "native".to_owned(),
            format: request.emit.as_str().to_owned(),
        },
        warnings,
        sources,
        reuse,
    })
}

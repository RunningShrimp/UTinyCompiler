use super::*;

pub fn compile_merged_workspace_with_cache(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
    facts: Option<&mut AnalysisFacts>,
    cache: Option<&mut dyn LexCache>,
    body_cache: Option<&mut dyn BodyCacheV2>,
) -> Go1Result<Option<ProgramIrV2>> {
    let (prog, bag) = compile_with_cache_bag_inner(
        files,
        target,
        snapshot_id,
        require_entry,
        facts,
        cache,
        body_cache,
        true,
        GoStandardMode::Go1_22,
        DiagnosticLimits::default(),
        false,
    );
    if let Some(err) = bag.items().iter().find(|d| d.is_error()).cloned() {
        return Err(Box::new(err));
    }
    Ok(prog)
}

#[allow(clippy::too_many_arguments)]
pub fn compile_with_cache_bag(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
    facts: Option<&mut AnalysisFacts>,
    cache: Option<&mut dyn LexCache>,
    body_cache: Option<&mut dyn BodyCacheV2>,
    limits: DiagnosticLimits,
) -> (Option<ProgramIrV2>, DiagnosticBag) {
    compile_with_cache_bag_inner(
        files,
        target,
        snapshot_id,
        require_entry,
        facts,
        cache,
        body_cache,
        false,
        GoStandardMode::Go1_22,
        limits,
        false,
    )
}

/// Check-mode compilation: runs the same whole-program lowering as `build`
/// without requiring an entry, so `Session::check` can run the same IR
/// verifier as the build channels. Callers verify a returned program when
/// it has a `main` entry.
pub fn compile_check_bag(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    facts: Option<&mut AnalysisFacts>,
    cache: Option<&mut dyn LexCache>,
    body_cache: Option<&mut dyn BodyCacheV2>,
    limits: DiagnosticLimits,
) -> (Option<ProgramIrV2>, DiagnosticBag) {
    compile_with_cache_bag_inner(
        files,
        target,
        snapshot_id,
        false,
        facts,
        cache,
        body_cache,
        false,
        GoStandardMode::Go1_22,
        limits,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn compile_merged_workspace_bag(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
    facts: Option<&mut AnalysisFacts>,
    cache: Option<&mut dyn LexCache>,
    body_cache: Option<&mut dyn BodyCacheV2>,
    limits: DiagnosticLimits,
) -> (Option<ProgramIrV2>, DiagnosticBag) {
    compile_merged_workspace_with_mode_bag(
        files,
        target,
        snapshot_id,
        require_entry,
        facts,
        cache,
        body_cache,
        GoStandardMode::Go1_22,
        limits,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn compile_merged_workspace_with_mode_bag(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
    facts: Option<&mut AnalysisFacts>,
    cache: Option<&mut dyn LexCache>,
    body_cache: Option<&mut dyn BodyCacheV2>,
    mode: GoStandardMode,
    limits: DiagnosticLimits,
) -> (Option<ProgramIrV2>, DiagnosticBag) {
    compile_with_cache_bag_inner(
        files,
        target,
        snapshot_id,
        require_entry,
        facts,
        cache,
        body_cache,
        true,
        mode,
        limits,
        false,
    )
}

/// P3.2d: compiles one self-contained package as a program without the
/// workspace-entry requirement, so library packages (not named `main`)
/// produce a ProgramIrV2 like entry packages do.
#[allow(clippy::too_many_arguments)]
pub fn compile_unit_package_bag(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    facts: Option<&mut AnalysisFacts>,
    cache: Option<&mut dyn LexCache>,
    body_cache: Option<&mut dyn BodyCacheV2>,
    mode: GoStandardMode,
    limits: DiagnosticLimits,
) -> (Option<ProgramIrV2>, DiagnosticBag) {
    compile_with_cache_bag_inner(
        files,
        target,
        snapshot_id,
        false,
        facts,
        cache,
        body_cache,
        true,
        mode,
        limits,
        true,
    )
}

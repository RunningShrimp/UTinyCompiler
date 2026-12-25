use super::*;

pub fn compile_single_tu_module_bag(
    module_id: &str,
    source: &str,
    target: &str,
    snapshot_id: &str,
    limits: DiagnosticLimits,
) -> (Option<ModuleIrV2>, DiagnosticBag) {
    compile_tu_module_with_facts_bag(
        module_id,
        &[(module_id.to_owned(), source.to_owned())],
        target,
        snapshot_id,
        None,
        limits,
        false,
    )
}

pub fn compile_tu_module_with_facts_bag(
    module_id: &str,
    units: &[(String, String)],
    target: &str,
    snapshot_id: &str,
    facts: Option<&mut AnalysisFacts>,
    limits: DiagnosticLimits,
    stdlib: bool,
) -> (Option<ModuleIrV2>, DiagnosticBag) {
    compile_tu_module_with_mode_bag(
        module_id,
        units,
        target,
        snapshot_id,
        facts,
        limits,
        CStandardMode::C11,
        C11_V3_PROFILE,
        stdlib,
        &BTreeMap::new(),
    )
}

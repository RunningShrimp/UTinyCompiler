use std::collections::BTreeMap;

use serde_json::Value;
use utiny_core::source::Snapshot;

pub use utiny_core::diagnostic::{
    Applicability, DEFAULT_MAX_DIAGNOSTICS, DEFAULT_MAX_RECOVERY_STEPS, Diagnostic,
    DiagnosticFingerprint, DiagnosticLimits, DiagnosticLocation, DiagnosticSuggestion, LineIndex,
    MAX_DIAGNOSTICS_CAP, PureDiagnosticJson, PureJsonExpansion, PureJsonSpan, RelatedSpan,
    SourceSpan, SuggestionBuilder, TruncationMeta, find_similar_name, levenshtein_distance,
    stage_order,
};
pub use utiny_core::diagnostic_bag::{DiagnosticBag, FinalizedDiagnostics};
pub use utiny_core::diagnostic_explain::{ExplainExample, ExplainRegistry, ExplainRule};

mod abi;
mod abi_planned;
mod aliases;
mod api;
mod artifact;
mod c0;
mod c11;
mod constraints;
mod driver_cli;
mod enrich;
mod examples;
mod expl;
mod go0;
mod go1;
mod imports;
mod ir_primitives;
mod ir_verify;
mod linker;
mod miri;
mod preprocessor;
mod project;
mod project_limits;
mod spi;
mod std_alignment;
mod strict_checks;
mod support;
mod type_entries_1;
mod type_entries_2;
mod ub;
mod vm;

pub use api::{
    build_explain_registry, enrich_diagnostic, enrich_diagnostics, enrich_diagnostics_for_profile,
    lookup_explain_rule,
};

/// Builds the explain registry shared by every core profile.
pub fn core_explain_registry() -> ExplainRegistry {
    let mut reg = ExplainRegistry::new();
    abi::add_abi_rules(&mut reg);
    abi_planned::add_abi_planned_rules(&mut reg);
    artifact::add_artifact_rules(&mut reg);
    c0::add_c0_rules(&mut reg);
    c11::add_c11_rules(&mut reg);
    go0::add_go0_rules(&mut reg);
    go1::add_go1_rules(&mut reg);
    driver_cli::add_driver_cli_rules(&mut reg);
    imports::add_import_rules(&mut reg);
    preprocessor::add_preprocessor_rules(&mut reg);
    std_alignment::add_std_alignment_rules(&mut reg);
    ir_primitives::add_ir_primitive_rules(&mut reg);
    linker::add_linker_rules(&mut reg);
    project_limits::add_project_limits_rules(&mut reg);
    spi::add_spi_rules(&mut reg);
    project::add_project_rules(&mut reg);
    ir_verify::add_ir_verify_rules(&mut reg);
    type_entries_1::add_type_rules_1(&mut reg);
    type_entries_2::add_type_rules_2(&mut reg);
    vm::add_vm_rules(&mut reg);
    miri::add_miri_rules(&mut reg);
    expl::add_expl_rules(&mut reg);
    ub::add_ub_rules(&mut reg);
    examples::add_worked_examples(&mut reg);
    strict_checks::add_strict_check_rules(&mut reg);
    constraints::add_constraint_rules(&mut reg);
    aliases::add_legacy_aliases(&mut reg);
    reg
}

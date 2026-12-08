use super::support::*;
use super::*;

// 13. bounded concurrency exploration (P5.1b, ADR-018 Phase 5)
pub(super) fn add_expl_rules(reg: &mut ExplainRegistry) {
    register_uniform_family(
        reg,
        RuleMeta {
            category: "project_config",
            stage: "project_input",
            profiles: ALL_PROFILES,
            action_kind: "inspect",
            action_target: "artifact",
        },
        &[(
            "E-EXPL-UNSUPPORTED",
            "explore-concurrency requires an IR v2 artifact",
            "IR v1 artifacts cannot attribute blocked goroutines to source spans; rebuild the project with an IR v2 language profile before using explore-concurrency",
        )],
    );
}

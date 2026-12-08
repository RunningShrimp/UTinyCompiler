use super::support::*;
use super::*;

// 12. miri-mode UB oracle (P5.1a, ADR-018 Phase 5)
pub(super) fn add_miri_rules(reg: &mut ExplainRegistry) {
    register_uniform_family(
        reg,
        RuleMeta {
            category: "runtime_fault",
            stage: "runtime",
            profiles: ALL_PROFILES,
            action_kind: "inspect",
            action_target: "runtime",
        },
        &[(
            "E-MIRI-UB",
            "program exhibited undefined behavior under miri mode",
            "miri mode classifies checked-arithmetic and managed-pointer traps as undefined behavior; the underlying E-VM-* trap code and span are preserved in the diagnostic notes",
        )],
    );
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
            "E-MIRI-UNSUPPORTED",
            "miri mode requires an IR v2 artifact",
            "IR v1 artifacts cannot attribute runtime traps to instruction spans; rebuild the project with an IR v2 language profile before using miri mode",
        )],
    );
}

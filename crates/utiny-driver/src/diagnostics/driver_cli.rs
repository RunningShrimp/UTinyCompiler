use super::support::*;
use super::*;

// 6. Driver / CLI / dependency and diagnostic surfaces
pub(super) fn add_driver_cli_rules(reg: &mut ExplainRegistry) {
    register_general(
        reg,
        &[
            (
                "E-CLI-USAGE",
                "project_config",
                "project_input",
                "malformed or invalid CLI arguments",
                "CLI invocations must supply valid subcommands, required flags, and well-formed values",
                ALL_PROFILES,
                "inspect",
                "cli_usage",
            ),
            (
                "E-DEP-CYCLE",
                "user_source",
                "import",
                "cyclic module or package dependency detected",
                "import and module dependency graphs must be acyclic",
                ALL_PROFILES,
                "inspect",
                "cycles",
            ),
            (
                "E-DIAGNOSTIC-UNKNOWN",
                "project_config",
                "project_input",
                "requested explanation ID is not registered",
                "utiny --explain requires a registered diagnostic code, constraint ID, or rule ID",
                ALL_PROFILES,
                "inspect",
                "diagnostic_code",
            ),
        ],
    );
}

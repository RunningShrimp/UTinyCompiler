use super::support::*;
use super::*;

// 6. Input, manifest, target and limits
pub(super) fn add_project_limits_rules(reg: &mut ExplainRegistry) {
    // Input / Manifest / Target / Limits

    register_general(
        reg,
        &[
            (
                "E-INPUT-UNSTABLE",
                "project_config",
                "project_input",
                "source file mutated during snapshot capture",
                "source inputs must remain stable during deterministic snapshot capture",
                ALL_PROFILES,
                "check",
                "new_snapshot",
            ),
            (
                "E-INPUT-UTF8",
                "project_config",
                "project_input",
                "source file contains invalid UTF-8 bytes",
                "all source and header files must be encoded as valid UTF-8",
                ALL_PROFILES,
                "inspect",
                "encoding",
            ),
            (
                "E-LOCAL-SLOT-LIMIT",
                "compiler_limitation",
                "lower",
                "function exceeds target 1024 local-slot limit",
                "each compiled function may use at most 1024 local slots including compiler temporaries",
                ALL_PROFILES,
                "capabilities",
                "limits",
            ),
            (
                "E-MANIFEST-DECODE",
                "project_config",
                "project_input",
                "project manifest JSON failed to parse",
                "project manifests must be valid JSON conforming to the UTiny manifest schema",
                ALL_PROFILES,
                "project.inspect",
                "manifest",
            ),
            (
                "E-MANIFEST-ENCODE",
                "internal_error",
                "project_input",
                "project manifest encoding failed",
                "manifest metadata must serialize deterministically",
                ALL_PROFILES,
                "project.inspect",
                "manifest",
            ),
            (
                "E-MANIFEST-READ",
                "project_config",
                "project_input",
                "project manifest file could not be read",
                "the path passed to --manifest must point to an existing readable file",
                ALL_PROFILES,
                "inspect",
                "manifest_path",
            ),
            (
                "E-TARGET-PROFILE-MISMATCH",
                "project_config",
                "project_input",
                "target incompatible with language profile",
                "0.1 profiles require `utiny-vm32-v1`; 0.2/0.3/SPI v2 profiles require `utiny-vm64-v2`",
                ALL_PROFILES,
                "capabilities",
                "targets",
            ),
            (
                "E-TARGET-UNSUPPORTED",
                "project_config",
                "project_input",
                "unsupported compilation target",
                "target must be one of the supported deterministic VM targets (`utiny-vm32-v1`, `utiny-vm64-v2`)",
                ALL_PROFILES,
                "capabilities",
                "targets",
            ),
            (
                "E-UNSUPPORTED-FEATURE",
                "unsupported_feature",
                "parse",
                "construct is outside the active language profile",
                "use a language profile that supports the construct or rewrite using constructs inside the active profile",
                ALL_PROFILES,
                "capabilities",
                "language_profile",
            ),
        ],
    );
}

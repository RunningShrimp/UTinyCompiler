use super::support::*;
use super::*;

// 6. Imports (0.3)
pub(super) fn add_import_rules(reg: &mut ExplainRegistry) {
    // Imports (0.3)

    register_general(
        reg,
        &[
            (
                "E-IMPORT-EXTERNAL-UNSUPPORTED",
                "unsupported_feature",
                "import",
                "external or host-OS package import is unsupported",
                "only workspace-local packages and deterministic virtual stdlib packages may be imported",
                GO1_V3_PROFILES,
                "capabilities",
                "stdlib.virtual_go1",
            ),
            (
                "E-IMPORT-STDLIB-UNSUPPORTED",
                "unsupported_feature",
                "import",
                "Go standard-library package is not implemented in the deterministic VM",
                "restructure the program around the deterministic virtual stdlib packages, or vendor the needed logic locally",
                GO1_V3_PROFILES,
                "capabilities",
                "stdlib.virtual_go1",
            ),
            (
                "E-IMPORT-NOT-FOUND",
                "user_source",
                "import",
                "imported package not found",
                "every import path must resolve to a discovered workspace package or supported virtual stdlib package",
                GO1_V3_PROFILES,
                "query_graph",
                "imports",
            ),
            (
                "E-IMPORT-UNEXPORTED",
                "user_source",
                "type_check",
                "reference to unexported identifier in another Go package",
                "only identifiers starting with an uppercase letter are exported across Go package boundaries",
                GO1_V3_PROFILES,
                "inspect",
                "suggestion",
            ),
        ],
    );
}

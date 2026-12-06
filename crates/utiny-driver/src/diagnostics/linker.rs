use super::support::*;
use super::*;

// 6. Modules and linker
pub(super) fn add_linker_rules(reg: &mut ExplainRegistry) {
    // Modules & Linker (0.3)

    register_general(
        reg,
        &[
            (
                "E-MOD-DECODE",
                "artifact_invalid",
                "link",
                "failed to decode `.utmod` / `.utlib` artifact",
                "module and library archives must be valid JSON conforming to the utiny.mod.v1 / utiny.lib.v1 schema",
                ALL_PROFILES,
                "build",
                "module",
            ),
            (
                "E-MOD-DIGEST",
                "artifact_invalid",
                "link",
                "module artifact digest mismatch",
                "each `.utmod` / `.utlib` digest must match the canonical SHA-256 of its contents",
                ALL_PROFILES,
                "build",
                "module",
            ),
            (
                "E-MOD-FORMAT",
                "artifact_invalid",
                "link",
                "unsupported `.utmod` or `.utlib` format version",
                "module artifacts must declare a supported format identifier",
                ALL_PROFILES,
                "build",
                "module",
            ),
            (
                "E-LINK-DUPLICATE-SYMBOL",
                "user_source",
                "link",
                "duplicate exported symbol across linked modules",
                "external symbols must have at most one strong definition across all linked modules",
                ALL_PROFILES,
                "query_graph",
                "symbols",
            ),
            (
                "E-LINK-ENTRY",
                "user_source",
                "link",
                "missing or invalid entry point during linking",
                "linked executables must export the required entry symbol (`main`) with a valid signature",
                ALL_PROFILES,
                "inspect",
                "entry",
            ),
            (
                "E-LINK-SIGNATURE-MISMATCH",
                "user_source",
                "link",
                "imported symbol signature mismatches export",
                "an imported function or global must match the canonical type signature of its exporting module",
                ALL_PROFILES,
                "inspect",
                "declaration",
            ),
            (
                "E-LINK-UNRESOLVED-SYMBOL",
                "user_source",
                "link",
                "imported external symbol has no definition",
                "every imported external symbol must be satisfied by a workspace module or virtual stdlib archive",
                ALL_PROFILES,
                "query_graph",
                "modules",
            ),
        ],
    );
}

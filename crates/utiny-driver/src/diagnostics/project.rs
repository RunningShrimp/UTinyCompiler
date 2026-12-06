use super::support::*;
use super::*;

// 7. Project configuration family
pub(super) fn add_project_rules(reg: &mut ExplainRegistry) {
    register_uniform_family(
        reg,
        RuleMeta {
            category: "project_config",
            stage: "project_input",
            profiles: ALL_PROFILES,
            action_kind: "project.inspect",
            action_target: "manifest",
        },
        &[
            (
                "E-PROJECT-DISCOVERY",
                "automatic workspace discovery failed",
                "auto-discovery requires a valid `go.mod`, `compile_commands.json`, or discoverable source layout",
            ),
            (
                "E-PROJECT-DUPLICATE-FILE",
                "duplicate logical file listed in manifest",
                "each logical source path may appear at most once in a project manifest",
            ),
            (
                "E-PROJECT-DUPLICATE-PHYSICAL-FILE",
                "two manifest entries resolve to the same physical file",
                "manifest entries must not alias the same canonical file via symlinks or relative paths",
            ),
            (
                "E-PROJECT-EMPTY-MANIFEST",
                "project manifest declares no source files",
                "a manifest must list at least one source file or module",
            ),
            (
                "E-PROJECT-FILE-REALPATH",
                "failed to canonicalize listed source file path",
                "every listed source file must have a resolvable canonical path under the project root",
            ),
            (
                "E-PROJECT-INVALID-PATH",
                "invalid relative path in project manifest",
                "manifest file paths must be clean relative paths without absolute prefixes or `..` traversal",
            ),
            (
                "E-PROJECT-MANIFEST",
                "invalid workspace manifest configuration",
                "workspace manifest fields (`modules`, `include_dirs`, `defines`, `stdlib`) must be well-formed for the profile",
            ),
            (
                "E-PROJECT-MISSING-FILE",
                "source file listed in manifest does not exist",
                "every file listed in the manifest must exist on disk at capture time",
            ),
            (
                "E-PROJECT-MODULE-DUP",
                "duplicate module ID declared in workspace manifest",
                "each module in a workspace manifest must have a unique `module_id`",
            ),
            (
                "E-PROJECT-NONREGULAR-FILE",
                "manifest entry is a directory or non-regular file",
                "only regular files may be captured as project inputs",
            ),
            (
                "E-PROJECT-PATH-ESCAPE",
                "source file resolves outside project root",
                "all project source and header files must reside within the canonical project root",
            ),
            (
                "E-PROJECT-READ-FILE",
                "failed to read listed source file bytes",
                "all listed source files must be readable during snapshot capture",
            ),
            (
                "E-PROJECT-ROOT",
                "project root directory does not exist",
                "the project root directory must exist and be accessible",
            ),
            (
                "E-PROJECT-UNKNOWN-PROFILE",
                "unrecognized language_profile in manifest or query",
                "language_profile must match a built-in or SPI-registered profile ID",
            ),
        ],
    );
}

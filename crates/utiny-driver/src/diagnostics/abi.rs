use super::support::*;
use super::*;

// utiny.abi.v1 native boundary rules (SPEC-ABI-001, Phase 3).
pub(super) fn add_abi_rules(registry: &mut ExplainRegistry) {
    register_general(
        registry,
        &[
            (
                "E-ABI-SYMBOL-INVALID",
                "user_source",
                "link",
                "external symbol is not a valid C identifier",
                "native extern symbols must match [A-Za-z_][A-Za-z0-9_]{0,254}; versioned linker names such as foo@GLIBC_2.2.5 need an explicit alias (ABI-SYM-01)",
                ALL_PROFILES,
                "inspect",
                "native-extern",
            ),
            (
                "E-ABI-HANDLE-ESCAPE",
                "user_source",
                "link",
                "utiny runtime handle crosses the native ABI boundary",
                "Map, Chan, Interface, DynValue, Rc/RefCell and closures never cross the native boundary; pass a pointer to a C-compatible representation. String and Slice are ABI-stable values (SPEC-ABI-001 4.2), but a slice by value still needs the SLICE-02 shim (ABI-BOUND-10)",
                ALL_PROFILES,
                "inspect",
                "native-extern",
            ),
            (
                "E-ABI-TYPE-UNSUPPORTED",
                "user_source",
                "link",
                "type cannot cross the native ABI boundary",
                "tagged enums and slices must be passed by pointer, and an extern function returns at most one value (ABI-LAYOUT-07, SLICE-02, ABI-CC-06)",
                ALL_PROFILES,
                "inspect",
                "native-extern",
            ),
            (
                "E-ABI-TARGET-UNSUPPORTED",
                "project_config",
                "codegen",
                "target triple is not part of the utiny.abi.v1 contract",
                "supported native targets are aarch64-apple-darwin and x86_64-unknown-linux-gnu; the identity table is the single source of truth (ABI-IDENT-06)",
                ALL_PROFILES,
                "inspect",
                "native-extern",
            ),
            (
                "E-ABI-CC-UNSUPPORTED",
                "project_config",
                "codegen",
                "calling-convention form is not representable in the generated header",
                "the header spells scalars, String, pointers and function pointers; a by-value aggregate needs a generated struct definition, and codegen refuses floating-point register classes (HFA/SSE) and over-aligned shapes at the boundary — pass a pointer to it (ABI-CC-03/05, ABI-LAYOUT-05)",
                ALL_PROFILES,
                "inspect",
                "native-extern",
            ),
            (
                "E-ABI-MANIFEST-UNSUPPORTED",
                "project_config",
                "codegen",
                "language profile has no per-module export list for the ABI manifest",
                "utiny abi dump renders verified modules; whole-project profiles such as c11/0.2 compile one unit and cannot name the public exports, so use a modular v2 profile (c11/0.3, c23/0.4, minilang/0.1)",
                ALL_PROFILES,
                "inspect",
                "native-extern",
            ),
            (
                "E-ABI-HEADER-UNSUPPORTED",
                "project_config",
                "codegen",
                "language profile has no per-module export list for utiny_abi.h",
                "utiny abi header renders verified modules; whole-project profiles such as c11/0.2 compile one unit and cannot name the public exports, so use a modular v2 profile (c11/0.3, c23/0.4, minilang/0.1)",
                ALL_PROFILES,
                "inspect",
                "native-extern",
            ),
        ],
    );
}

use super::support::*;
use super::*;

// utiny.abi.v1 codes reserved by the SPEC-ABI-001 §9 table that are not yet
// emitted by an implemented checker stage: their rules document the planned
// contract so --explain covers the whole §9 table (TEST-ABI-EXPLAIN) before
// the emitters land. Warning codes are emitted once their checkers exist;
// severity follows the W- prefix (--deny-warnings escalates them).
pub(super) fn add_abi_planned_rules(registry: &mut ExplainRegistry) {
    register_general(
        registry,
        &[
            (
                "E-ABI-NOMINAL-MISMATCH",
                "user_source",
                "check",
                "cross-language nominal type is not anchored in the shared type block",
                "a struct or enum that both sides reference by name is only compatible when the v2 manifest declares it once and both modules reuse that shared declaration; declare the shared shape in the workspace manifest and import it instead of re-declaring it per module (SPEC-ABI-001 4.1, ABI-NOM-01)",
                ALL_PROFILES,
                "inspect",
                "native-extern",
            ),
            (
                "E-ABI-CC-MISMATCH",
                "user_source",
                "link",
                "import and export carry different calling-convention attribute sets",
                "the same parameter or result must agree on signext/zeroext/sret/byval on both sides of the boundary; rebuild the counterpart from the same utiny target so both signatures stamp identical attributes (SPEC-ABI-001 5.4, ABI-CC-02)",
                ALL_PROFILES,
                "inspect",
                "native-extern",
            ),
            (
                "E-ABI-CC-ATTRIBUTE-MISSING",
                "user_source",
                "codegen",
                "emitted native signature lacks a required utiny.abi.v1 attribute",
                "integers narrower than 32 bits carry signext/zeroext and large aggregates carry sret/byval with their alignment; regenerate the module so the llvm-ir backend stamps the attributes instead of hand-editing the emitted .ll (SPEC-ABI-001 5.4, ABI-CC-02/03)",
                ALL_PROFILES,
                "inspect",
                "native-extern",
            ),
            (
                "E-ABI-ENTRY-MISMATCH",
                "user_source",
                "check",
                "entry signature disagrees with the profile EntrySignaturePolicy",
                "main must match the profile's required parameter and result types; rename the entry and adjust its signature to the policy instead of coercing types at the call site (SPEC-ABI-001 4.3)",
                ALL_PROFILES,
                "inspect",
                "native-extern",
            ),
            (
                "E-ABI-SYMBOL-IMPLICIT",
                "user_source",
                "check",
                "export relies on an implicit C name",
                "utiny.abi.v1 v1 keeps the frontend spelling of public exports, so every exported symbol must already satisfy the 6.1 C grammar; rename the symbol or add an explicit export name instead of relying on mangling (SPEC-ABI-001 6.1/6.3, ABI-SYM-05, DECISION-3 strict mode)",
                ALL_PROFILES,
                "inspect",
                "native-extern",
            ),
            (
                "E-ABI-UNWIND-UNSUPPORTED",
                "user_source",
                "check",
                "exception, panic, or longjmp statically crosses the ABI boundary",
                "unwinding cannot leave a utiny module; catch or convert the failure into an error-code result inside an export wrapper before it reaches the foreign call (SPEC-ABI-001 7.6, ABI-CC-08)",
                ALL_PROFILES,
                "inspect",
                "native-extern",
            ),
            (
                "E-ABI-SLICE-CAP",
                "user_source",
                "check",
                "slice with cap != len crosses a non-Go boundary",
                "the C-side struct only carries ptr and len, so a larger cap cannot be represented; pass full-length slices or copy into a slice whose cap equals len before the call (SPEC-ABI-001 7.2, SLICE-02)",
                ALL_PROFILES,
                "inspect",
                "native-extern",
            ),
            (
                "W-ABI-UNSTABLE-LAYOUT",
                "user_source",
                "check",
                "non-POD or repr(Rust)-style aggregate participates in the boundary",
                "its layout is not pinned by the ABI contract and may change between profiles; pin the layout with a fully specified aggregate or pass it by pointer to keep the binary surface stable (SPEC-ABI-001 4.1, LAYOUT-04)",
                ALL_PROFILES,
                "inspect",
                "native-extern",
            ),
            (
                "W-ABI-IMPLICIT-CONVERSION",
                "user_source",
                "check",
                "C string and utiny String adapt implicitly at the boundary",
                "the implicit adapter is lossy about ownership and length; call the explicit utiny_string conversion helpers so the pointer and length travel together (SPEC-ABI-001 7.2, STR-01)",
                ALL_PROFILES,
                "inspect",
                "native-extern",
            ),
            (
                "W-ABI-DEPRECATED",
                "user_source",
                "check",
                "transitional ABI form inside its deprecation window is used",
                "the form still links today but is scheduled for removal; migrate to the replacement form named in the ABI changelog before the window closes (SPEC-ABI-001 16)",
                ALL_PROFILES,
                "inspect",
                "native-extern",
            ),
        ],
    );
}

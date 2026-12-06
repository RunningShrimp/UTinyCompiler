use super::support::*;
use super::*;

// 6. Standard alignment (C / C++ / Go)
pub(super) fn add_std_alignment_rules(reg: &mut ExplainRegistry) {
    // ISO C11/C23 & Go 1.22–1.27 Standard Alignment (SPEC-STD-001)

    register_general(
        reg,
        &[
            (
                "E-C11-STATIC-ASSERT",
                "user_source",
                "type_check",
                "compile-time static assertion failed",
                "`_Static_assert` / C23 `static_assert` constant condition evaluated to 0",
                C11_V3_PROFILES,
                "edit",
                "static_assert",
            ),
            (
                "E-C11-GENERIC-NO-MATCH",
                "user_source",
                "type_check",
                "no matching association in `_Generic` selection",
                "`_Generic` controlling expression type must match a unique association type or provide a `default:` association",
                C11_V3_PROFILES,
                "edit",
                "generic",
            ),
            (
                "E-C23-CONSTEXPR",
                "user_source",
                "type_check",
                "invalid C23 `constexpr` object declaration or mutation",
                "C23 `constexpr` objects require compile-time constant initializers and cannot be mutated",
                C23_PROFILES,
                "edit",
                "constexpr",
            ),
            (
                "E-C23-BITINT",
                "user_source",
                "type_check",
                "invalid C23 `_BitInt(N)` bit width",
                "signed `_BitInt(N)` requires 2 <= N <= 64 and `unsigned _BitInt(N)` requires 1 <= N <= 64",
                C23_PROFILES,
                "edit",
                "bitint",
            ),
            (
                "W-C23-NODISCARD",
                "user_source",
                "type_check",
                "ignoring return value of function declared `[[nodiscard]]`",
                "assign or explicitly cast `(void)` the result of a `[[nodiscard]]` call",
                C23_PROFILES,
                "edit",
                "call",
            ),
            (
                "W-C23-DEPRECATED",
                "user_source",
                "type_check",
                "use of symbol marked `[[deprecated]]`",
                "migrate away from deprecated functions or symbols",
                C23_PROFILES,
                "edit",
                "call",
            ),
            (
                "E-TYPE-GENERIC-METHOD-IFACE",
                "user_source",
                "type_check",
                "generic methods are prohibited on interfaces per Go 1.27 specification",
                "interface methods cannot declare type parameters and generic methods cannot satisfy interface methods",
                GO127_PROFILES,
                "edit",
                "method",
            ),
            (
                "E-TYPE-STRUCT-LIT-KEY",
                "user_source",
                "type_check",
                "invalid or ambiguous struct literal field key",
                "struct literal keys must resolve unambiguously to a direct or promoted struct field without duplicate initialization",
                GO1_V3_PROFILES,
                "edit",
                "struct_literal",
            ),
            (
                "E-VM-PANIC",
                "runtime_fault",
                "execute",
                "unrecovered Go panic during deterministic execution",
                "a `panic(...)` call unwound the call stack without being caught by `recover()` inside a deferred function",
                GO1_V3_PROFILES,
                "inspect",
                "panic",
            ),
        ],
    );
}

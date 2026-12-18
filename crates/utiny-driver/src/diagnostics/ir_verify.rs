use super::support::*;
use super::*;

// 8. IR v1 & v2 verifier family
pub(super) fn add_ir_verify_rules(reg: &mut ExplainRegistry) {
    register_uniform_family(
        reg,
        RuleMeta {
            category: "ir_invalid",
            stage: "ir_verify",
            profiles: ALL_PROFILES,
            action_kind: "inspect",
            action_target: "ir",
        },
        &[
            (
                "E-IR-AGGREGATE-SIZE",
                "by-value aggregate exceeds the 16 MiB (16777216-byte) limit",
                "by-value structs, unions, and fixed arrays in IR v2 must not exceed 16777216 bytes (16 MiB)",
            ),
            (
                "E-IR-ASM-GOTO",
                "asm goto terminator is not paired with its asm instruction",
                "an `AsmGoto` terminator must directly follow an `AsmAt` instruction in the same block and carry exactly one unique target per source label",
            ),
            (
                "E-IR-BITFIELD",
                "invalid bitfield layout metadata in IR v2",
                "IR bitfield widths and offsets must fit inside their backing integer storage unit",
            ),
            (
                "E-IR-CALL",
                "IR call references unknown function or mismatched signature",
                "every IR call instruction must target a defined function with matching parameter and return types",
            ),
            (
                "E-IR-CAST",
                "illegal IR v2 cast or conversion instruction",
                "IR cast operands and destination types must form a valid verified conversion pair",
            ),
            (
                "E-IR-CHAN-DIR",
                "channel operation violates IR channel direction",
                "IR channel operations must respect send-only, receive-only, or bidirectional channel types",
            ),
            (
                "E-IR-ASM-UNIT",
                "preprocess-only assembly program has an invalid shape",
                "an asm-cpp/0.1 program must carry no functions and at least one preprocessed assembly unit (the mid end never participates)",
            ),
            (
                "E-IR-DIGEST",
                "IR module or type-table digest mismatch",
                "verified IR digests must equal the SHA-256 of their canonical representation",
            ),
            (
                "E-IR-ENTRY",
                "IR entry function name is missing or not found",
                "an executable IR program must designate an existing entry function",
            ),
            (
                "E-IR-ENTRY-BLOCK",
                "IR function is missing its entry basic block",
                "every IR function must contain a valid entry block",
            ),
            (
                "E-IR-FIELD",
                "IR aggregate field index out of bounds or invalid",
                "field load/store instructions must reference a valid field index in the target struct or union type",
            ),
            (
                "E-IR-FLEX-ARRAY",
                "invalid flexible array member in IR v2 struct",
                "a flexible array member must be the final field of a struct with at least one prior named field",
            ),
            (
                "E-IR-FUNCTIONS",
                "duplicate or empty function table in IR program",
                "IR function names must be unique and non-empty",
            ),
            (
                "E-IR-ITABLE",
                "invalid interface dispatch table entry in IR v2",
                "all interface itable method slots must reference valid defined functions with compatible signatures",
            ),
            (
                "E-IR-JUMP",
                "IR jump targets an invalid basic block",
                "all branch and jump targets must refer to valid basic block indices in the same function",
            ),
            (
                "E-IR-LOCAL",
                "IR instruction references out-of-bounds local slot",
                "local slot indices must lie within the declared local table of the function",
            ),
            (
                "E-IR-MAP-KEY",
                "IR v2 map key type is not comparable",
                "map key types in IR v2 must satisfy deterministic comparability constraints",
            ),
            (
                "E-IR-NO-ENTRY",
                "IR program defines no entry point",
                "executable IR programs must specify a non-empty entry function",
            ),
            (
                "E-IR-OVERFLOW",
                "IR overflow policy violates profile rules",
                "checked vs wrapping arithmetic opcodes must match the language profile's overflow contract",
            ),
            (
                "E-IR-PARAMETERS",
                "IR function parameter count exceeds local slots",
                "a function's parameter slots must form a valid prefix of its local table",
            ),
            (
                "E-IR-PROFILE",
                "IR language profile unsupported or mismatched",
                "IR verification requires a registered profile compatible with the IR version",
            ),
            (
                "E-IR-PTR-ARITH",
                "invalid pointer arithmetic instruction in IR v2",
                "pointer arithmetic requires a typed pointer operand to a sized element type",
            ),
            (
                "E-IR-SHAPE",
                "IR operand stack height or block join mismatch",
                "every basic block join point and terminator must maintain a consistent verified stack shape",
            ),
            (
                "E-IR-SOURCE-SPAN",
                "fault-capable IR instruction has invalid source span",
                "trapping IR instructions must attach well-formed source spans (`start <= end`, non-empty file)",
            ),
            (
                "E-IR-TARGET",
                "IR target identifier is unsupported",
                "IR v1 targets `utiny-vm32-v1` and IR v2 targets `utiny-vm64-v2`",
            ),
            (
                "E-IR-TYPE",
                "IR instruction operand type mismatch",
                "every IR instruction must receive stack operands matching its exact expected types",
            ),
            (
                "E-IR-TYPE-CYCLE",
                "illegal by-value recursive type cycle in IR v2",
                "recursive types must pass through an indirection (pointer, slice, map, chan, func, or interface)",
            ),
            (
                "E-IR-TYPE-DEPTH",
                "type nesting depth exceeds maximum limit (64)",
                "composite type nesting in IR v2 must not exceed 64 levels",
            ),
            (
                "E-IR-TYPE-ID",
                "IR references an out-of-bounds TypeId",
                "all TypeId handles must refer to valid entries in the program or module TypeTable",
            ),
            (
                "E-IR-UNINITIALIZED",
                "IR loads a local slot that is not definitely initialized",
                "profiles requiring definite initialization must write every local slot before reading it",
            ),
            (
                "E-LIFT-CALL",
                "IR v1 call cannot be lifted to IR v2",
                "every lifted call must reference a defined v1 function whose parameter and result types match the v2 signature",
            ),
            (
                "E-LIFT-COMPARE",
                "IR v1 comparison cannot be lifted to IR v2",
                "ordering comparisons in v2 only accept i32 operands; compare wider or pointer values with Eq/Ne or cast first",
            ),
            (
                "E-LIFT-LOCAL",
                "IR v1 local slot cannot be lifted to IR v2",
                "lifted locals must be declared once, use a v2-representable type, and lie within the 65535-slot limit",
            ),
            (
                "E-LIFT-PARAM",
                "IR v1 parameter list cannot be lifted to IR v2",
                "lifted parameters need a v2-representable type and must fit in the v2 local slot limit",
            ),
            (
                "E-LIFT-STACK",
                "IR v1 operand stack does not match its declared types",
                "each lifted instruction must pop exactly the operands the v1 semantics require, with matching types",
            ),
            (
                "E-LIFT-TARGET",
                "IR v1 target cannot be lifted to IR v2",
                "only `utiny-vm32-v1` programs can be lifted to `utiny-vm64-v2`",
            ),
        ],
    );

    // TEST-EXPLAIN-AUTHORITATIVE-EXAMPLES: E-IR-ENTRY-SIGNATURE carries an authoritative
    // example instead of the generic verifier placeholder. Protocol experiment
    // (2026-12-10): both independent-Doer groups hit this rule as a second-order trap
    // (fixing the first error exposed `main must have no return values`), so the
    // example names the actual per-profile entry policy.
    reg.register(ExplainRule {
        explain_id: "E-IR-ENTRY-SIGNATURE".to_owned(),
        code: "E-IR-ENTRY-SIGNATURE".to_owned(),
        category: "ir_invalid".to_owned(),
        stage: "ir_verify".to_owned(),
        summary: "IR entry function signature violates profile entry policy".to_owned(),
        rule: "the entry function signature must satisfy the profile's EntrySignaturePolicy; Go- and Rust-style profiles require `main` to have no parameters and no return values, so a failing exit status must be reported by other means".to_owned(),
        applicable_profiles: ALL_PROFILES.iter().map(|p| (*p).to_owned()).collect(),
        examples: vec![ExplainExample {
            bad: "package main\n\nfunc main() int {\n\treturn 1\n}".to_owned(),
            good: "package main\n\nimport \"os\"\n\nfunc main() {\n\tif failed() {\n\t\tos.Exit(1)\n\t}\n}".to_owned(),
            note: Some("rust2024/0.1 follows the same rule: `fn main()` takes no parameters and returns no value; use `std::process::exit` for a failing status".to_owned()),
        }],
    });

    reg.register(ExplainRule {
        explain_id: "E-IR-UNREACHABLE".to_owned(),
        code: "E-IR-UNREACHABLE".to_owned(),
        category: "ir_invalid".to_owned(),
        stage: "ir_verify".to_owned(),
        summary: "an IR block cannot be reached from the function entry block".to_owned(),
        rule: "every block must be reachable from the entry block through Jump or Branch terminators; delete the dead block or wire it into the control flow".to_owned(),
        applicable_profiles: ALL_PROFILES.iter().map(|p| (*p).to_owned()).collect(),
        examples: vec![ExplainExample {
            bad: "block 0: [..], Jump { target: 2 }\nblock 1: [..], Return { count: 1 }  // no edge into block 1\nblock 2: [..], Return { count: 1 }".to_owned(),
            good: "block 0: [..], Branch { if_true: 1, if_false: 2 }\nblock 1: [..], Return { count: 1 }\nblock 2: [..], Return { count: 1 }".to_owned(),
            note: Some("reachability is computed from the function's entry block over TerminatorV2 edges; the entry block itself is always reachable".to_owned()),
        }],
    });
}

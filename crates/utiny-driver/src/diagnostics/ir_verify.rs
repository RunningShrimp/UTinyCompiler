use super::support::*;
use super::*;

// 8. IR v2 verifier family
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
                "IR v2 targets `native`",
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
                "E-SSA-ASM",
                "invalid inline assembly template in SSA IR v3",
                "InlineAsm and CallBr instructions require a non-empty template string",
            ),
            (
                "E-SSA-ASM-TYPE",
                "inline assembly operand count or type mismatch in SSA IR v3",
                "InlineAsmPayload.args and arg_types must have equal length and matching SSA value types",
            ),
            (
                "E-SSA-BLOCK-OOB",
                "SSA IR v3 block reference out of bounds",
                "every BlockId in entry, terminators, CallBr indirect targets, and Phi edges must exist in func.blocks",
            ),
            (
                "E-SSA-CALL",
                "invalid SSA IR v3 call target, symbol, or signature",
                "Call, CallIndirect, and ConstAddr must reference valid symbols with matching argument and return types",
            ),
            (
                "E-SSA-DOMINANCE",
                "SSA value does not dominate its use site",
                "every SSA register definition must strictly dominate all instruction/terminator uses and dominate predecessor ends for Phi edges",
            ),
            (
                "E-SSA-FUNC",
                "malformed SSA IR v3 function or duplicate value definition",
                "function definitions must have unique external names, valid entry/signature types, and single-assignment ValueDef records",
            ),
            (
                "E-SSA-GEP",
                "invalid SSA IR v3 GEP base or index",
                "Gep requires a Ptr base/result, sized base_ty, integer Elem indices, and in-bounds struct Field indices",
            ),
            (
                "E-SSA-GLOBAL",
                "malformed SSA IR v3 global variable or initializer",
                "globals require unique external names, sized non-void types, and matching static initializers with valid symbol references",
            ),
            (
                "E-SSA-LINK-DUP",
                "duplicate external symbol during SSA IR v3 linking",
                "two modules cannot both define an External symbol with the same name; use Internal or Weak linkage where appropriate",
            ),
            (
                "E-SSA-LINK-EMPTY",
                "cannot link an empty set of SSA IR v3 modules",
                "link_ssa_modules requires at least one verified SsaModule input",
            ),
            (
                "E-SSA-LINK-TARGET",
                "target triple mismatch during SSA IR v3 linking",
                "all modules passed to link_ssa_modules must share the exact same target triple",
            ),
            (
                "E-SSA-PHI-DUP-PRED",
                "duplicate predecessor edge in SSA Phi node",
                "each reachable predecessor block may appear at most once in a Phi incoming list",
            ),
            (
                "E-SSA-PHI-MISSING-PRED",
                "SSA Phi node is missing a reachable predecessor edge",
                "every reachable CFG predecessor of a block must appear in each Phi node at the top of that block",
            ),
            (
                "E-SSA-PHI-PLACEMENT",
                "SSA Phi instruction appears after a non-Phi instruction",
                "all Phi nodes must be grouped contiguously at the beginning of their basic block",
            ),
            (
                "E-SSA-PHI-PRED",
                "SSA Phi references a non-predecessor block",
                "every Phi incoming block must be a reachable CFG predecessor of the block containing the Phi",
            ),
            (
                "E-SSA-RET",
                "SSA return terminator does not match function return type",
                "Ret(None) is valid only for Void functions; Ret(Some(v)) must match func.ret_ty",
            ),
            (
                "E-SSA-TARGET",
                "unsupported target triple in SSA IR v3 module",
                "SsaModule.target_triple must match a supported TargetSpec in utiny-abi",
            ),
            (
                "E-SSA-TYPE",
                "SSA IR v3 instruction or terminator type mismatch",
                "every SSA instruction operand and result must satisfy the type rules of its opcode",
            ),
            (
                "E-SSA-TYPE-TABLE",
                "invalid SSA IR v3 type table entry or cycle",
                "SsaTypeTable requires integer widths in 1..=128, non-void elements/fields/params, bounded nesting, and no by-value cycles",
            ),
            (
                "E-SSA-UNDEF-VALUE",
                "SSA IR v3 references an undefined ValueId",
                "every ValueId used by an instruction, Phi, or terminator must be allocated in func.values",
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

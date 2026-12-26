use super::support::*;
use super::*;

// 6. IR v2 primitives and exceptions
pub(super) fn add_ir_primitive_rules(reg: &mut ExplainRegistry) {
    // ADR-017: Generic Polyglot IR v2 & VM64-v2 Core Primitives (language-agnostic)

    register_general(
        reg,
        &[
            (
                "E-IR-TAGGED-ENUM",
                "artifact_invalid",
                "ir_verify",
                "invalid TaggedEnum definition or instruction in IR v2",
                "tagged enums must declare non-empty unique variant names and tags, and instructions must reference valid variant/field indices",
                ALL_PROFILES,
                "build",
                "ir",
            ),
            (
                "E-IR-DYN",
                "artifact_invalid",
                "ir_verify",
                "invalid DynValue instruction or literal in IR v2",
                "DynValue instructions require a valid TypeKind::DynValue entry, non-unit boxed types, valid BigInt literals, and matching stack arity",
                ALL_PROFILES,
                "build",
                "ir",
            ),
            (
                "E-IR-CLEANUP",
                "artifact_invalid",
                "ir_verify",
                "invalid CleanupPush signature in IR v2",
                "CleanupPush requires a zero-parameter, zero-result function or closure TypeId",
                ALL_PROFILES,
                "build",
                "ir",
            ),
            (
                "E-IR-EXCEPTION",
                "artifact_invalid",
                "ir_verify",
                "invalid structured exception handler or instruction in IR v2",
                "TryPush requires an in-bounds catch_block, non-unit exc_ty, and empty operand stack; CatchValue must be reachable from TryPush",
                ALL_PROFILES,
                "build",
                "ir",
            ),
            (
                "E-IR-RC",
                "artifact_invalid",
                "ir_verify",
                "invalid Rc type or instruction in IR v2",
                "Rc requires a non-unit element type and matching target pointer types for RcAsPtrAt",
                ALL_PROFILES,
                "build",
                "ir",
            ),
            (
                "E-IR-REFCELL",
                "artifact_invalid",
                "ir_verify",
                "invalid RefCell type or borrow instruction in IR v2",
                "RefCell requires a non-unit element type, matching borrow pointer target type, and non-const pointer for mutable borrows",
                ALL_PROFILES,
                "build",
                "ir",
            ),
        ],
    );
}

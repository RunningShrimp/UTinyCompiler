//! `typeof(<GNU builtin call>)` dispatch (W5-L/W5-L2), split out of
//! typeof_helpers.rs to stay under the 300-line ratchet (TEST-LAYOUT-05).

use super::*;

/// GNU builtin calls appearing as a `typeof(...)` operand (W5-L): the
/// operand is unevaluated (clang `typeof(e)` takes only e's type), so the
/// builtin's fixed result type is synthesized and the call is never folded
/// into a value. Kernel blocker: mm/slab.h:148
/// `IS_ALIGNED(offsetof(struct slab, freelist), ...)` expands
/// `typeof(__builtin_offsetof(...))` (RP9 first error on 6 TUs,
/// 2026-12-18).
/// `__builtin_offsetof(TYPE, member-designator)` goes through the shared
/// designator walker without folding the offset: the member chain, array
/// designator type and complete element types keep the constant-context
/// contract (`E-TYPE-STRUCT-FIELD` / `E-TYPE-INCOMPLETE`, AC-STD-NATIVE-09),
/// while a run-time subscript is accepted because `typeof` is unevaluated
/// and only its result type matters (kernel `fs/readdir.c:25,268`
/// `ALIGN(dirent_size(...))` expands `__typeof__(offsetof(T, d_name[len]))`).
/// Its result is size_t (`unsigned long`), matching the un-gated constant
/// channel (AC-STD-NATIVE-09 covers `c11/0.3` too).
/// `__builtin_strlen` is size_t; `__builtin_constant_p` and the bit-count
/// family are `int` regardless of the argument width (clang 21.1.8
/// `-std=gnu11 -O0` x86_64 probes 2026-12-18: `(typeof(clz(4u)))-1 < 0`
/// with sizeof 4, `(typeof(strlen("abc")))-1 > 0` with sizeof 8). Their
/// arguments are balance-scanned without evaluation, so variable arguments
/// are accepted, matching clang (`typeof(__builtin_clz(x))` with a
/// variable x compiles; no new constant-folding power is added here).
/// The non-offsetof dispatch is `C11Native`-gated like the constant
/// channel (`try_parse_const_gnu_builtin`), so strict profiles keep the
/// baseline `E-C11-DECLARATION unknown identifier` rejection; unlisted
/// builtin names fall through to that same diagnostic.
pub(super) fn typeof_builtin_call(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    name: &str,
) -> Option<C11Result<C11Type>> {
    if name == "__builtin_offsetof" {
        return Some(
            crate::c11::parse_const_unary_fn::parse_builtin_offsetof_type_only(
                tokens, index, file, source_len, env,
            )
            .map(|_| C11Type::ULong),
        );
    }
    if env.mode != CStandardMode::C11Native {
        return None;
    }
    let ty = match name {
        "__builtin_strlen" | "__builtin_object_size" => C11Type::ULong,
        "__builtin_return_address"
        | "__builtin_frame_address"
        | "__builtin_extract_return_addr" => C11Type::Pointer {
            target: Box::new(C11Type::Void),
            quals: Qualifiers::default(),
        },
        "__builtin_strcmp" => C11Type::Int,
        "__builtin_memcpy" | "__builtin_memset" | "__builtin_memmove" => C11Type::Pointer {
            target: Box::new(C11Type::Void),
            quals: Qualifiers::default(),
        },
        "__builtin_expect" => C11Type::Long,
        "__builtin_types_compatible_p" => C11Type::Int,
        "__builtin_unreachable" => C11Type::Void,
        "__builtin_constant_p" => C11Type::Int,
        "__builtin_clz"
        | "__builtin_clzl"
        | "__builtin_clzll"
        | "__builtin_ctz"
        | "__builtin_ctzl"
        | "__builtin_ctzll"
        | "__builtin_ffs"
        | "__builtin_ffsl"
        | "__builtin_ffsll"
        | "__builtin_popcount"
        | "__builtin_popcountl"
        | "__builtin_popcountll"
        | "__builtin_parity"
        | "__builtin_parityl"
        | "__builtin_parityll"
        | "__builtin_clrsb"
        | "__builtin_clrsbl"
        | "__builtin_clrsbll"
        | "__builtin_abs" => C11Type::Int,
        _ => return None,
    };
    // `index` still points at the builtin name token (typeof_expr_primary
    // dispatches before consuming it): the call paren is the NEXT token.
    // A bare name without parens keeps the baseline diagnostic. (W5-L2)
    if sym_at(tokens, *index + 1) != Some("(") {
        return None;
    }
    *index += 1; // the builtin name itself
    *index += 1; // opening paren: skip_balanced starts one level deep
    skip_balanced(tokens, index, "(", ")");
    Some(Ok(ty))
}

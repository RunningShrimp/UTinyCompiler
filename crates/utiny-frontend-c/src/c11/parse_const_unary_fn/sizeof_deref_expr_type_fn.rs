//! `sizeof(*E)` fallback for `c11-native/0.5` constant expressions (W9-H2).
//! The null-pointer-constant-aware shape grammar in
//! `parse_const_sizeof_deref_fn.rs` recognizes casts, parentheses and
//! ternaries only (the kernel `__is_constexpr` idiom). Any other operand is
//! typed here with the shared unevaluated-expression typer that `typeof(expr)`
//! uses: `sizeof(*(p))`, `sizeof(*(a + i))`, `sizeof(*(gmode))` in
//! `_Static_assert`, `__builtin_choose_expr`, array lengths and static
//! initializers.

use super::parse_const_sizeof_deref_fn::{pointee_size, unsupported_operand};
use super::*;

/// Types `E` of an already consumed `*` and returns `sizeof(*E)`. The typer's
/// identifier diagnostics are exact and pass through unchanged; its other
/// diagnostics are phrased for `typeof(...)` and its dereference check
/// carries no location, so those become the generic unsupported-operand
/// diagnostic at the `sizeof` token.
pub(super) fn sizeof_deref_by_expr_type(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    sp: &Range<usize>,
) -> C11Result<ConstVal> {
    let operand = match super::super::parse_typeof_expr_fn::typeof_expr_type(
        tokens, index, file, source_len, env, 0,
    ) {
        Ok(ty) => ty,
        Err(diag) if diag.code == "E-C11-DECLARATION" => return Err(diag),
        Err(_) => return Err(unsupported_operand(file, sp)),
    };
    let pointee = match operand {
        C11Type::Pointer { target, .. } => (*target).clone(),
        C11Type::Array(elem, _) => (*elem).clone(),
        _ => return Err(unsupported_operand(file, sp)),
    };
    expect_slice_sym(tokens, index, ")", file, source_len)?;
    pointee_size(file, sp, env, &pointee)
}

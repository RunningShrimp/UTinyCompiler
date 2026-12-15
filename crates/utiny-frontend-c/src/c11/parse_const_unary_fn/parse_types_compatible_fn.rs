//! GNU `__builtin_types_compatible_p` type-compatibility predicate.

use super::*;

/// Parses `__builtin_types_compatible_p(type1, type2)`: `1` when both
/// operands are compatible types (linux/bitops.h `__same_type`).
pub(super) fn parse_builtin_types_compatible_p(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    *index += 1;
    expect_slice_sym(tokens, index, "(", file, source_len)?;
    let mut first: Option<C11Type> = None;
    let mut compatible = false;
    for pass in 0..2 {
        let (base, quals) = parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
        let (ty, _) = parse_pointer_stars(base, quals, tokens, index, file, env)?;
        let ty = parse_array_suffixes(ty, tokens, index, file, source_len, env)?;
        if pass == 0 {
            first = Some(ty);
            expect_slice_sym(tokens, index, ",", file, source_len)?;
        } else {
            compatible =
                env.intern_ir(first.as_ref().unwrap_or(&C11Type::Error)) == env.intern_ir(&ty);
        }
    }
    expect_slice_sym(tokens, index, ")", file, source_len)?;
    Ok(i128::from(compatible))
}

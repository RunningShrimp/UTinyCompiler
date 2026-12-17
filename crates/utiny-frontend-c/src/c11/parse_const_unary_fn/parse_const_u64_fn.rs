//! Fold helpers split out of `parse_const_unary_fn.rs` (K-14, file-size
//! budget): the typed array-length entry point, the `sizeof(IDENT)` /
//! `alignof(IDENT)` expression form, and qualifier consumption.

use super::*;

/// Typed array-length / constant-size entry point. K-14: unsigned constant
/// values arrive as their non-negative value, so `(u64)(~0U)` folds to
/// 4294967295 and a genuinely negative length is still rejected.
pub(in crate::c11) fn parse_const_u64(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<u64> {
    let sp = tokens
        .get(*index)
        .map(|t| t.span.clone())
        .unwrap_or(source_len..source_len);
    let v = parse_const_i128(tokens, index, file, source_len, env)?;
    if v < 0 {
        return Err(c11_error(
            file,
            sp,
            "E-TYPE-ARRAY-LENGTH",
            "type_check",
            "array length cannot be negative",
        ));
    }
    u64::try_from(v).map_err(|_| {
        c11_error(
            file,
            sp,
            "E-TYPE-ARRAY-LENGTH",
            "type_check",
            "array length exceeds supported bounds",
        )
    })
}

pub(in crate::c11) fn consume_trailing_quals(
    tokens: &[Token],
    index: &mut usize,
    quals: &mut Qualifiers,
) {
    while let Some(Token {
        kind: TokenKind::Keyword(k),
        ..
    }) = tokens.get(*index)
    {
        match k.as_str() {
            "const" => quals.is_const = true,
            "volatile" => quals.is_volatile = true,
            "restrict" => quals.is_restrict = true,
            "_Atomic" => quals.is_atomic = true,
            _ => break,
        }
        *index += 1;
    }
}

/// Folds the constant-expression form `sizeof(IDENT)` / `alignof(IDENT)`
/// (C11 6.5.3.4) against the body parser's local-type mirror. Only the simple
/// identifier operand is supported here; `sizeof` of a general expression is
/// evaluated by the expression lowering path instead. The result type is
/// `size_t` (unsigned, 64-bit) per C11 7.19.
#[allow(clippy::too_many_arguments)]
pub(in crate::c11) fn parse_const_sizeof_expr_operand(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    sp: &Range<usize>,
    label: &str,
    want_align: bool,
) -> C11Result<ConstVal> {
    let (name, span) = match tokens.get(*index) {
        Some(Token {
            kind: TokenKind::Ident(name),
            span,
        }) => (name.clone(), span.clone()),
        _ => {
            return Err(c11_error(
                file,
                sp.clone(),
                "E-C11-SYNTAX",
                "parse",
                format!("expected type name or declared identifier after {label}("),
            ));
        }
    };
    *index += 1;
    let ty = env.local_type(&name).ok_or_else(|| {
        c11_error(
            file,
            span,
            "E-C11-DECLARATION",
            "type_check",
            format!("unknown identifier {name} in {label}"),
        )
    })?;
    let (sz, al) = env.size_and_align(&ty).ok_or_else(|| {
        c11_error(
            file,
            sp.clone(),
            "E-TYPE-INCOMPLETE",
            "type_check",
            format!("cannot apply {label} to incomplete type"),
        )
    })?;
    expect_slice_sym(tokens, index, ")", file, source_len)?;
    Ok(ConstVal::new(
        i128::from(if want_align { al } else { sz }),
        64,
        true,
    ))
}

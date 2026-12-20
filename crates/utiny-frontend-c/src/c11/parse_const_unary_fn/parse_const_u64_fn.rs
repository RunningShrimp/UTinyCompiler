//! Fold helpers split out of `parse_const_unary_fn.rs` (K-14, file-size
//! budget): the typed array-length entry point, the `sizeof(IDENT)` /
//! `alignof(IDENT)` expression form, and qualifier consumption.

use super::*;

/// Consumes the run of adjacent string-literal tokens starting at `*index`
/// (C11 6.4.5p4 concatenation) and returns their decoded bytes WITHOUT the
/// terminating NUL: the single decode result shared by `sizeof(<string
/// literal>)` (W5-H: N + 1) and `__builtin_strlen(<string literal>)` (W5-J:
/// N). `None` when the next token is not a string literal; the index is
/// left untouched in that case and advanced past the run otherwise.
pub(in crate::c11) fn take_string_literal_bytes(
    tokens: &[Token],
    index: &mut usize,
) -> Option<Vec<u8>> {
    // A lone `""` is a real string-literal token with zero decoded bytes:
    // presence is decided on the token match, not on the byte count.
    let Some(Token {
        kind: TokenKind::StringLit(first),
        ..
    }) = tokens.get(*index)
    else {
        return None;
    };
    let mut lit_bytes: Vec<u8> = first.clone();
    *index += 1;
    while let Some(Token {
        kind: TokenKind::StringLit(bytes),
        ..
    }) = tokens.get(*index)
    {
        lit_bytes.extend_from_slice(bytes);
        *index += 1;
    }
    Some(lit_bytes)
}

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
    // C11 6.5.3.4 + 6.3.2.3p7: `sizeof(<string literal>)` is `sizeof` of
    // the string's `char[N]` array type (N chars + the terminating NUL);
    // adjacent literals concatenate first (C11 6.4.5p4), so `sizeof("" PFX)`
    // with `PFX` = "block." folds to 7. Kernel blockers: module_param_cb's
    // `sizeof("" prefix) - 1 <= __MODULE_NAME_LEN`
    // (include/linux/moduleparam.h:300) and the MODULE_DESCRIPTION /
    // MODULE_LICENSE chain (include/linux/module.h:238). The TokenKind
    // carries the decoded bytes WITHOUT the NUL (the char-array initializer
    // path counts `bytes.len() + 1`).
    if let Some(lit_bytes) = take_string_literal_bytes(tokens, index) {
        expect_slice_sym(tokens, index, ")", file, source_len)?;
        // `_Alignof(<string literal>)` sees the char array's alignment (1);
        // `sizeof` sees its byte count including the NUL.
        let v: u64 = if want_align {
            1
        } else {
            lit_bytes.len() as u64 + 1
        };
        return Ok(ConstVal::new(i128::from(v), 64, true));
    }
    let start = *index;
    let Some(Token {
        kind: TokenKind::Ident(name),
        span,
    }) = tokens.get(*index)
    else {
        if env.mode == CStandardMode::C11Native {
            return sizeof_expr_operand(tokens, index, file, source_len, env, sp, want_align);
        }
        return Err(c11_error(
            file,
            sp.clone(),
            "E-C11-SYNTAX",
            "parse",
            format!("expected type name or declared identifier after {label}("),
        ));
    };
    let (name, span) = (name.clone(), span.clone());
    *index += 1;
    let ty = match env.local_type(&name) {
        Some(ty) => ty,
        // W5-H: file-scope definitions register their (complete) type in
        // `global_var_types`; a file-scope constant context folds
        // `sizeof(s)` over `static const char s[] = "abc";` through it (u4).
        None => {
            // W5-H2 (AC-STD-NATIVE-16, C11 6.9.2): `extern T name[];` with
            // no completed definition has no known length — reject like
            // clang's invalid application of sizeof to an incomplete type
            // instead of folding the length-1 placeholder (decision 27).
            if env.global_unsized_externs.contains(&name) {
                return Err(c11_error(
                    file,
                    span.clone(),
                    "E-TYPE-INCOMPLETE",
                    "type_check",
                    format!("cannot apply {label} to incomplete type"),
                ));
            }
            env.global_var_types.get(&name).cloned().ok_or_else(|| {
                c11_error(
                    file,
                    span,
                    "E-C11-DECLARATION",
                    "type_check",
                    format!("unknown identifier {name} in {label}"),
                )
            })?
        }
    };
    if env.mode == CStandardMode::C11Native
        && !matches!(
            tokens.get(*index),
            Some(Token {
                kind: TokenKind::Symbol(s),
                ..
            }) if s == ")"
        )
    {
        *index = start;
        return sizeof_expr_operand(tokens, index, file, source_len, env, sp, want_align);
    }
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

/// Types a general `sizeof(expr)` / `alignof(expr)` operand in the native
/// profile through the shared unevaluated-expression typer (member access,
/// subscripts, casts), mirroring `sizeof_deref_by_expr_type`.
fn sizeof_expr_operand(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    sp: &Range<usize>,
    want_align: bool,
) -> C11Result<ConstVal> {
    let ty = crate::c11::parse_typeof_expr_fn::typeof_expr_type(
        tokens, index, file, source_len, env, 0,
    )?;
    let (sz, al) = env.size_and_align(&ty).ok_or_else(|| {
        let label = if want_align { "alignof" } else { "sizeof" };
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

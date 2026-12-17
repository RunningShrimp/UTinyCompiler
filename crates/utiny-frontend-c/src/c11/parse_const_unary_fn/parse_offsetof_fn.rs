use super::*;

/// Evaluates `__builtin_offsetof(TYPE, member-designator)` as an integer
/// constant. The designator is `name`, `name[const-expr]` and `.name`
/// chains (C11 7.19). Each named segment folds through
/// `C11TypeEnv::offsetof_fold`, so C11 anonymous struct/union promotion
/// (C11 6.7.2.1p13-16), flexible array members (C11 6.7.2.1p18) and the
/// bit-field rejection share the exact semantics of the expression path;
/// the walk advances the designator type after every segment. Errors carry
/// the span of the offending token instead of a fallback position.
pub(super) fn parse_builtin_offsetof(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    let kw_span = tokens
        .get(*index)
        .map(|t| t.span.clone())
        .unwrap_or_else(|| source_len..source_len);
    *index += 1;
    expect_slice_sym(tokens, index, "(", file, source_len)?;
    let (base, quals) = parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
    let (ty, _) = parse_pointer_stars(base, quals, tokens, index, file, env)?;
    expect_slice_sym(tokens, index, ",", file, source_len)?;
    let Some(Token {
        kind: TokenKind::Ident(first),
        span: first_span,
        ..
    }) = tokens.get(*index)
    else {
        return Err(c11_error(
            file,
            kw_span,
            "E-C11-SYNTAX",
            "parse",
            "expected member name in __builtin_offsetof",
        ));
    };
    let mut name = first.clone();
    let mut span = first_span.clone();
    *index += 1;
    let mut cur = fold_segment(env, &ty, &name, file, span.clone())?;
    let mut designator = member_type(env, &ty, &name);
    loop {
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "[")
        {
            *index += 1;
            let idx = parse_const_i128(tokens, index, file, source_len, env)?;
            expect_slice_sym(tokens, index, "]", file, source_len)?;
            // The subscript strides by the array element size (C11 7.19
            // member-designator arithmetic), not by the alignment.
            let elem = array_element(&designator);
            let (elem_size, _) = env.size_and_align(&elem).ok_or_else(|| {
                c11_error(
                    file,
                    span.clone(),
                    "E-TYPE-INCOMPLETE",
                    "type_check",
                    "offsetof array element is incomplete",
                )
            })?;
            cur += (idx as u64 * elem_size) as i128;
            designator = elem;
        } else if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ".")
        {
            *index += 1;
            let Some(Token {
                kind: TokenKind::Ident(next),
                span: next_span,
                ..
            }) = tokens.get(*index)
            else {
                return Err(c11_error(
                    file,
                    kw_span,
                    "E-C11-SYNTAX",
                    "parse",
                    "expected member name after '.' in __builtin_offsetof",
                ));
            };
            name = next.clone();
            span = next_span.clone();
            *index += 1;
            cur += fold_segment(env, &designator, &name, file, span.clone())?;
            designator = member_type(env, &designator, &name);
        } else {
            break;
        }
    }
    expect_slice_sym(tokens, index, ")", file, source_len)?;
    Ok(cur)
}

/// Byte offset of one named designator segment inside `ty`, resolved with
/// the shared fold (anonymous promotion, union steps at zero, flexible
/// array members, bit-fields rejected). Failure keeps the
/// `E-TYPE-STRUCT-FIELD` contract but points at the real trigger token.
fn fold_segment(
    env: &C11TypeEnv,
    ty: &C11Type,
    name: &str,
    file: &str,
    span: std::ops::Range<usize>,
) -> C11Result<i128> {
    if let Some(off) = env.offsetof_fold(ty, name) {
        return Ok(off as i128);
    }
    let msg = match ty {
        C11Type::Union(_) => "union has no member for __builtin_offsetof",
        C11Type::Struct(_) => "struct has no member for __builtin_offsetof",
        _ => "__builtin_offsetof requires a struct or union type",
    };
    Err(c11_error(
        file,
        span,
        "E-TYPE-STRUCT-FIELD",
        "type_check",
        msg,
    ))
}

/// The declared type of member `name` in the struct/union type `ty`,
/// walking through anonymous members when the designator is promoted
/// (C11 6.7.2.1p15 keeps promoted members unqualified).
fn member_type(env: &C11TypeEnv, ty: &C11Type, name: &str) -> C11Type {
    let (is_union, agg_id) = match ty {
        C11Type::Struct(id) => (false, *id),
        C11Type::Union(id) => (true, *id),
        _ => return C11Type::Error,
    };
    env.resolve_member_path(is_union, agg_id, name)
        .and_then(|path| path.last().map(|step| step.3.clone()))
        .unwrap_or(C11Type::Error)
}

/// Element type of an array designator step; non-array types pass through
/// unchanged.
fn array_element(ty: &C11Type) -> C11Type {
    match ty {
        C11Type::Array(elem, _) => (**elem).clone(),
        C11Type::Vla(elem) => (**elem).clone(),
        other => other.clone(),
    }
}

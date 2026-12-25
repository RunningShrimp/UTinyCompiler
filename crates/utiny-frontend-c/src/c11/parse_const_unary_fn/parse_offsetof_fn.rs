use super::*;

/// The prefix of a `__builtin_offsetof(TYPE, member-designator)` call:
/// the keyword span for syntax errors, the designator base type and the
/// first member name.
struct OffsetofHeader {
    kw_span: Range<usize>,
    ty: C11Type,
    name: String,
    span: Range<usize>,
}

fn parse_offsetof_header(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<OffsetofHeader> {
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
    let name = first.clone();
    let span = first_span.clone();
    *index += 1;
    Ok(OffsetofHeader {
        kw_span,
        ty,
        name,
        span,
    })
}

/// Evaluates `__builtin_offsetof(TYPE, member-designator)` as an integer
/// constant (C11 7.19): parses the type, then hands the member designator
/// (`name`, `name[const-expr]` and `.name` chains) to the shared walker so
/// constant contexts and function bodies fold segment-by-segment with the
/// exact same semantics.
pub(super) fn parse_builtin_offsetof(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    let header = parse_offsetof_header(tokens, index, file, source_len, env)?;
    let mut walk = OffsetofWalk {
        env: &mut *env,
        tokens,
        index: &mut *index,
        file,
        source_len,
        kw_span: header.kw_span,
        ty: &header.ty,
    };
    let cur = parse_offsetof_designator(&mut walk, &header.name, header.span)?;
    expect_slice_sym(tokens, index, ")", file, source_len)?;
    Ok(cur)
}

/// Validates `__builtin_offsetof(TYPE, member-designator)` in a type-only
/// (unevaluated) context such as `typeof(...)`: the same member/designator
/// rules apply, but a subscript index is validated structurally and need
/// not be an integer constant. The result type (`size_t`) is supplied by
/// the caller.
pub(crate) fn parse_builtin_offsetof_type_only(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<()> {
    let header = parse_offsetof_header(tokens, index, file, source_len, env)?;
    let mut walk = OffsetofWalk {
        env: &mut *env,
        tokens,
        index: &mut *index,
        file,
        source_len,
        kw_span: header.kw_span,
        ty: &header.ty,
    };
    validate_offsetof_designator(&mut walk, &header.name, header.span)?;
    expect_slice_sym(tokens, index, ")", file, source_len)?;
    Ok(())
}

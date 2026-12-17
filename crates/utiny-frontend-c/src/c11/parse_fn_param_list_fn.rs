use super::*;

/// Parameter type list shared by `(*name)(...)` and the direct function
/// declarator `name(...)`: `(void)` / empty / typed parameters, with the
/// ISO C11 §6.7.6.3p7 unsized-array parameter decay `T name[] -> T *`.
#[allow(clippy::too_many_arguments)]
pub(super) fn parse_fn_param_list(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<Vec<C11Type>> {
    let mut params = Vec::new();
    if matches!(
        (tokens.get(*index), tokens.get(*index + 1)),
        (
            Some(Token {
                kind: TokenKind::Keyword(k),
                ..
            }),
            Some(Token {
                kind: TokenKind::Symbol(s),
                ..
            })
        ) if k == "void" && s == ")"
    ) {
        *index += 2;
        return Ok(params);
    }
    if matches!(
        tokens.get(*index),
        Some(Token {
            kind: TokenKind::Symbol(s),
            ..
        }) if s == ")"
    ) {
        *index += 1;
        return Ok(params);
    }
    loop {
        let (pt, pq) = parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
        // GNU attributes and reserved gap idents may interleave with the
        // pointer stars of a parameter declarator (mm/percpu.c percpu
        // variables appear in prototypes too).
        let (pt, _) = parse_pointer_stars_with_attrs(pt, pq, tokens, index, file, source_len, env)?;
        // Optional parameter name
        if matches!(
            tokens.get(*index),
            Some(Token {
                kind: TokenKind::Ident(_),
                ..
            })
        ) {
            *index += 1;
        }
        // Optional array parameter decay (ISO C11 §6.7.6.3p7): only the
        // outermost `[...]` suffix is dropped and the parameter adjusts to
        // a pointer; any further `[...]` suffixes belong to the *element*
        // type, so `int a[][4]` / `int a[N][M]` adjust to `int (*a)[M]` —
        // a pointer to an M-element array — and never to `int **a`. The
        // outermost brackets are consumed without interpretation (clang/gcc
        // accept `T name[]`, `T name[N]`, `[static N]`, `[const]`, `[*]`);
        // inner dimensions go through the regular array-suffix parser so a
        // non-constant inner dimension gets the standard array-length
        // diagnostics instead of being silently skipped.
        let mut pt = pt;
        if matches!(
            tokens.get(*index),
            Some(Token {
                kind: TokenKind::Symbol(s),
                ..
            }) if s == "["
        ) {
            skip_balanced_bracket_group(tokens, index, file, source_len)?;
            let elem = super::parse_declarator_impl_fn::parse_array_suffixes(
                pt, tokens, index, file, source_len, env,
            )?;
            let ptr = C11Type::Pointer {
                target: Box::new(elem),
                quals: pq,
            };
            env.intern_ir(&ptr);
            pt = ptr;
        }
        let pt = pt;
        params.push(pt);
        if matches!(
            tokens.get(*index),
            Some(Token {
                kind: TokenKind::Symbol(s),
                ..
            }) if s == ")"
        ) {
            *index += 1;
            break;
        }
        expect_slice_sym(tokens, index, ",", file, source_len)?;
    }
    Ok(params)
}

/// Consumes one balanced `[...]` bracket group with the cursor on the
/// opening `[` (consumed here), leaving the cursor just past the matching
/// `]`. Shared by the two parameter-decay sites (C11 §6.7.6.3p7), which
/// drop the outermost dimension without interpreting the tokens between
/// the brackets (clang/gcc accept `T name[]`, `T name[N]`, `[static N]`,
/// `[const]`, `[*]`).
pub(crate) fn skip_balanced_bracket_group(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
) -> C11Result<()> {
    *index += 1;
    let mut depth = 1usize;
    while depth > 0 {
        let tok = tokens.get(*index).ok_or_else(|| {
            c11_error(
                file,
                source_len..source_len,
                "E-C11-SYNTAX",
                "parse",
                "unterminated array parameter declarator",
            )
        })?;
        if let TokenKind::Symbol(s) = &tok.kind {
            match s.as_str() {
                "[" => depth += 1,
                "]" => depth -= 1,
                _ => {}
            }
        }
        *index += 1;
    }
    Ok(())
}

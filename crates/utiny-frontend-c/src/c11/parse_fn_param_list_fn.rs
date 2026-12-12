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
        let (pt, _) = parse_pointer_stars(pt, pq, tokens, index, file, env)?;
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
        // Optional unsized array parameter decay `T name[]` -> `T *`
        let pt = if matches!(
            (tokens.get(*index), tokens.get(*index + 1)),
            (
                Some(Token {
                    kind: TokenKind::Symbol(a),
                    ..
                }),
                Some(Token {
                    kind: TokenKind::Symbol(b),
                    ..
                })
            ) if a == "[" && b == "]"
        ) {
            *index += 2;
            let ptr = C11Type::Pointer {
                target: Box::new(pt),
                quals: pq,
            };
            env.intern_ir(&ptr);
            ptr
        } else {
            pt
        };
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

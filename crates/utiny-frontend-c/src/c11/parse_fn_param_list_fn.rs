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
        // Optional array parameter decay (ISO C11 §6.7.6.3p7): every
        // `[...]` suffix adjusts the parameter to a pointer, exactly like
        // the empty `T name[]` form. Sized/qualified/static suffixes
        // (`u8 id[16]` at blkdev.h:1594, `[static N]`, `[const]`, `[*]`,
        // multi-dim `T name[N][M]`) are consumed without interpretation —
        // the tokens between the brackets carry no parameter-type meaning
        // once the decay happened (clang/gcc accept all of them).
        let mut pt = pt;
        while matches!(
            tokens.get(*index),
            Some(Token {
                kind: TokenKind::Symbol(s),
                ..
            }) if s == "["
        ) {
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
            let ptr = C11Type::Pointer {
                target: Box::new(pt),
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

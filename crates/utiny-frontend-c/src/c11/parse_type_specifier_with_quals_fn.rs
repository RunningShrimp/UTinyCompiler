use super::*;

mod primitive;

use primitive::parse_primitive_type_specifier;

pub(crate) fn parse_type_specifier_with_quals(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<(C11Type, Qualifiers)> {
    let mut quals = Qualifiers::default();
    loop {
        let _ = parse_c23_attributes(tokens, index, file, source_len)?;
        if let Some(Token {
            kind: TokenKind::Keyword(k),
            ..
        }) = tokens.get(*index)
        {
            match k.as_str() {
                "const" => {
                    quals.is_const = true;
                    *index += 1;
                }
                "constexpr" => {
                    quals.is_const = true;
                    *index += 1;
                }
                "volatile" => {
                    quals.is_volatile = true;
                    *index += 1;
                }
                "restrict" => {
                    quals.is_restrict = true;
                    *index += 1;
                }
                "_Atomic" => {
                    quals.is_atomic = true;
                    *index += 1;
                }
                "static" | "register" | "auto" | "_Thread_local" | "thread_local" => {
                    *index += 1;
                }
                "_Alignas" | "alignas" => {
                    *index += 1;
                    expect_slice_sym(tokens, index, "(", file, source_len)?;
                    // Accept either constant integer expression or type name
                    let save = *index;
                    if parse_const_i128(tokens, index, file, source_len, env).is_err() {
                        *index = save;
                        let (base, q) =
                            parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
                        let _ = parse_pointer_stars(base, q, tokens, index, file, env)?;
                    }
                    expect_slice_sym(tokens, index, ")", file, source_len)?;
                }
                _ => break,
            }
        } else if is_declaration_attribute_start(tokens, *index) {
            consume_declaration_attribute(tokens, index, file, source_len)?;
        } else {
            break;
        }
    }

    if let Some(Token {
        kind: TokenKind::Keyword(k),
        ..
    }) = tokens.get(*index)
    {
        if k == "struct" {
            let t = parse_struct_specifier(tokens, index, file, source_len, env)?;
            consume_trailing_quals(tokens, index, &mut quals);
            return Ok((t, quals));
        }
        if k == "union" {
            let t = parse_union_specifier(tokens, index, file, source_len, env)?;
            consume_trailing_quals(tokens, index, &mut quals);
            return Ok((t, quals));
        }
        if k == "enum" {
            let t = parse_enum_specifier(tokens, index, file, source_len, env)?;
            consume_trailing_quals(tokens, index, &mut quals);
            return Ok((t, quals));
        }
        if k == "typeof" || k == "typeof_unqual" {
            let strip_quals = k == "typeof_unqual";
            *index += 1;
            expect_slice_sym(tokens, index, "(", file, source_len)?;
            let (ty, inner_quals) = if matches!(
                tokens.get(*index),
                Some(Token { kind: TokenKind::Keyword(kw), .. }) if kw == "nullptr"
            ) {
                *index += 1;
                (C11Type::Nullptr, Qualifiers::default())
            } else {
                let save = *index;
                match parse_type_specifier_with_quals(tokens, index, file, source_len, env) {
                    Ok((base, q)) => {
                        let (t, pq) = parse_pointer_stars(base, q, tokens, index, file, env)?;
                        let t = parse_array_suffixes(t, tokens, index, file, source_len, env)?;
                        (t, pq)
                    }
                    Err(_) => {
                        *index = save;
                        match tokens.get(*index) {
                            Some(Token {
                                kind: TokenKind::IntLit(lit),
                                span,
                            }) => {
                                let (t, _) = parse_c11_int_literal(lit, file, span.clone())?;
                                *index += 1;
                                (t, Qualifiers::default())
                            }
                            Some(Token {
                                kind: TokenKind::Ident(name),
                                ..
                            }) => {
                                let t = env
                                    .constexpr_vals
                                    .get(name)
                                    .or_else(|| env.enum_consts.get(name))
                                    .map(|(t, _)| t.clone())
                                    .unwrap_or(C11Type::Int);
                                *index += 1;
                                (t, Qualifiers::default())
                            }
                            _ => {
                                return Err(c11_error(
                                    file,
                                    tokens
                                        .get(*index)
                                        .map(|t| t.span.clone())
                                        .unwrap_or(source_len..source_len),
                                    "E-C11-SYNTAX",
                                    "parse",
                                    "expected type or expression inside typeof(...)",
                                ));
                            }
                        }
                    }
                }
            };
            expect_slice_sym(tokens, index, ")", file, source_len)?;
            let mut out_q = if strip_quals {
                Qualifiers::default()
            } else {
                inner_quals
            };
            out_q.is_const |= quals.is_const;
            out_q.is_volatile |= quals.is_volatile;
            consume_trailing_quals(tokens, index, &mut out_q);
            return Ok((ty, out_q));
        }
    }

    if let Some(Token {
        kind: TokenKind::Ident(name),
        ..
    }) = tokens.get(*index)
    {
        if let Some(resolved) = env.typedefs.get(name).cloned() {
            *index += 1;
            consume_trailing_quals(tokens, index, &mut quals);
            return Ok((resolved, quals));
        }
    }

    let ty = parse_primitive_type_specifier(tokens, index, file, source_len, env, &mut quals)?;
    Ok((ty, quals))
}

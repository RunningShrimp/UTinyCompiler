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
    let (ty, quals, fn_type) = parse_type_specifier_full(tokens, index, file, source_len, env)?;
    env.specifier_is_fn_type = fn_type;
    Ok((ty, quals))
}

/// One declaration-specifier parse: the type, its qualifiers, and whether
/// the specifier names a function type (W9M-4b; a function-type typedef or
/// `typeof` of a function designator) rather than an object type.
fn parse_type_specifier_full(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<(C11Type, Qualifiers, bool)> {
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
                "inline" | "static" | "register" | "auto" | "_Thread_local" | "thread_local" => {
                    *index += 1;
                }
                "auto_type" => {
                    // GNU `__auto_type` is a deduced *object* type:
                    // clang gnu11 rejects it combined with other
                    // declaration specifiers and in function return /
                    // parameter position (measured 2026-12-18,
                    // AC-STD-NATIVE-14). Block-scope and file-scope
                    // declarations are intercepted before this parser
                    // (parse_local_decl_with_attrs / parse_top_level);
                    // anything that still lands here is rejected.
                    let sp = tokens
                        .get(*index)
                        .map(|t| t.span.clone())
                        .unwrap_or(source_len..source_len);
                    return Err(c11_error(
                        file,
                        sp,
                        "E-C11-SYNTAX",
                        "parse",
                        "'__auto_type' cannot be combined with other declaration specifiers and is not allowed in function return or parameter types",
                    ));
                }
                "_Alignas" | "alignas" => {
                    *index += 1;
                    expect_slice_sym(tokens, index, "(", file, source_len)?;
                    // Accept either constant integer expression or type name
                    let save = *index;
                    if parse_const_i128(tokens, index, file, source_len, env).is_err() {
                        *index = save;
                        let (base, q, fn_type) =
                            parse_type_specifier_full(tokens, index, file, source_len, env)?;
                        env.specifier_is_fn_type = fn_type;
                        let _ = parse_pointer_stars(base, q, tokens, index, file, env)?;
                    }
                    expect_slice_sym(tokens, index, ")", file, source_len)?;
                }
                _ => break,
            }
        } else if is_declaration_attribute_start(tokens, *index) {
            consume_declaration_attribute(tokens, index, file, source_len)?;
        } else if matches!(
            tokens.get(*index),
            Some(Token {
                kind: TokenKind::Ident(name),
                ..
            }) if name == "__inline" || name == "__inline__"
        ) {
            // GNU inline spellings sit in qualifier position.
            *index += 1;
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
            return Ok((t, quals, false));
        }
        if k == "union" {
            let t = parse_union_specifier(tokens, index, file, source_len, env)?;
            consume_trailing_quals(tokens, index, &mut quals);
            return Ok((t, quals, false));
        }
        if k == "enum" {
            let t = parse_enum_specifier(tokens, index, file, source_len, env)?;
            consume_trailing_quals(tokens, index, &mut quals);
            return Ok((t, quals, false));
        }
        if k == "typeof" || k == "typeof_unqual" {
            let strip_quals = k == "typeof_unqual";
            *index += 1;
            expect_slice_sym(tokens, index, "(", file, source_len)?;
            let (ty, inner_quals, fn_type) = if matches!(
                tokens.get(*index),
                Some(Token { kind: TokenKind::Keyword(kw), .. }) if kw == "nullptr"
            ) {
                *index += 1;
                (C11Type::Nullptr, Qualifiers::default(), false)
            } else {
                let save = *index;
                match parse_type_specifier_full(tokens, index, file, source_len, env) {
                    Ok((base, q, base_fn)) => {
                        env.specifier_is_fn_type = base_fn;
                        let before = *index;
                        let (t, pq) = parse_pointer_stars(base, q, tokens, index, file, env)?;
                        let t = parse_array_suffixes(t, tokens, index, file, source_len, env)?;
                        // A function type only while no `*` or array suffix
                        // turned the type-name into an object type.
                        (t, pq, base_fn && *index == before)
                    }
                    Err(_) => {
                        *index = save;
                        match typeof_expr_typed(tokens, index, file, source_len, env, 0) {
                            Ok(s) => (s.ty, Qualifiers::default(), s.fn_type),
                            Err(inner) => {
                                // Keep the inner diagnostic: its span anchors
                                // at the real offending token inside the
                                // operand (W5-C) instead of a rewritten
                                // message at a recovery position.
                                *index = save;
                                return Err(inner);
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
            return Ok((ty, out_q, fn_type));
        }
    }

    if let Some(Token {
        kind: TokenKind::Ident(name),
        ..
    }) = tokens.get(*index)
    {
        if let Some(binding) = env.typedefs.get(name).cloned().or_else(|| {
            env.local_typedef_scopes
                .iter()
                .rev()
                .find_map(|scope| scope.get(name).cloned())
        }) {
            *index += 1;
            consume_trailing_quals(tokens, index, &mut quals);
            quals.is_const |= binding.quals.is_const;
            quals.is_volatile |= binding.quals.is_volatile;
            quals.is_restrict |= binding.quals.is_restrict;
            quals.is_atomic |= binding.quals.is_atomic;
            return Ok((binding.ty, quals, binding.fn_type));
        }
    }

    let ty = parse_primitive_type_specifier(tokens, index, file, source_len, env, &mut quals)?;
    if matches!(
        tokens.get(*index),
        Some(Token {
            kind: TokenKind::Keyword(k),
            ..
        }) if k == "auto_type"
    ) {
        // `int __auto_type x = 1;`: the primitive parser consumed the base
        // type and the stray `auto_type` lands right behind it. clang gnu11
        // rejects the combination (rc=1, measured 2026-12-18,
        // AC-STD-NATIVE-14); the diagnostic points at the `auto_type` token.
        let sp = tokens
            .get(*index)
            .map(|t| t.span.clone())
            .unwrap_or(source_len..source_len);
        return Err(c11_error(
            file,
            sp,
            "E-C11-SYNTAX",
            "parse",
            "'__auto_type' cannot be combined with other declaration specifiers and is not allowed in function return or parameter types",
        ));
    }
    Ok((ty, quals, false))
}

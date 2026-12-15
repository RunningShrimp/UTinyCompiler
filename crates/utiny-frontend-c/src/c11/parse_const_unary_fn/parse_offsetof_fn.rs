use super::*;

/// Evaluates `__builtin_offsetof(TYPE, member-path)` as an integer
/// constant. The path is `name` or `name[expr]` chains joined by `.`.
pub(super) fn parse_builtin_offsetof(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    *index += 1;
    expect_slice_sym(tokens, index, "(", file, source_len)?;
    let (base, quals) = parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
    let (ty, _) = parse_pointer_stars(base, quals, tokens, index, file, env)?;
    expect_slice_sym(tokens, index, ",", file, source_len)?;
    let Some(Token {
        kind: TokenKind::Ident(first),
        ..
    }) = tokens.get(*index)
    else {
        return Err(c11_error(
            file,
            source_len..source_len,
            "E-C11-SYNTAX",
            "parse",
            "expected member name in __builtin_offsetof",
        ));
    };
    let mut name = first.clone();
    *index += 1;
    let mut cur = member_offset(env, &ty, &name, file)?;
    loop {
        if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "[")
        {
            *index += 1;
            let idx = parse_const_i128(tokens, index, file, source_len, env)?;
            expect_slice_sym(tokens, index, "]", file, source_len)?;
            let (_, al) = env
                .size_and_align(&field_type(env, &ty, &name))
                .ok_or_else(|| {
                    c11_error(
                        file,
                        source_len..source_len,
                        "E-TYPE-INCOMPLETE",
                        "type_check",
                        "offsetof array element is incomplete",
                    )
                })?;
            cur += (idx as u64 * al) as i128;
        } else if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ".")
        {
            *index += 1;
            let Some(Token {
                kind: TokenKind::Ident(next),
                ..
            }) = tokens.get(*index)
            else {
                return Err(c11_error(
                    file,
                    source_len..source_len,
                    "E-C11-SYNTAX",
                    "parse",
                    "expected member name after '.' in __builtin_offsetof",
                ));
            };
            name = next.clone();
            *index += 1;
            cur += member_offset(env, &field_type(env, &ty, &name), &name, file)?;
        } else {
            break;
        }
    }
    expect_slice_sym(tokens, index, ")", file, source_len)?;
    Ok(cur)
}

/// Byte offset of `name` in the struct/union type `ty` (depth one).
fn member_offset(env: &C11TypeEnv, ty: &C11Type, name: &str, file: &str) -> C11Result<i128> {
    let def = match ty {
        C11Type::Struct(id) => &env.structs[*id],
        C11Type::Union(id) => {
            let u = &env.unions[*id];
            if u.fields.iter().any(|(n, _)| n == name) {
                return Ok(0);
            }
            return Err(c11_error(
                file,
                0..0,
                "E-TYPE-STRUCT-FIELD",
                "type_check",
                "union has no member for __builtin_offsetof",
            ));
        }
        _ => {
            return Err(c11_error(
                file,
                0..0,
                "E-TYPE-STRUCT-FIELD",
                "type_check",
                "__builtin_offsetof requires a struct or union type",
            ));
        }
    };
    let off = def
        .fields
        .iter()
        .find(|f| !f.is_anonymous && f.name == name)
        .map(|f| f.byte_offset)
        .ok_or_else(|| {
            c11_error(
                file,
                0..0,
                "E-TYPE-STRUCT-FIELD",
                "type_check",
                "struct has no member for __builtin_offsetof",
            )
        })?;
    Ok(i128::from(off))
}

/// The declared type of member `name` in the struct/union type `ty`.
fn field_type(env: &C11TypeEnv, ty: &C11Type, name: &str) -> C11Type {
    match ty {
        C11Type::Struct(id) => env.structs[*id]
            .fields
            .iter()
            .find(|f| !f.is_anonymous && f.name == name)
            .map(|f| f.ty.clone()),
        C11Type::Union(id) => env.unions[*id]
            .fields
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, t)| t.clone()),
        _ => None,
    }
    .unwrap_or(C11Type::Error)
}

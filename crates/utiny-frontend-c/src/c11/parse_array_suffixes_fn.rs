use super::*;

/// Consumes `[N]...` suffixes and wraps `base` into the resulting array
/// type, innermost-last. Zero-length dims are a GNU-dialect acceptance
/// (`char (*r)[0]`, include/linux/kfifo.h __STRUCT_KFIFO_PTR): strict
/// profiles keep `E-TYPE-ARRAY-LENGTH`.
#[allow(clippy::too_many_lines)]
pub(crate) fn parse_array_suffixes(
    base: C11Type,
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<C11Type> {
    let mut dims = Vec::new();
    while matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "[") {
        let open_span = tokens[*index].span.clone();
        *index += 1;
        // ISO C99 6.7.6.3p4/p5: a parameter array declarator may carry
        // `static` (an access guarantee) and type qualifiers. Neither has
        // layout effect here; consume them and keep parsing the length.
        while let Some(Token {
            kind: TokenKind::Keyword(k),
            ..
        }) = tokens.get(*index)
        {
            if !matches!(
                k.as_str(),
                "static" | "const" | "volatile" | "restrict" | "_Atomic"
            ) {
                break;
            }
            *index += 1;
        }
        let len = parse_const_u64(tokens, index, file, source_len, env)?;
        if !matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "]")
        {
            return Err(c11_error(
                file,
                open_span,
                "E-C11-SYNTAX",
                "parse",
                "expected ']' after array length",
            ));
        }
        *index += 1;
        dims.push((len, open_span));
    }
    let mut ty = base;
    for (len, span) in dims.into_iter().rev() {
        if matches!(ty, C11Type::Struct(id) if env.structs[id].has_flex_array) {
            return Err(c11_error(
                file,
                span,
                "E-TYPE-FLEX-ARRAY",
                "type_check",
                "cannot form an array of structs containing a flexible array member",
            ));
        }
        if len == 0 && env.mode != CStandardMode::C11Native {
            return Err(c11_error(
                file,
                span,
                "E-TYPE-ARRAY-LENGTH",
                "type_check",
                "C11 fixed array length must be positive",
            ));
        }
        ty = C11Type::Array(Box::new(ty), len);
        let Some((sz, _)) = env.size_and_align(&ty) else {
            return Err(c11_error(
                file,
                span,
                "E-TYPE-INCOMPLETE",
                "type_check",
                "array element must be a complete type",
            ));
        };
        if sz > MAX_BY_VALUE_AGGREGATE_BYTES {
            let mut diag = c11_error(
                file,
                span,
                "E-IR-AGGREGATE-SIZE",
                "type_check",
                "fixed array exceeds the 16 MiB by-value aggregate limit",
            );
            diag.help = Box::new(vec![
                utiny_ir::v2::types::OVERSIZE_AGGREGATE_HELP.to_owned(),
            ]);
            return Err(diag);
        }
        env.intern_ir(&ty);
    }
    Ok(ty)
}

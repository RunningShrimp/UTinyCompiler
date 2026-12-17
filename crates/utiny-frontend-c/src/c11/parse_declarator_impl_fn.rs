use super::parse_fn_param_list_fn::parse_fn_param_list;
use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn parse_declarator_impl(
    base_ty: C11Type,
    base_quals: Qualifiers,
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    decay_unsized_array: bool,
) -> C11Result<(String, C11Type, Qualifiers, Range<usize>)> {
    // GNU attributes and reserved gap idents may interleave with the
    // pointer stars (`struct s * __attribute__((aligned(1))) *p;`,
    // fs/mount.h:71); one loop covers every interleaving.
    let (ty_after_stars, final_quals) =
        parse_pointer_stars_with_attrs(base_ty, base_quals, tokens, index, file, source_len, env)?;

    // Check function pointer declarator: `(*[const] name[[N]...])(param_types)`
    // and ISO C11 §6.7.6.3p8 function-parameter decay: `(name)(param_types)`
    let is_paren_fp = matches!(
        (tokens.get(*index), tokens.get(*index + 1)),
        (
            Some(Token { kind: TokenKind::Symbol(a), .. }),
            Some(Token { kind: TokenKind::Symbol(b), .. })
        ) if a == "(" && b == "*"
    );
    // `(name)(param_types)` is the parenthesized function declarator
    // (ISO C11 §6.7.6 direct-declarator); utiny models function typedefs
    // (`typedef int (F)(int);`) as function pointers for its call sites.
    let is_param_fn_decay = !is_paren_fp
        && matches!(
            (
                tokens.get(*index),
                tokens.get(*index + 1),
                tokens.get(*index + 2),
                tokens.get(*index + 3)
            ),
            (
                Some(Token { kind: TokenKind::Symbol(a), .. }),
                Some(Token { kind: TokenKind::Ident(_), .. }),
                Some(Token { kind: TokenKind::Symbol(b), .. }),
                Some(Token { kind: TokenKind::Symbol(c), .. })
            ) if a == "(" && b == ")" && c == "("
        );
    if is_paren_fp || is_param_fn_decay {
        *index += if is_paren_fp { 2 } else { 1 }; // consume `(` `*` or `(`
        let mut fp_quals = final_quals;
        while let Some(Token {
            kind: TokenKind::Keyword(k),
            ..
        }) = tokens.get(*index)
        {
            match k.as_str() {
                "const" => fp_quals.is_const = true,
                "volatile" => fp_quals.is_volatile = true,
                "restrict" => fp_quals.is_restrict = true,
                _ => break,
            }
            *index += 1;
        }
        // GNU attributes may sit between `*` and the inner declarator
        // (`int (* __attribute__((may_alias)))(void)`).
        while is_declaration_attribute_start(tokens, *index) {
            consume_declaration_attribute(tokens, index, file, source_len)?;
        }
        let (name, span) = match tokens.get(*index) {
            Some(Token {
                kind: TokenKind::Ident(n),
                span,
            }) => {
                *index += 1;
                (n.clone(), span.clone())
            }
            // ISO C11 6.7.6.3: an abstract parameter declarator such as
            // `int (*)(struct file *)` has no identifier; the parameter
            // path synthesizes one afterwards.
            Some(Token {
                kind: TokenKind::Symbol(s),
                span,
            }) if decay_unsized_array && s == ")" => (String::new(), span.clone()),
            _ => {
                return Err(c11_error(
                    file,
                    tokens
                        .get(*index)
                        .map(|t| t.span.clone())
                        .unwrap_or(source_len..source_len),
                    "E-C11-SYNTAX",
                    "parse",
                    "expected function pointer identifier",
                ));
            }
        };
        let mut array_dims: Vec<u64> = Vec::new();
        while matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "[")
        {
            *index += 1;
            let len = parse_const_u64(tokens, index, file, source_len, env)?;
            expect_slice_sym(tokens, index, "]", file, source_len)?;
            array_dims.push(len);
        }
        expect_slice_sym(tokens, index, ")", file, source_len)?;
        if !matches!(
            tokens.get(*index),
            Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "("
        ) {
            // GNU C pointer-to-array declarator: `char (*r)[0]`
            // (include/linux/kfifo.h __STRUCT_KFIFO_PTR). The parenthesized
            // declarator names a pointer whose target carries its own array
            // suffixes after `)`; strict profiles keep rejecting `[0]`
            // lengths through parse_array_suffixes.
            let target =
                parse_array_suffixes(ty_after_stars, tokens, index, file, source_len, env)?;
            let mut ty = C11Type::Pointer {
                target: Box::new(target),
                quals: fp_quals,
            };
            for &dim in array_dims.iter().rev() {
                ty = C11Type::Array(Box::new(ty), dim);
            }
            env.intern_ir(&ty);
            return Ok((name, ty, fp_quals, span));
        }
        expect_slice_sym(tokens, index, "(", file, source_len)?;
        let params = parse_fn_param_list(tokens, index, file, source_len, env)?;
        let mut fptr = C11Type::FuncPtr {
            params,
            return_type: Box::new(ty_after_stars),
        };
        for &dim in array_dims.iter().rev() {
            fptr = C11Type::Array(Box::new(fptr), dim);
        }
        env.intern_ir(&fptr);
        return Ok((name, fptr, fp_quals, span));
    }

    // A parenthesized declarator name (`size_t (size)` — kernel slab.h
    // DECL_TOKEN_PARAMS idiom): unwrap the wrapping `(`; the matching `)`
    // is consumed after the inner declarator and its suffixes below.
    let is_paren_name = matches!(
        (tokens.get(*index), tokens.get(*index + 1), tokens.get(*index + 2)),
        (
            Some(Token { kind: TokenKind::Symbol(a), .. }),
            Some(Token { kind: TokenKind::Ident(_), .. }),
            Some(Token { kind: TokenKind::Symbol(b), .. })
        ) if a == "(" && matches!(b.as_str(), ")" | "," | "[")
    );
    if is_paren_name {
        *index += 1;
    }
    let (name, span) = match tokens.get(*index) {
        Some(Token {
            kind: TokenKind::Ident(n),
            span,
        }) => {
            *index += 1;
            (n.clone(), span.clone())
        }
        Some(Token {
            kind: TokenKind::Symbol(s),
            span,
        }) if decay_unsized_array && matches!(s.as_str(), "," | ")" | "[") => {
            (String::new(), span.clone())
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
                "expected declarator identifier",
            ));
        }
    };
    // ISO C11 §6.7.6 direct function declarator `name(param_types)`: a
    // function *type*; per §6.7.6.3p7 it is adjusted to a function pointer
    // so declaration/parameter/call sites share one shape.
    if !decay_unsized_array
        && matches!(
            tokens.get(*index),
            Some(Token {
                kind: TokenKind::Symbol(s),
                ..
            }) if s == "("
        )
    {
        *index += 1;
        let params = parse_fn_param_list(tokens, index, file, source_len, env)?;
        let fptr = C11Type::FuncPtr {
            params,
            return_type: Box::new(ty_after_stars),
        };
        env.intern_ir(&fptr);
        return Ok((name, fptr, final_quals, span));
    }
    let final_ty = if decay_unsized_array
        && matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "[")
    {
        super::parse_fn_param_list_fn::skip_balanced_bracket_group(
            tokens, index, file, source_len,
        )?;
        let elem_ty = parse_array_suffixes(ty_after_stars, tokens, index, file, source_len, env)?;
        let ptr_ty = C11Type::Pointer {
            target: Box::new(elem_ty),
            quals: final_quals,
        };
        env.intern_ir(&ptr_ty);
        ptr_ty
    } else {
        parse_array_suffixes(ty_after_stars, tokens, index, file, source_len, env)?
    };
    if is_paren_name {
        expect_slice_sym(tokens, index, ")", file, source_len)?;
    }
    if final_quals.is_atomic && matches!(final_ty, C11Type::Array(..)) {
        return Err(c11_error(
            file,
            span,
            "E-TYPE-ATOMIC-INVALID",
            "type_check",
            "'_Atomic' qualifier cannot be applied to an array type",
        ));
    }
    Ok((name, final_ty, final_quals, span))
}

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

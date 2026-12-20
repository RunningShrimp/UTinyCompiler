use super::parse_array_suffixes_fn::parse_array_suffixes;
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
    // W9M-4b: the specifier's function-type bit and whether a `*` collapsed
    // a function-type base (`F *fn` of a function-type typedef is the
    // function pointer; `typedef F *P` is a pointer typedef).
    let base_fn_type = env.specifier_is_fn_type;
    // GNU attributes and reserved gap idents may interleave with the
    // pointer stars (`struct s * __attribute__((aligned(1))) *p;`,
    // fs/mount.h:71); one loop covers every interleaving.
    let (ty_after_stars, final_quals, had_stars) =
        parse_pointer_stars_with_attrs(base_ty, base_quals, tokens, index, file, source_len, env)?;
    let stars_shape = ty_after_stars.clone();

    // Check function pointer declarator: `(*[const] name[[N]...])(param_types)`
    // and ISO C11 §6.7.6.3p8 function-parameter decay: `(name)(param_types)`.
    // W5-K1 (B, AC-STD-NATIVE-18): GNU attribute groups may sit between the
    // declarator `(` and the pointer star (`efi_status_t (__efiapi
    // *handler_addr)(u64, void *)`, include/linux/efi.h:1210), so the
    // lookahead also accepts `(` + attribute groups leading to a `*`.
    let is_paren_fp =
        super::parse_declaration_attribute_fn::paren_declarator_starts_fn_ptr(tokens, *index);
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
        *index += 1; // consume `(`
        if is_paren_fp {
            // W5-K1 (B): attribute groups before `*` are plain-skipped like
            // the post-`*` position (declarator attrs carry no layout facts).
            while is_declaration_attribute_start(tokens, *index) {
                consume_declaration_attribute(tokens, index, file, source_len)?;
            }
            *index += 1; // consume `*`
        }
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
            env.declarator_fn_type = false;
            return Ok((name, ty, fp_quals, span));
        }
        expect_slice_sym(tokens, index, "(", file, source_len)?;
        let (params, is_variadic) = parse_fn_param_list(tokens, index, file, source_len, env)?;
        let mut fptr = C11Type::FuncPtr {
            params,
            return_type: Box::new(ty_after_stars),
            is_variadic,
        };
        reject_array_return(file, &span, &fptr)?;
        for &dim in array_dims.iter().rev() {
            fptr = C11Type::Array(Box::new(fptr), dim);
        }
        env.intern_ir(&fptr);
        // `(name)(params)` is a parenthesized function-type declarator;
        // `(*name)(params)` is a pointer-to-function object.
        env.declarator_fn_type = is_param_fn_decay;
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
    if matches!(
        tokens.get(*index),
        Some(Token {
            kind: TokenKind::Symbol(s),
            ..
        }) if s == "("
    ) {
        *index += 1;
        let (params, is_variadic) = parse_fn_param_list(tokens, index, file, source_len, env)?;
        let fptr = C11Type::FuncPtr {
            params,
            return_type: Box::new(ty_after_stars),
            is_variadic,
        };
        reject_array_return(file, &span, &fptr)?;
        env.intern_ir(&fptr);
        env.declarator_fn_type = true;
        return Ok((name, fptr, final_quals, span));
    }
    let mut suffix_param_decay = false;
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
        suffix_param_decay = true;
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
    // C11 6.7.6.3p7: a parameter declared with an array type adjusts to a
    // pointer to the element type — including types that arrive through a
    // typedef-name: the incomplete array (`const match_table_t t`,
    // parser.h:30, W5-B) and the sized array (`cpumask_var_t mask`,
    // cpumask.h:1117 with `typedef struct cpumask cpumask_var_t[1]`,
    // W9L-C2). The qualifiers apply to the element (W5-B). A declarator
    // suffix (`T name[N]`) was already adjusted above, so a sized array
    // here can only come from the type specifier.
    if let (true, C11Type::Array(elem, _) | C11Type::IncompleteArray(elem)) =
        (decay_unsized_array, &final_ty)
    {
        let ptr = C11Type::Pointer {
            target: elem.clone(),
            quals: final_quals,
        };
        env.intern_ir(&ptr);
        env.declarator_fn_type = false;
        // The adjusted parameter is a pointer, never const-qualified itself
        // (`const char *const a[]` decays to `const char *const *`).
        return Ok((name, ptr, Qualifiers::default(), span));
    }
    // A bare alias of a function-type typedef keeps the function type; a
    // pointer star or an array suffix makes it an object type (W9M-4b).
    env.declarator_fn_type = base_fn_type && !had_stars && final_ty == stars_shape;
    let out_quals = if suffix_param_decay {
        Qualifiers::default()
    } else {
        final_quals
    };
    Ok((name, final_ty, out_quals, span))
}

/// W5-B (C11 6.7.6.3): a function cannot return an incomplete array type
/// (clang -std=gnu11: "function cannot return array type"); the
/// `typedef T name[]` typedef-name stays incomplete in return position.
fn reject_array_return(file: &str, span: &Range<usize>, ty: &C11Type) -> C11Result<()> {
    if let C11Type::FuncPtr { return_type, .. } = ty {
        if matches!(**return_type, C11Type::IncompleteArray(_)) {
            return Err(c11_error(
                file,
                span.clone(),
                "E-TYPE-INCOMPLETE",
                "type_check",
                "function cannot return an incomplete array type",
            ));
        }
    }
    Ok(())
}

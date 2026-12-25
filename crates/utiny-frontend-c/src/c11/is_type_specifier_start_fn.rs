use super::*;

pub(crate) fn is_type_specifier_start(tok: Option<&Token>, env: &C11TypeEnv) -> bool {
    match tok {
        Some(Token {
            kind: TokenKind::Keyword(k),
            ..
        }) => matches!(
            k.as_str(),
            "void"
                | "_Bool"
                | "bool"
                | "char"
                | "short"
                | "int"
                | "long"
                | "signed"
                | "unsigned"
                // GNU 128-bit ints (c11-native/0.5 keywords; the tokenizer
                // spells `unsigned __int128` via the `unsigned` keyword plus
                // `__int128`, and `__uint128` is the fused GNU spelling).
                | "__int128"
                | "__uint128"
                | "float"
                | "double"
                | "_Complex"
                | "_BitInt"
                | "const"
                | "constexpr"
                | "volatile"
                | "restrict"
                | "_Atomic"
                | "_Alignas"
                | "alignas"
                | "_Thread_local"
                | "thread_local"
                | "typeof"
                | "typeof_unqual"
                | "static"
                | "extern"
                | "typedef"
                | "register"
                | "auto"
                | "auto_type"
                | "struct"
                | "union"
                | "enum"
        ),
        Some(Token {
            kind: TokenKind::Ident(name),
            ..
        }) => {
            env.typedefs.contains_key(name)
                || env
                    .local_typedef_scopes
                    .iter()
                    .rev()
                    .any(|scope| scope.contains_key(name))
        }
        _ => false,
    }
}

pub(crate) fn parse_pointer_stars(
    mut ty: C11Type,
    mut target_quals: Qualifiers,
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    env: &mut C11TypeEnv,
) -> C11Result<(C11Type, Qualifiers)> {
    // W9M-4b: whether the specifier this declarator builds on names a
    // function type (a function-type typedef or `typeof` of a function
    // designator). A pointer-to-function object (`rcu_callback_t`,
    // `typeof(h.func)`, an array element, `&fp`) is an object type: `*`
    // over it is a real pointer to that object.
    let base_fn_type = env.specifier_is_fn_type;
    let mut stars = 0usize;
    while matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "*") {
        stars += 1;
        *index += 1;
        let mut ptr_quals = Qualifiers::default();
        while let Some(Token {
            kind: TokenKind::Keyword(k),
            ..
        }) = tokens.get(*index)
        {
            match k.as_str() {
                "const" => ptr_quals.is_const = true,
                "volatile" => ptr_quals.is_volatile = true,
                "restrict" => ptr_quals.is_restrict = true,
                "_Atomic" => ptr_quals.is_atomic = true,
                _ => break,
            }
            *index += 1;
        }
        ty = C11Type::Pointer {
            target: Box::new(ty),
            quals: target_quals,
        };
        env.intern_ir(&ty);
        target_quals = ptr_quals;
    }
    if stars > 0 {
        ty = collapse_fn_ptr_base(ty, base_fn_type, env);
    }
    if target_quals.is_restrict && !matches!(ty, C11Type::Pointer { .. }) {
        let sp = tokens
            .get(index.saturating_sub(1))
            .map(|t| t.span.clone())
            .unwrap_or(0..0);
        return Err(c11_error(
            file,
            sp,
            "E-TYPE-RESTRICT-NON-PTR",
            "type_check",
            "'restrict' qualifier may only be applied to object pointer types",
        ));
    }
    Ok((ty, target_quals))
}

/// Parses a declarator including pointers, function pointers `ret (*name)(params)`, and fixed arrays.
pub(crate) fn parse_declarator(
    base_ty: C11Type,
    base_quals: Qualifiers,
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<(String, C11Type, Qualifiers, Range<usize>)> {
    let (name, ty, quals, span) = parse_declarator_impl(
        base_ty, base_quals, tokens, index, file, source_len, env, false,
    )?;
    reject_reserved_init_name(file, &name, span.clone())?;
    Ok((name, ty, quals, span))
}

/// D3 (r18-c97): struct/union member names live in their own namespace and
/// cannot collide with the reserved synthetic initializer function name, so
/// member declarators parse through the same grammar without the reserved
/// name check. File/block objects, typedefs, enum constants, functions and
/// parameters keep `parse_declarator` / `parse_param_declarator`.
pub(crate) fn parse_member_declarator(
    base_ty: C11Type,
    base_quals: Qualifiers,
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<(String, C11Type, Qualifiers, Range<usize>)> {
    parse_declarator_impl(
        base_ty, base_quals, tokens, index, file, source_len, env, false,
    )
}

pub(super) fn parse_param_declarator(
    base_ty: C11Type,
    base_quals: Qualifiers,
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<(String, C11Type, Qualifiers, Range<usize>)> {
    let (name, ty, quals, span) = parse_declarator_impl(
        base_ty, base_quals, tokens, index, file, source_len, env, true,
    )?;
    reject_reserved_init_name(file, &name, span.clone())?;
    Ok((name, ty, quals, span))
}

/// Function types model the function type as a function pointer; a `*`
/// over one (`callback_fn *fn` with `typedef int callback_fn(int);`)
/// denotes the function pointer itself in kernel usage, so the one
/// indirection collapses in the native profile instead of yielding
/// pointer-to-function-pointer. Only a function-type base collapses: a
/// pointer-to-function object keeps `Pointer{FuncPtr}` (W9M-4b, kernel
/// `__READ_ONCE(rhp->func)` -> `typeof(rhp->func) *`).
pub(crate) fn collapse_fn_ptr_base(ty: C11Type, base_fn_type: bool, env: &C11TypeEnv) -> C11Type {
    if base_fn_type && env.mode == CStandardMode::C11Native {
        if let C11Type::Pointer { target, .. } = &ty {
            if matches!(**target, C11Type::FuncPtr { .. }) {
                return (**target).clone();
            }
        }
    }
    ty
}

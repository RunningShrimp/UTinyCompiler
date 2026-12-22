//! Declaration mirroring for a `typeof(({ ... }))` block: the names the
//! block declares join the throwaway scope layer the operand's last
//! expression is typed in. Split out of `typeof_stmt_expr_fn.rs` to stay
//! within the 300-line file budget.

use super::*;

/// Mirrors the declarators of one block declaration into the throwaway
/// scope layer (`int a = 1, *p = &a;`, `typedef unsigned long ul;`). Best
/// effort: a declarator this parser cannot read ends the mirroring, the
/// operand only needs the names its last expression uses.
pub(super) fn register_declaration(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) {
    if kw_at(tokens, *index) == Some("auto_type") {
        register_auto_type_decl(tokens, index, file, source_len, env);
        return;
    }
    let mut is_typedef = false;
    while matches!(kw_at(tokens, *index), Some("typedef" | "extern")) {
        is_typedef |= kw_at(tokens, *index) == Some("typedef");
        *index += 1;
    }
    let saved_local = std::mem::replace(&mut env.parsing_local_decl, true);
    let parsed = parse_type_specifier_with_quals(tokens, index, file, source_len, env);
    env.parsing_local_decl = saved_local;
    let Ok((base, quals)) = parsed else {
        return;
    };
    let base_fn_type = env.specifier_is_fn_type;
    loop {
        let before = *index;
        env.specifier_is_fn_type = base_fn_type;
        let Ok((name, ty, out_quals, _)) =
            parse_declarator(base.clone(), quals, tokens, index, file, source_len, env)
        else {
            *index = before;
            return;
        };
        let fn_type = env.declarator_fn_type;
        if is_typedef {
            if let Some(scope) = env.local_typedef_scopes.last_mut() {
                scope.insert(
                    name,
                    TypedefBinding {
                        ty,
                        fn_type,
                        quals: out_quals,
                    },
                );
            }
        } else if let Some(scope) = env.local_type_scopes.last_mut() {
            scope.insert(name, ty);
        }
        if sym_at(tokens, *index) == Some("=") {
            *index += 1;
            skip_initializer(tokens, index);
        }
        if sym_at(tokens, *index) != Some(",") {
            return;
        }
        *index += 1;
    }
}

/// GNU `__auto_type name = expr;` inside a statement expression: the name's
/// type is the static type of the initializer expression (kernel min/max
/// macros inside `typeof(({ ... }))`).
fn register_auto_type_decl(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) {
    *index += 1; // `auto_type`
    let Some(Token {
        kind: TokenKind::Ident(name),
        ..
    }) = tokens.get(*index)
    else {
        return;
    };
    let name = name.clone();
    *index += 1;
    if sym_at(tokens, *index) != Some("=") {
        return;
    }
    *index += 1;
    let init_start = *index;
    skip_initializer(tokens, index);
    let init_end = *index;
    let mut probe = init_start;
    let Ok(ty) = crate::c11::parse_typeof_expr_fn::typeof_expr_typed(
        tokens, &mut probe, file, source_len, env, 0,
    ) else {
        return;
    };
    if probe == init_end
        && let Some(scope) = env.local_type_scopes.last_mut()
    {
        scope.insert(name, ty.ty);
    }
}

/// Skips the initializer after a consumed `=`: one balanced brace group, or
/// an assignment expression up to the `,` or `;` that ends the declarator.
/// Every token is stepped over, so the skip always advances.
fn skip_initializer(tokens: &[Token], index: &mut usize) {
    if sym_at(tokens, *index) == Some("{") {
        *index += 1;
        skip_balanced(tokens, index, "{", "}");
        return;
    }
    let mut depth = 0usize;
    while let Some(token) = tokens.get(*index) {
        let TokenKind::Symbol(s) = &token.kind else {
            *index += 1;
            continue;
        };
        match s.as_str() {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth = depth.saturating_sub(1),
            "," | ";" if depth == 0 => return,
            _ => {}
        }
        *index += 1;
    }
}

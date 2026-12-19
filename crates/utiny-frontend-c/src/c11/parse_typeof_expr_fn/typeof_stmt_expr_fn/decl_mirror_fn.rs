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
    let mut is_typedef = false;
    while matches!(kw_at(tokens, *index), Some("typedef" | "extern")) {
        is_typedef |= kw_at(tokens, *index) == Some("typedef");
        *index += 1;
    }
    let Ok((base, quals)) = parse_type_specifier_with_quals(tokens, index, file, source_len, env)
    else {
        return;
    };
    let base_fn_type = env.specifier_is_fn_type;
    loop {
        let before = *index;
        env.specifier_is_fn_type = base_fn_type;
        let Ok((name, ty, _, _)) =
            parse_declarator(base.clone(), quals, tokens, index, file, source_len, env)
        else {
            *index = before;
            return;
        };
        let fn_type = env.declarator_fn_type;
        if is_typedef {
            if let Some(scope) = env.local_typedef_scopes.last_mut() {
                scope.insert(name, TypedefBinding { ty, fn_type });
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

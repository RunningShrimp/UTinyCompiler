//! Shared helpers for `typeof(expr)` type synthesis: identifier lookup,
//! subscript/member access, binary combination and token utilities.

use super::*;
pub(super) fn ident_expr_type(env: &C11TypeEnv, name: &str) -> C11Type {
    for scope in env.local_type_scopes.iter().rev() {
        if let Some(ty) = scope.get(name) {
            return ty.clone();
        }
    }
    if let Some((ty, _)) = env.constexpr_vals.get(name) {
        return ty.clone();
    }
    if let Some((ty, _)) = env.enum_consts.get(name) {
        return ty.clone();
    }
    if let Some(ty) = env.global_var_types.get(name) {
        return ty.clone();
    }
    if let Some(ty) = env.typedefs.get(name) {
        return ty.clone();
    }
    C11Type::Int
}

pub(super) fn subscript_element_type(ty: &C11Type) -> C11Result<C11Type> {
    match ty {
        C11Type::Array(elem, _) => Ok((**elem).clone()),
        C11Type::Pointer { target, .. } => Ok((**target).clone()),
        _ => Err(c11_error(
            "",
            0..0,
            "E-C11-SYNTAX",
            "parse",
            "array/pointer access on wrong type in typeof(...)",
        )),
    }
}

pub(super) fn member_field_type(
    env: &C11TypeEnv,
    base: &C11Type,
    arrow: bool,
    name: &str,
) -> Option<C11Type> {
    let record = match base {
        C11Type::Pointer { target, .. } if arrow => Some(target.as_ref()),
        t if !arrow => Some(t),
        _ => None,
    }?;
    match record {
        C11Type::Struct(idx) => env
            .structs
            .get(*idx)?
            .fields
            .iter()
            .find(|field| field.name == name)
            .map(|field| field.ty.clone()),
        C11Type::Union(idx) => env
            .unions
            .get(*idx)?
            .fields
            .iter()
            .find(|(field, _)| field == name)
            .map(|(_, ty)| ty.clone()),
        _ => None,
    }
}

pub(super) fn combine_binary(left: C11Type, right: C11Type) -> C11Type {
    let is_ptrish = |ty: &C11Type| matches!(ty, C11Type::Pointer { .. } | C11Type::Array(..));
    if is_ptrish(&left) {
        return left;
    }
    if is_ptrish(&right) {
        return right;
    }
    if left == right { left } else { C11Type::Int }
}

pub(super) fn sym_at(tokens: &[Token], index: usize) -> Option<&str> {
    match tokens.get(index) {
        Some(Token {
            kind: TokenKind::Symbol(s),
            ..
        }) => Some(s.as_str()),
        _ => None,
    }
}

pub(super) fn binary_sym(tokens: &[Token], index: usize) -> Option<&str> {
    sym_at(tokens, index).filter(|s| {
        matches!(
            *s,
            "+" | "-"
                | "*"
                | "/"
                | "%"
                | "&"
                | "|"
                | "^"
                | "<<"
                | ">>"
                | "<"
                | ">"
                | "<="
                | ">="
                | "=="
                | "!="
                | "&&"
                | "||"
        )
    })
}

pub(super) fn starts_expr(token: Option<&Token>) -> bool {
    match token {
        Some(Token {
            kind:
                TokenKind::IntLit(_)
                | TokenKind::FloatLit(_)
                | TokenKind::CharLit(_)
                | TokenKind::Ident(_)
                | TokenKind::StringLit(_),
            ..
        }) => true,
        Some(Token {
            kind: TokenKind::Symbol(s),
            ..
        }) => s == "(",
        Some(Token {
            kind: TokenKind::Keyword(k),
            ..
        }) => k == "sizeof",
        _ => false,
    }
}

pub(super) fn skip_balanced(tokens: &[Token], index: &mut usize, open: &str, close: &str) {
    let mut depth = 0usize;
    while *index < tokens.len() {
        let sym = sym_at(tokens, *index);
        if sym == Some(open) {
            depth += 1;
        } else if sym == Some(close) {
            depth -= 1;
            if depth == 0 {
                *index += 1;
                return;
            }
        }
        *index += 1;
    }
}

pub(super) fn span_at(tokens: &[Token], index: usize, source_len: usize) -> Range<usize> {
    tokens
        .get(index)
        .map(|t| t.span.clone())
        .unwrap_or(source_len..source_len)
}

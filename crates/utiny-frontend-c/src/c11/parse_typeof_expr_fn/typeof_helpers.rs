//! Shared helpers for `typeof(expr)` type synthesis: identifier lookup,
//! subscript/member access, binary combination and token utilities.

use super::*;
use crate::c11::choose_expr_arg_range;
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
    if let Some(ty) = env.fn_signatures.get(name) {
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
        // `*fp` / `fp[0]` on pointer-to-function yield the function type,
        // which this model carries as `FuncPtr` (kernel static_call:
        // `extern typeof(*gp) g2;`).
        C11Type::FuncPtr { .. } => Ok(ty.clone()),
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

/// Skips a balanced `open ... close` group. Both call sites consume the
/// opening token before calling, so the scan starts one token past `open`
/// with depth 1; a stray `close` at the start would otherwise underflow.
pub(super) fn skip_balanced(tokens: &[Token], index: &mut usize, open: &str, close: &str) {
    let mut depth = 1usize;
    while *index < tokens.len() {
        let sym = sym_at(tokens, *index);
        if sym == Some(open) {
            depth += 1;
        } else if sym == Some(close) {
            if depth == 0 {
                // A close without a matching open (malformed input
                // reaching the typeof synthesizer; the real-kernel TU
                // probe rp5-arch_x86_events_amd_lbr.o.json panicked on
                // the 30eebdb baseline here: `attempt to subtract with
                // overflow` at this line): stop at the stray close
                // instead of underflowing, so the caller reports a
                // clean diagnostic instead of crashing.
                return;
            }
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

/// `__builtin_choose_expr(c, a, b)` (GNU) as a `typeof(...)` operand:
/// evaluates the constant condition and synthesizes the selected
/// branch's type (linux/syscalls.h `__SC_LONG` widening).
pub(super) fn typeof_expr_choose_expr(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    depth: usize,
) -> C11Result<C11Type> {
    expect_slice_sym(tokens, index, "(", file, source_len)?;
    let cond = parse_const_i128(tokens, index, file, source_len, env)?;
    expect_slice_sym(tokens, index, ",", file, source_len)?;
    let then_range = choose_expr_arg_range(tokens, index, file, source_len)?;
    expect_slice_sym(tokens, index, ",", file, source_len)?;
    let else_range = choose_expr_arg_range(tokens, index, file, source_len)?;
    expect_slice_sym(tokens, index, ")", file, source_len)?;
    let (start, _) = if cond != 0 { then_range } else { else_range };
    // The inner `)` is already consumed above; parse the selected branch
    // from its own range, then resume right after the whole call.
    let resume = *index;
    *index = start;
    let ty = super::typeof_expr_type(tokens, index, file, source_len, env, depth + 1)?;
    *index = resume;
    Ok(ty)
}

pub(super) fn typeof_expr_paren(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    depth: usize,
) -> C11Result<C11Type> {
    *index += 1; // opening paren
    let save = *index;
    if is_type_specifier_start(tokens.get(*index), env) {
        let parsed = parse_type_specifier_with_quals(tokens, index, file, source_len, env)
            .ok()
            .and_then(|(base, quals)| {
                parse_pointer_stars(base, quals, tokens, index, file, env).ok()
            })
            .and_then(|(ty, _)| {
                parse_array_suffixes(ty, tokens, index, file, source_len, env).ok()
            });
        match parsed {
            Some(ty) if sym_at(tokens, *index) == Some(")") => {
                *index += 1; // cast close paren
                if starts_expr(tokens.get(*index)) {
                    let _ = typeof_expr_type(tokens, index, file, source_len, env, depth + 1)?;
                }
                return Ok(ty);
            }
            _ => *index = save, // not a cast after all: rewind and parse as expression
        }
    }
    let inner = typeof_expr_type(tokens, index, file, source_len, env, depth + 1)?;
    if sym_at(tokens, *index) == Some(")") {
        *index += 1;
    }
    Ok(inner)
}

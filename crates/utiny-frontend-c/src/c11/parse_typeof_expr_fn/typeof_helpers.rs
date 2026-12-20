//! Shared helpers for `typeof(expr)` type synthesis: identifier lookup,
//! subscript/member access, binary combination and token utilities.

use super::*;
use crate::c11::choose_expr_arg_range;
/// Resolves the declared type of an identifier operand, or `None` when the
/// name is undeclared: the caller reports `E-C11-DECLARATION` at the token
/// instead of the former silent `int` fallback (W5-C).
pub(super) fn ident_expr_type(env: &C11TypeEnv, name: &str) -> Option<C11Type> {
    for scope in env.local_type_scopes.iter().rev() {
        if let Some(ty) = scope.get(name) {
            return Some(ty.clone());
        }
    }
    if let Some((ty, _)) = env.constexpr_vals.get(name) {
        return Some(ty.clone());
    }
    if let Some((ty, _)) = env.enum_consts.get(name) {
        return Some(ty.clone());
    }
    if let Some(ty) = env.global_var_types.get(name) {
        return Some(ty.clone());
    }
    if let Some(ty) = env.fn_signatures.get(name) {
        return Some(ty.clone());
    }
    if let Some(binding) = env.typedefs.get(name) {
        return Some(binding.ty.clone());
    }
    None
}

/// True when `ident_expr_type` resolves the name through `fn_signatures`
/// (a function designator, i.e. a function type) rather than an object: the
/// same precedence order as `ident_expr_type` (W9M-4b).
pub(super) fn ident_is_function(env: &C11TypeEnv, name: &str) -> bool {
    let object = env
        .local_type_scopes
        .iter()
        .rev()
        .any(|scope| scope.contains_key(name))
        || env.constexpr_vals.contains_key(name)
        || env.enum_consts.contains_key(name)
        || env.global_var_types.contains_key(name);
    !object && env.fn_signatures.contains_key(name)
}

pub(super) fn assignment_sym(tokens: &[Token], index: usize) -> Option<&str> {
    sym_at(tokens, index).filter(|s| {
        matches!(
            *s,
            "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "<<=" | ">>=" | "&=" | "|=" | "^="
        )
    })
}

pub(super) fn subscript_element_type(ty: &C11Type) -> C11Result<C11Type> {
    match ty.strip_aligned() {
        C11Type::Array(elem, _) | C11Type::IncompleteArray(elem) | C11Type::Vla(elem) => {
            Ok((**elem).clone())
        }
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
            .map(|field| field.ty.clone())
            .or_else(|| flex_member_array_ty(env, *idx, name))
            .or_else(|| promoted_member_ty(env, false, *idx, name)),
        C11Type::Union(idx) => env
            .unions
            .get(*idx)?
            .fields
            .iter()
            .find(|(field, _)| field == name)
            .map(|(_, ty)| ty.clone())
            .or_else(|| promoted_member_ty(env, true, *idx, name)),
        _ => None,
    }
}

/// Member type injected by anonymous struct/union members (C11
/// 6.7.2.1p13-15): reuses the shared `collect_member_paths` recursion — the
/// same promoted lookup as ordinary member access, `offsetof` (K-62) and
/// `_Generic` — so `typeof(p->q)` names the type the expression `p->q`
/// already has. An ambiguous injected name (C11 6.7.2.1p17) resolves to
/// `None`, keeping the caller's unknown-member diagnostic instead of
/// silently folding the first match (the same rule `offsetof_segment`
/// applies; ambiguity is rejected at the aggregate definition).
fn promoted_member_ty(
    env: &C11TypeEnv,
    is_union: bool,
    agg_id: usize,
    name: &str,
) -> Option<C11Type> {
    let mut paths = Vec::new();
    env.collect_member_paths(is_union, agg_id, name, &mut paths);
    if paths.len() != 1 {
        return None;
    }
    paths
        .pop()
        .and_then(|path| path.last().map(|step| step.3.clone()))
}

/// Flexible array members are registered in `flex_member` instead of the
/// field list; their declared shape is the zero-length array type (C11
/// 6.7.2.1p18), which `typeof(p->member)` / `typeof(&p->member[0])` must
/// still see (W5-C: the kernel struct_size/__must_be_array chains).
pub(super) fn flex_member_array_ty(env: &C11TypeEnv, sid: usize, name: &str) -> Option<C11Type> {
    let (flex_name, fty, _) = env.structs[sid].flex_member.as_ref()?;
    if flex_name != name {
        return None;
    }
    Some(match fty {
        C11Type::Array(..) => fty.clone(),
        other => C11Type::Array(Box::new(other.clone()), 0),
    })
}

pub(super) fn combine_binary(op: &str, left: C11Type, right: C11Type) -> C11Type {
    let decay = |ty: &C11Type| -> C11Type {
        match ty.strip_aligned() {
            C11Type::Array(elem, _) | C11Type::IncompleteArray(elem) | C11Type::Vla(elem) => {
                C11Type::Pointer {
                    target: elem.clone(),
                    quals: Qualifiers::default(),
                }
            }
            _ => ty.clone(),
        }
    };
    let is_ptr = |ty: &C11Type| {
        matches!(
            ty.strip_aligned(),
            C11Type::Pointer { .. }
                | C11Type::Array(..)
                | C11Type::IncompleteArray(_)
                | C11Type::Vla(_)
                | C11Type::FuncPtr { .. }
        )
    };
    match op {
        "==" | "!=" | "<" | "<=" | ">" | ">=" | "&&" | "||" => C11Type::Int,
        "-" if is_ptr(&left) && is_ptr(&right) => C11Type::Long,
        "+" if is_ptr(&left) && right.is_integer() => decay(&left),
        "+" if is_ptr(&right) && left.is_integer() => decay(&right),
        "-" if is_ptr(&left) && right.is_integer() => decay(&left),
        _ if left == right => left,
        _ if is_ptr(&left) => decay(&left),
        _ if is_ptr(&right) => decay(&right),
        _ => C11Type::Int,
    }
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
                | TokenKind::StringLit(_)
                | TokenKind::WideStringLit(_),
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
    // The opening bracket is already consumed by the caller: the scan starts
    // one level deep, so the matching close ends the skip and a stray close
    // can never underflow the usize depth (W5-C: `typeof(&arr[0])` panicked).
    let mut depth = 1usize;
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
) -> C11Result<SynthTy> {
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
    let ty = super::typeof_expr_typed(tokens, index, file, source_len, env, depth + 1)?;
    *index = resume;
    Ok(ty)
}

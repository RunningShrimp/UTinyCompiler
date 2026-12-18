//! Shared `__builtin_offsetof(TYPE, member-designator)` walker: `name`,
//! `name[const-expr]` and `.name` chains (C11 7.19). Used by the
//! constant-expression parser and by the function-body hook so both
//! contexts share segment semantics: anonymous struct/union promotion
//! (C11 6.7.2.1p13-16), flexible array members (C11 6.7.2.1p18) and the
//! bit-field rejection. Subscript steps stride by the array element size.

use super::*;

/// Everything the designator walker needs from its callers: the token
/// stream position, source identity, and the designator base type.
pub(in crate::c11) struct OffsetofWalk<'a> {
    pub(in crate::c11) env: &'a mut C11TypeEnv,
    pub(in crate::c11) tokens: &'a [Token],
    pub(in crate::c11) index: &'a mut usize,
    pub(in crate::c11) file: &'a str,
    pub(in crate::c11) source_len: usize,
    pub(in crate::c11) kw_span: Range<usize>,
    pub(in crate::c11) ty: &'a C11Type,
}

/// Walks and folds the member designator starting at its first `name`
/// (already consumed from `tokens`); stops before the closing `)`. Out of
/// bounds and negative subscripts are accepted with wrap-around arithmetic
/// (clang 21.1.8 `-std=gnu11` x86_64 2026-12-18: rc=0, values measured).
pub(in crate::c11) fn parse_offsetof_designator(
    walk: &mut OffsetofWalk<'_>,
    first_name: &str,
    first_span: Range<usize>,
) -> C11Result<i128> {
    let (first_off, first_ty) = fold_segment(walk.env, walk.ty, first_name, walk.file, first_span)?;
    let mut cur = first_off;
    let mut designator = first_ty;
    while let Some(Token {
        kind: step_kind,
        span: step_span,
        ..
    }) = walk.tokens.get(*walk.index)
    {
        match step_kind {
            TokenKind::Symbol(s) if s == "[" => {
                let lb_span = step_span.clone();
                *walk.index += 1;
                let idx = parse_const_i128(
                    walk.tokens,
                    walk.index,
                    walk.file,
                    walk.source_len,
                    walk.env,
                )?;
                expect_slice_sym(walk.tokens, walk.index, "]", walk.file, walk.source_len)?;
                // A subscript needs an array designator (clang 21.1.8
                // 2026-12-18: "offsetof requires array type, 'int'
                // invalid", rc=1).
                if !matches!(designator, C11Type::Array(..) | C11Type::Vla(..)) {
                    return Err(c11_error(
                        walk.file,
                        lb_span,
                        "E-TYPE-STRUCT-FIELD",
                        "type_check",
                        "offsetof subscript designator requires an array type",
                    ));
                }
                // The subscript strides by the array element size (C11 7.19
                // member-designator arithmetic), not by the alignment.
                let elem = array_element(&designator);
                let (elem_size, _) = walk.env.size_and_align(&elem).ok_or_else(|| {
                    c11_error(
                        walk.file,
                        step_span.clone(),
                        "E-TYPE-INCOMPLETE",
                        "type_check",
                        "offsetof array element is incomplete",
                    )
                })?;
                let stride = (idx as u64).wrapping_mul(elem_size);
                cur = cur.wrapping_add(stride as i128);
                designator = elem;
            }
            TokenKind::Symbol(s) if s == "." => {
                *walk.index += 1;
                let Some(Token {
                    kind: TokenKind::Ident(next),
                    span: next_span,
                    ..
                }) = walk.tokens.get(*walk.index)
                else {
                    return Err(c11_error(
                        walk.file,
                        walk.kw_span.clone(),
                        "E-C11-SYNTAX",
                        "parse",
                        "expected member name after '.' in __builtin_offsetof",
                    ));
                };
                let name = next.clone();
                let span = next_span.clone();
                *walk.index += 1;
                let (seg_off, seg_ty) =
                    fold_segment(walk.env, &designator, &name, walk.file, span)?;
                cur += seg_off;
                designator = seg_ty;
            }
            _ => break,
        }
    }
    Ok(cur)
}

/// Byte offset and type of one named designator segment inside `ty`,
/// resolved with the shared fold (anonymous promotion, union steps at zero,
/// flexible array members — including behind anonymous chains — and
/// bit-fields rejected). Failure keeps the `E-TYPE-STRUCT-FIELD` contract
/// but points at the real trigger token; an ambiguous injected name (C11
/// 6.7.2.1p17) is reported instead of silently folding the first match.
fn fold_segment(
    env: &C11TypeEnv,
    ty: &C11Type,
    name: &str,
    file: &str,
    span: std::ops::Range<usize>,
) -> C11Result<(i128, C11Type)> {
    if let Some((off, member_ty)) = env.offsetof_segment(ty, name) {
        return Ok((off as i128, member_ty));
    }
    let msg = if env.member_ambiguous(ty, name) {
        format!("member '{name}' is ambiguous: redeclared through anonymous struct/union members")
    } else {
        match ty {
            C11Type::Union(_) => "union has no member for __builtin_offsetof".to_owned(),
            C11Type::Struct(_) => "struct has no member for __builtin_offsetof".to_owned(),
            _ => "__builtin_offsetof requires a struct or union type".to_owned(),
        }
    };
    Err(c11_error(
        file,
        span,
        "E-TYPE-STRUCT-FIELD",
        "type_check",
        msg,
    ))
}

/// Element type of an array designator step; non-array types pass through
/// unchanged.
fn array_element(ty: &C11Type) -> C11Type {
    match ty {
        C11Type::Array(elem, _) => (**elem).clone(),
        C11Type::Vla(elem) => (**elem).clone(),
        other => other.clone(),
    }
}

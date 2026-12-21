//! Shared `__builtin_offsetof(TYPE, member-designator)` walker: `name`,
//! `name[const-expr]` and `.name` chains (C11 7.19). Used by the
//! constant-expression parser and by the function-body hook so both
//! contexts share segment semantics: anonymous struct/union promotion
//! (C11 6.7.2.1p13-16), flexible array members (C11 6.7.2.1p18) and the
//! bit-field rejection. Subscript steps stride by the array element size.
//! The walker consumes the brackets of a subscript but leaves the index to
//! its caller: a constant in constant contexts, any integer expression in
//! a function body (GNU extension, kernel rbtree_latch.h:72, W9L-C3).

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

/// One designator step after the first `name`.
pub(in crate::c11) enum OffsetofStep {
    /// `.name`: the segment's byte offset and the member's type.
    Member { off: u64, ty: C11Type },
    /// `[` ... `]` with the brackets consumed: the token range of the
    /// index expression, the element type and its size.
    Subscript {
        inner: Range<usize>,
        elem: C11Type,
        elem_size: u64,
    },
}

impl OffsetofWalk<'_> {
    /// Takes the step at the cursor, leaving it before the closing `)`;
    /// `None` ends the designator. The subscript index is evaluated by the
    /// caller; out of bounds and negative constants are accepted with
    /// wrap-around arithmetic (clang 21.1.8 `-std=gnu11` x86_64
    /// 2026-12-18: rc=0, values measured).
    pub(in crate::c11) fn next_step(
        &mut self,
        designator: &C11Type,
    ) -> C11Result<Option<OffsetofStep>> {
        let Some(Token {
            kind: step_kind,
            span: step_span,
            ..
        }) = self.tokens.get(*self.index)
        else {
            return Ok(None);
        };
        match step_kind {
            TokenKind::Symbol(s) if s == "[" => {
                let inner_start = *self.index + 1;
                crate::c11::parse_fn_param_list_fn::skip_balanced_bracket_group(
                    self.tokens,
                    self.index,
                    self.file,
                    self.source_len,
                )?;
                let inner = inner_start..*self.index - 1;
                // A subscript needs an array designator (clang 21.1.8
                // 2026-12-18: "offsetof requires array type, 'int'
                // invalid", rc=1).
                if !matches!(designator, C11Type::Array(..) | C11Type::Vla(..)) {
                    return Err(c11_error(
                        self.file,
                        step_span.clone(),
                        "E-TYPE-STRUCT-FIELD",
                        "type_check",
                        "offsetof subscript designator requires an array type",
                    ));
                }
                // The subscript strides by the array element size (C11 7.19
                // member-designator arithmetic), not by the alignment.
                let elem = array_element(designator);
                let (elem_size, _) = self.env.size_and_align(&elem).ok_or_else(|| {
                    c11_error(
                        self.file,
                        step_span.clone(),
                        "E-TYPE-INCOMPLETE",
                        "type_check",
                        "offsetof array element is incomplete",
                    )
                })?;
                Ok(Some(OffsetofStep::Subscript {
                    inner,
                    elem,
                    elem_size,
                }))
            }
            TokenKind::Symbol(s) if s == "." => {
                *self.index += 1;
                let Some(Token {
                    kind: TokenKind::Ident(next),
                    span: next_span,
                    ..
                }) = self.tokens.get(*self.index)
                else {
                    return Err(c11_error(
                        self.file,
                        self.kw_span.clone(),
                        "E-C11-SYNTAX",
                        "parse",
                        "expected member name after '.' in __builtin_offsetof",
                    ));
                };
                let name = next.clone();
                let span = next_span.clone();
                *self.index += 1;
                let (seg_off, seg_ty) =
                    fold_offsetof_segment(self.env, designator, &name, self.file, span)?;
                Ok(Some(OffsetofStep::Member {
                    off: seg_off as u64,
                    ty: seg_ty,
                }))
            }
            _ => Ok(None),
        }
    }
}

/// Walks and folds the member designator starting at its first `name`
/// (already consumed from `tokens`); stops before the closing `)`.
pub(in crate::c11) fn parse_offsetof_designator(
    walk: &mut OffsetofWalk<'_>,
    first_name: &str,
    first_span: Range<usize>,
) -> C11Result<i128> {
    let (first_off, first_ty) =
        fold_offsetof_segment(walk.env, walk.ty, first_name, walk.file, first_span)?;
    let mut cur = first_off;
    let mut designator = first_ty;
    while let Some(step) = walk.next_step(&designator)? {
        match step {
            OffsetofStep::Member { off, ty } => {
                cur = cur.wrapping_add(off as i128);
                designator = ty;
            }
            OffsetofStep::Subscript {
                inner,
                elem,
                elem_size,
            } => {
                let idx = const_subscript_index(
                    walk.tokens,
                    inner,
                    walk.file,
                    walk.source_len,
                    walk.env,
                )?;
                cur = cur.wrapping_add((idx as u64).wrapping_mul(elem_size) as i128);
                designator = elem;
            }
        }
    }
    Ok(cur)
}

/// Walks and validates the member designator in a type-only context
/// (`typeof(__builtin_offsetof(...))`): named segments and non-array
/// subscripts keep their shared diagnostics, while a `[...]` step only
/// checks the designator is an array with a complete element type (the
/// index is unevaluated and need not be an integer constant, kernel
/// `fs/readdir.c:25` `typeof(offsetof(T, flex[i]))`).
pub(in crate::c11) fn validate_offsetof_designator(
    walk: &mut OffsetofWalk<'_>,
    first_name: &str,
    first_span: Range<usize>,
) -> C11Result<()> {
    let (_, mut designator) =
        fold_offsetof_segment(walk.env, walk.ty, first_name, walk.file, first_span)?;
    while let Some(step) = walk.next_step(&designator)? {
        designator = match step {
            OffsetofStep::Member { ty, .. } => ty,
            OffsetofStep::Subscript { inner, elem, .. } => {
                if inner.is_empty() {
                    return Err(c11_error(
                        walk.file,
                        walk.kw_span.clone(),
                        "E-C11-SYNTAX",
                        "parse",
                        "expected expression in offsetof subscript",
                    ));
                }
                elem
            }
        };
    }
    Ok(())
}

/// The index of a subscript step as an integer constant over the step's
/// own token range (constant contexts; the function-body hook tries it
/// before falling back to a run-time index).
pub(in crate::c11) fn const_subscript_index(
    tokens: &[Token],
    inner: Range<usize>,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<i128> {
    let toks = &tokens[inner];
    let mut index = 0usize;
    let idx = parse_const_i128(toks, &mut index, file, source_len, env)?;
    if index != toks.len() {
        let span = toks[index].span.clone();
        return Err(c11_error(
            file,
            span,
            "E-C11-SYNTAX",
            "parse",
            "expected symbol ]",
        ));
    }
    Ok(idx)
}

/// Byte offset and type of one named designator segment inside `ty`,
/// resolved with the shared fold (anonymous promotion, union steps at zero,
/// flexible array members — including behind anonymous chains — and
/// bit-fields rejected). Failure keeps the `E-TYPE-STRUCT-FIELD` contract
/// but points at the real trigger token; an ambiguous injected name (C11
/// 6.7.2.1p17) is reported instead of silently folding the first match.
pub(in crate::c11) fn fold_offsetof_segment(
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

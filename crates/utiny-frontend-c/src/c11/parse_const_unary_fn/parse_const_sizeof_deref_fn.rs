//! Constant-expression `sizeof` operands beyond the type-name form: the
//! `sizeof(IDENT)` fold (moved from `parse_const_unary_fn.rs` to keep the
//! dispatcher within its layout budget) and, for `c11-native/0.5`, the
//! `sizeof(*E)` pointee inference needed by the kernel `__is_constexpr`
//! idiom (`sizeof(int) == sizeof(*(8 ? ((void*)((long)(x) * 0l)) :
//! (int*)8))`). The operand is never evaluated; only cast shapes, parens and
//! ternaries are recognized, with the C11 6.5.15 null-pointer-constant rule
//! deciding between ternary branches.

use super::parse_const_builtins_fn::span_at;
use super::*;

/// Folds the constant-expression form `sizeof(IDENT)` / `alignof(IDENT)`
/// (C11 6.5.3.4) against the body parser's local-type mirror. Only the simple
/// identifier operand is supported here; `sizeof` of a general expression is
/// evaluated by the expression lowering path instead.
#[allow(clippy::too_many_arguments)]
pub(super) fn parse_const_sizeof_expr_operand(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    sp: &Range<usize>,
    label: &str,
    want_align: bool,
) -> C11Result<i128> {
    let (name, span) = match tokens.get(*index) {
        Some(Token {
            kind: TokenKind::Ident(name),
            span,
        }) => (name.clone(), span.clone()),
        _ => {
            return Err(c11_error(
                file,
                sp.clone(),
                "E-C11-SYNTAX",
                "parse",
                format!("expected type name or declared identifier after {label}("),
            ));
        }
    };
    *index += 1;
    let ty = env.local_type(&name).ok_or_else(|| {
        c11_error(
            file,
            span,
            "E-C11-DECLARATION",
            "type_check",
            format!("unknown identifier {name} in {label}"),
        )
    })?;
    let (sz, al) = env.size_and_align(&ty).ok_or_else(|| {
        c11_error(
            file,
            sp.clone(),
            "E-TYPE-INCOMPLETE",
            "type_check",
            format!("cannot apply {label} to incomplete type"),
        )
    })?;
    expect_slice_sym(tokens, index, ")", file, source_len)?;
    Ok(i128::from(if want_align { al } else { sz }))
}

/// `sizeof(*E)` for the native profile: infers E's pointee type without
/// evaluating it and returns the byte size. A declared pointer variable
/// resolves directly; unknown shapes keep a syntax diagnostic.
pub(super) fn parse_const_sizeof_deref(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    sp: &Range<usize>,
) -> C11Result<i128> {
    *index += 1; // '*'
    if let Some(Token {
        kind: TokenKind::Ident(name),
        span,
    }) = tokens.get(*index)
    {
        let name = name.clone();
        let ty = env
            .local_type(&name)
            .or_else(|| env.global_var_types.get(&name).cloned());
        if let Some(C11Type::Pointer { target, .. }) = ty {
            *index += 1;
            expect_slice_sym(tokens, index, ")", file, source_len)?;
            let (sz, _) = env.size_and_align(&target).ok_or_else(|| {
                c11_error(
                    file,
                    sp.clone(),
                    "E-TYPE-INCOMPLETE",
                    "type_check",
                    "cannot apply sizeof to incomplete type",
                )
            })?;
            return Ok(i128::from(sz));
        }
        let _ = span;
    }
    let Some(target) = parse_deref_target(tokens, index, file, source_len, env, 0)? else {
        return Err(c11_error(
            file,
            sp.clone(),
            "E-C11-SYNTAX",
            "parse",
            "unsupported sizeof(*expression) operand in constant expression",
        ));
    };
    expect_slice_sym(tokens, index, ")", file, source_len)?;
    let (sz, _) = env.size_and_align(&target).ok_or_else(|| {
        c11_error(
            file,
            sp.clone(),
            "E-TYPE-INCOMPLETE",
            "type_check",
            "cannot apply sizeof to incomplete type",
        )
    })?;
    Ok(i128::from(sz))
}

/// Inferred pointee shape of `*E`: `target` when a concrete pointee type is
/// known, plus whether E folds to a null pointer constant (the C11 6.5.15
/// ternary tie-breaker; `(T*)0` and constant-zero casts are NPCs).
#[derive(Debug, Clone)]
struct PtrShape {
    target: Option<C11Type>,
    is_null_const: bool,
}

const MAX_DEREF_SHAPE_DEPTH: usize = 8;

fn unknown_shape() -> PtrShape {
    PtrShape {
        target: None,
        is_null_const: false,
    }
}

fn parse_deref_target(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    depth: usize,
) -> C11Result<Option<C11Type>> {
    if depth > MAX_DEREF_SHAPE_DEPTH {
        return Ok(None);
    }
    let shape = parse_ptr_shape(tokens, index, file, source_len, env, depth)?;
    Ok(shape.target)
}

fn parse_ptr_shape(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    depth: usize,
) -> C11Result<PtrShape> {
    if depth > MAX_DEREF_SHAPE_DEPTH {
        return Ok(unknown_shape());
    }
    match tokens.get(*index).map(|t| t.kind.clone()) {
        Some(TokenKind::Symbol(s)) if s == "(" => {
            parse_paren_or_cast_shape(tokens, index, file, source_len, env, depth)
        }
        _ => parse_ternary_shape(tokens, index, file, source_len, env, depth),
    }
}

/// Ternary `c ? A : B`: balance-scans the condition (never evaluated), then
/// merges the two branch shapes. Any other token shape is unknown.
fn parse_ternary_shape(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    depth: usize,
) -> C11Result<PtrShape> {
    let Some(qmark) = scan_depth0_sym(tokens, *index, "?") else {
        return Ok(unknown_shape());
    };
    *index = qmark + 1;
    let a = parse_ptr_shape(tokens, index, file, source_len, env, depth + 1)?;
    expect_slice_sym(tokens, index, ":", file, source_len)?;
    let b = parse_ptr_shape(tokens, index, file, source_len, env, depth + 1)?;
    Ok(merge_branches(a, b))
}

/// `(T *)operand` cast (the only cast shape with a known pointee) or a
/// parenthesized expression. The operand is never evaluated: a failed fold
/// re-aligns the index to the enclosing branch boundary.
fn parse_paren_or_cast_shape(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    depth: usize,
) -> C11Result<PtrShape> {
    *index += 1; // '('
    if is_type_specifier_start(tokens.get(*index), env) {
        let (base, quals) = parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
        let (ty, _) = parse_pointer_stars(base, quals, tokens, index, file, env)?;
        expect_slice_sym(tokens, index, ")", file, source_len)?;
        let pointee = match &ty {
            C11Type::Pointer { target, .. } => (**target).clone(),
            _ => {
                return Err(c11_error(
                    file,
                    span_at(tokens, *index, source_len),
                    "E-C11-SYNTAX",
                    "parse",
                    "unsupported cast in constant sizeof(*expression)",
                ));
            }
        };
        // A cast whose operand folds to constant 0 is a null pointer
        // constant (C11 6.3.2.3p3): in a ternary it yields the branch type.
        let saved = *index;
        let is_npc = match parse_const_i128(tokens, index, file, source_len, env) {
            Ok(v) => v == 0,
            Err(_) => {
                *index = scan_branch_end(tokens, saved);
                false
            }
        };
        return Ok(PtrShape {
            target: Some(pointee),
            is_null_const: is_npc,
        });
    }
    let inner = parse_ptr_shape(tokens, index, file, source_len, env, depth + 1)?;
    expect_slice_sym(tokens, index, ")", file, source_len)?;
    Ok(inner)
}

/// C11 6.5.15: a null-pointer-constant branch yields the other branch's
/// type; a void-pointer branch paired with an object-pointer branch yields
/// void (sizeof 1 — the non-constant `__is_constexpr` arm).
fn merge_branches(a: PtrShape, b: PtrShape) -> PtrShape {
    if a.is_null_const != b.is_null_const {
        return if a.is_null_const { b } else { a };
    }
    if a.is_null_const {
        return PtrShape {
            target: a.target.or(b.target),
            is_null_const: true,
        };
    }
    match (a.target, b.target) {
        (Some(x), Some(y)) if x == y => PtrShape {
            target: Some(x),
            is_null_const: false,
        },
        (Some(C11Type::Void), _) | (_, Some(C11Type::Void)) => PtrShape {
            target: Some(C11Type::Void),
            is_null_const: false,
        },
        _ => unknown_shape(),
    }
}

/// Index of the first depth-0 occurrence of `sym` at/after `from` (stops at
/// a depth-0 `)` or `,` without matching), if any.
fn scan_depth0_sym(tokens: &[Token], from: usize, sym: &str) -> Option<usize> {
    let mut depth = 0i32;
    let mut i = from;
    while let Some(t) = tokens.get(i) {
        let TokenKind::Symbol(s) = &t.kind else {
            i += 1;
            continue;
        };
        if depth == 0 {
            if s == sym {
                return Some(i);
            }
            if s == ")" || s == "," {
                return None;
            }
        }
        match s.as_str() {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    None
}

/// First depth-0 branch boundary (`:` / `)` / `,`) at/after `from`; the end
/// of the token slice when none matches.
fn scan_branch_end(tokens: &[Token], from: usize) -> usize {
    let mut depth = 0i32;
    let mut i = from;
    while let Some(t) = tokens.get(i) {
        let TokenKind::Symbol(s) = &t.kind else {
            i += 1;
            continue;
        };
        if depth == 0 && (s == ":" || s == ")" || s == ",") {
            return i;
        }
        match s.as_str() {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    tokens.len()
}

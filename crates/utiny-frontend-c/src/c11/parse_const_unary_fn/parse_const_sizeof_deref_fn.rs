//! Constant-expression `sizeof` operands beyond the type-name form: the
//! `sizeof(IDENT)` fold lives in `parse_const_u64_fn.rs` (K-14 split); this
//! file adds, for `c11-native/0.5`, the `sizeof(*E)` pointee inference
//! needed by the kernel `__is_constexpr` idiom (`sizeof(int) ==
//! sizeof(*(8 ? ((void*)((long)(x) * 0l)) : (int*)8))`). The operand is
//! never evaluated. Casts, parentheses and ternaries are recognized here,
//! with the C11 6.5.15 null-pointer-constant rule deciding between ternary
//! branches; every other operand is typed by the shared unevaluated
//! expression typer (`sizeof_deref_expr_type_fn.rs`, W9-H2).

use super::parse_const_builtins_fn::span_at;
use super::*;

/// `sizeof(*E)` for the native profile: infers E's pointee type without
/// evaluating it and returns the byte size (K-14 typed convention:
/// `sizeof` yields unsigned 64-bit). A shape this grammar does not
/// recognize goes to the shared expression typer, unless a ternary is
/// involved: that typer takes the then-branch type, which is not the
/// C11 6.5.15 result type as soon as one branch is a null pointer constant,
/// so an unfinished ternary keeps a syntax diagnostic.
pub(super) fn parse_const_sizeof_deref(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    sp: &Range<usize>,
) -> C11Result<ConstVal> {
    *index += 1; // '*'
    let operand_at = *index;
    let shape = parse_ptr_shape(tokens, index, file, source_len, env, 0)?;
    let target = match shape.target {
        Some(target) => target,
        None if shape.saw_ternary => return Err(unsupported_operand(file, sp)),
        None => {
            *index = operand_at;
            return sizeof_deref_by_expr_type(tokens, index, file, source_len, env, sp);
        }
    };
    expect_slice_sym(tokens, index, ")", file, source_len)?;
    pointee_size(file, sp, env, &target)
}

/// Byte size of a `sizeof(*E)` pointee. GNU `sizeof(void) == 1`: the
/// non-constant `__is_constexpr` arm reaches this with a void pointee —
/// `*(8 ? (void *)(expr) : (int *)8)` where `expr` folds to neither
/// null-pointer-constant nor ICE — and the kernel idiom needs the fold to
/// yield 1 instead of an incomplete-type error (clang 21.1.8 measures
/// `sizeof(*(void *)) == 1` under `-std=gnu11` and `-std=c11` alike,
/// 2026-12-19, W9-E).
pub(super) fn pointee_size(
    file: &str,
    sp: &Range<usize>,
    env: &C11TypeEnv,
    target: &C11Type,
) -> C11Result<ConstVal> {
    let sz = if matches!(target, C11Type::Void) {
        1
    } else {
        env.size_and_align(target)
            .map(|(sz, _)| sz)
            .ok_or_else(|| incomplete_err(file, sp))?
    };
    Ok(ConstVal::new(i128::from(sz), 64, true))
}

pub(super) fn unsupported_operand(file: &str, sp: &Range<usize>) -> Box<Diagnostic> {
    c11_error(
        file,
        sp.clone(),
        "E-C11-SYNTAX",
        "parse",
        "unsupported sizeof(*expression) operand in constant expression",
    )
}

fn incomplete_err(file: &str, sp: &Range<usize>) -> Box<Diagnostic> {
    c11_error(
        file,
        sp.clone(),
        "E-TYPE-INCOMPLETE",
        "type_check",
        "cannot apply sizeof to incomplete type",
    )
}

/// Inferred pointee shape of `*E`: `target` when a concrete pointee type is
/// known, plus whether E folds to a null pointer constant (the C11 6.5.15
/// ternary tie-breaker; `(T*)0` and constant-zero casts are NPCs).
/// `saw_ternary` marks a shape a ternary contributed to without a result.
#[derive(Debug, Clone)]
struct PtrShape {
    target: Option<C11Type>,
    is_null_const: bool,
    saw_ternary: bool,
}

const MAX_DEREF_SHAPE_DEPTH: usize = 8;

fn unknown_shape() -> PtrShape {
    PtrShape {
        target: None,
        is_null_const: false,
        saw_ternary: false,
    }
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
/// merges the two branch shapes. Any other token shape is unknown; a branch
/// this grammar does not recognize leaves the whole ternary unfinished
/// (`saw_ternary`, no target) for the caller to reject.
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
    if a.target.is_none() {
        return Ok(unfinished_ternary());
    }
    expect_slice_sym(tokens, index, ":", file, source_len)?;
    let b = parse_ptr_shape(tokens, index, file, source_len, env, depth + 1)?;
    if b.target.is_none() {
        return Ok(unfinished_ternary());
    }
    Ok(merge_branches(a, b))
}

fn unfinished_ternary() -> PtrShape {
    PtrShape {
        saw_ternary: true,
        ..unknown_shape()
    }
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
            saw_ternary: false,
        });
    }
    let inner = parse_ptr_shape(tokens, index, file, source_len, env, depth + 1)?;
    if inner.target.is_none() {
        // Not this grammar's shape (the caller rewinds and types it as an
        // ordinary expression), or an unfinished ternary inside the parens.
        return Ok(inner);
    }
    expect_slice_sym(tokens, index, ")", file, source_len)?;
    Ok(inner)
}

/// C11 6.5.15: a null-pointer-constant branch yields the other branch's
/// type; a void-pointer branch paired with an object-pointer branch yields
/// void (sizeof 1 — the non-constant `__is_constexpr` arm).
fn merge_branches(a: PtrShape, b: PtrShape) -> PtrShape {
    if a.is_null_const != b.is_null_const {
        return PtrShape {
            saw_ternary: true,
            ..if a.is_null_const { b } else { a }
        };
    }
    if a.is_null_const {
        return PtrShape {
            target: a.target.or(b.target),
            is_null_const: true,
            saw_ternary: true,
        };
    }
    match (a.target, b.target) {
        (Some(x), Some(y)) if x == y => PtrShape {
            target: Some(x),
            is_null_const: false,
            saw_ternary: true,
        },
        (Some(C11Type::Void), _) | (_, Some(C11Type::Void)) => PtrShape {
            target: Some(C11Type::Void),
            is_null_const: false,
            saw_ternary: true,
        },
        _ => unfinished_ternary(),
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

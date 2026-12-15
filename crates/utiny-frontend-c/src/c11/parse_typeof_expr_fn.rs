use super::*;

mod typeof_helpers;
use typeof_helpers::{
    binary_sym, combine_binary, ident_expr_type, member_field_type, skip_balanced, span_at,
    starts_expr, subscript_element_type, sym_at,
};

/// Depth cap for `typeof(expr)` type synthesis (GNU expression form).
const MAX_TYPEOF_EXPR_DEPTH: usize = 16;

/// Synthesizes the type of a general expression for `typeof(expr)`
/// (GNU). Supports parenthesized expressions and casts, literals,
/// identifiers (local scopes, constexpr/enum tables, globals, typedefs),
/// unary `* & + - ! ~ sizeof`, subscript, member access (`. ->`), calls
/// (vacuous `int`, mirroring the previous undeclared-ident fallback) and
/// coarse binary combinations. No instructions are emitted; the only
/// mutation of `env` comes from reusing the shared type-name parser (GCC-like).
pub(crate) fn typeof_expr_type(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    depth: usize,
) -> C11Result<C11Type> {
    if depth > MAX_TYPEOF_EXPR_DEPTH {
        return Err(c11_error(
            file,
            span_at(tokens, *index, source_len),
            "E-C11-SYNTAX",
            "parse",
            "typeof(...) expression nesting is too deep",
        ));
    }
    let left = typeof_expr_unary(tokens, index, file, source_len, env, depth)?;
    let mut combined = left;
    while binary_sym(tokens, *index).is_some() {
        *index += 1;
        let right = typeof_expr_unary(tokens, index, file, source_len, env, depth + 1)?;
        combined = combine_binary(combined, right);
    }
    Ok(combined)
}

fn typeof_expr_unary(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    depth: usize,
) -> C11Result<C11Type> {
    let mut ty = match tokens.get(*index) {
        Some(Token {
            kind: TokenKind::Symbol(s),
            ..
        }) if s == "*" => {
            *index += 1;
            let operand = typeof_expr_unary(tokens, index, file, source_len, env, depth + 1)?;
            subscript_element_type(&operand)?
        }
        Some(Token {
            kind: TokenKind::Symbol(s),
            ..
        }) if s == "&" => {
            *index += 1;
            let operand = typeof_expr_unary(tokens, index, file, source_len, env, depth + 1)?;
            C11Type::Pointer {
                target: Box::new(operand),
                quals: Qualifiers::default(),
            }
        }
        Some(Token {
            kind: TokenKind::Symbol(s),
            ..
        }) if s == "+" || s == "-" || s == "~" => {
            *index += 1;
            typeof_expr_unary(tokens, index, file, source_len, env, depth + 1)?
        } // + - ~ keep operand type
        Some(Token {
            kind: TokenKind::Symbol(s),
            ..
        }) if s == "!" => {
            *index += 1;
            let _ = typeof_expr_unary(tokens, index, file, source_len, env, depth + 1)?;
            C11Type::Int
        }
        _ => typeof_expr_primary(tokens, index, file, source_len, env, depth)?,
    };
    loop {
        match tokens.get(*index) {
            Some(Token {
                kind: TokenKind::Symbol(s),
                ..
            }) if s == "[" => {
                *index += 1;
                skip_balanced(tokens, index, "[", "]");
                ty = subscript_element_type(&ty)?;
            }
            Some(Token {
                kind: TokenKind::Symbol(s),
                ..
            }) if s == "." || s == "->" => {
                let arrow = s == "->";
                *index += 1;
                let member = match tokens.get(*index) {
                    Some(Token {
                        kind: TokenKind::Ident(name),
                        ..
                    }) => name.clone(),
                    _ => {
                        return Err(c11_error(
                            file,
                            span_at(tokens, *index, source_len),
                            "E-C11-SYNTAX",
                            "parse",
                            "expected member name after access operator",
                        ));
                    }
                };
                *index += 1;
                ty = member_field_type(env, &ty, arrow, &member).ok_or_else(|| {
                    c11_error(
                        file,
                        span_at(tokens, *index, source_len),
                        "E-C11-SYNTAX",
                        "parse",
                        "unknown member in typeof(...) expression",
                    )
                })?;
            }
            _ => break,
        }
    }
    Ok(ty)
}

fn typeof_expr_primary(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    depth: usize,
) -> C11Result<C11Type> {
    let span = span_at(tokens, *index, source_len);
    let Some(token) = tokens.get(*index) else {
        return Err(c11_error(
            file,
            span,
            "E-C11-SYNTAX",
            "parse",
            "expected expression in typeof(...)",
        ));
    };
    match &token.kind {
        TokenKind::IntLit(lit) => {
            *index += 1;
            Ok(parse_c11_int_literal(lit, file, span)?.0)
        }
        TokenKind::FloatLit(_) => {
            *index += 1;
            Ok(C11Type::Double)
        }
        TokenKind::CharLit(_) => {
            *index += 1;
            Ok(C11Type::Int)
        }
        TokenKind::Ident(name) => {
            *index += 1;
            Ok(ident_expr_type(env, name))
        }
        TokenKind::StringLit(_) => {
            *index += 1;
            Ok(C11Type::Array(Box::new(C11Type::Char), 1))
        }
        TokenKind::Keyword(k) if k == "_Generic" => {
            *index += 1;
            Ok(typeof_expr_generic(
                tokens, index, file, source_len, env, depth,
            )?)
        }
        TokenKind::Keyword(k) if k == "sizeof" => {
            *index += 1;
            if sym_at(tokens, *index) == Some("(") {
                *index += 1;
                skip_balanced(tokens, index, "(", ")");
            } else {
                let _ = typeof_expr_unary(tokens, index, file, source_len, env, depth + 1)?;
            }
            Ok(C11Type::ULong)
        }
        TokenKind::Symbol(s) if s == "(" => {
            typeof_expr_paren(tokens, index, file, source_len, env, depth)
        }
        _ => Err(c11_error(
            file,
            span,
            "E-C11-SYNTAX",
            "parse",
            "expected expression in typeof(...)",
        )),
    }
}

fn typeof_expr_paren(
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

/// `_Generic(ctrl, type: expr, ..., default: expr)` in `typeof(...)`: synthesize the
/// type of the arm whose type name is compatible with the controlling
/// expression, else the default arm (C11 6.5.1.1).
fn typeof_expr_generic(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    depth: usize,
) -> C11Result<C11Type> {
    expect_slice_sym(tokens, index, "(", file, source_len)?;
    let ctrl = typeof_expr_type(tokens, index, file, source_len, env, depth + 1)?;
    let mut matched = None;
    let mut default_ty = None;
    while sym_at(tokens, *index) == Some(",") {
        *index += 1;
        if matches!(
            tokens.get(*index),
            Some(Token {
                kind: TokenKind::Keyword(k),
                ..
            }) if k == "default"
        ) {
            *index += 1;
            expect_slice_sym(tokens, index, ":", file, source_len)?;
            default_ty = Some(typeof_expr_unary(
                tokens,
                index,
                file,
                source_len,
                env,
                depth + 1,
            )?);
        } else {
            let (ty, quals) =
                parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
            let (ty, _) = parse_pointer_stars(ty, quals, tokens, index, file, env)?;
            expect_slice_sym(tokens, index, ":", file, source_len)?;
            let arm_ty = typeof_expr_unary(tokens, index, file, source_len, env, depth + 1)?;
            if matched.is_none() && c11_types_compatible(&ctrl, &ty, env) {
                matched = Some(arm_ty);
            }
        }
    }
    expect_slice_sym(tokens, index, ")", file, source_len)?;
    Ok(matched.or(default_ty).unwrap_or(ctrl))
}

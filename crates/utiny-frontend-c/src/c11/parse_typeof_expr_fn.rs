use super::*;

mod typeof_builtin_call_fn;
mod typeof_expr_forms_fn;
mod typeof_helpers;
mod typeof_stmt_expr_fn;
use typeof_builtin_call_fn::typeof_builtin_call;
use typeof_expr_forms_fn::{typeof_expr_call, typeof_expr_forms, typeof_expr_generic};
use typeof_helpers::{
    assignment_sym, binary_sym, combine_binary, ident_expr_type, member_field_type, skip_balanced,
    span_at, starts_expr, subscript_element_type, sym_at, typeof_expr_choose_expr,
};
use typeof_stmt_expr_fn::typeof_stmt_expr;

/// Depth cap for `typeof(expr)` type synthesis (GNU expression form).
const MAX_TYPEOF_EXPR_DEPTH: usize = 16;

/// Synthesizes the type of a general expression for `typeof(expr)` (GNU):
/// literals, identifiers, unary ops, subscript, member access, calls, coarse
/// binaries; `env` is mutated only by the shared type-name parser (GCC-like).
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
    typeof_expr_forms(combined, tokens, index, file, source_len, env, depth)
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
            // `&fn` keeps the function-pointer type: `FuncPtr` *is*
            // pointer-to-function in this model, and GCC's
            // `__same_type(initcall_t, &fn)` idiom relies on the types
            // matching (kernel init.h ____define_initcall).
            match operand {
                C11Type::FuncPtr { .. } => operand,
                other => C11Type::Pointer {
                    target: Box::new(other),
                    quals: Qualifiers::default(),
                },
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
            }) if s == "(" => {
                ty = typeof_expr_call(tokens, index, file, source_len, env, ty, depth)?;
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
        TokenKind::Ident(name) if name == "__builtin_choose_expr" => {
            *index += 1;
            Ok(typeof_expr_choose_expr(
                tokens, index, file, source_len, env, depth,
            )?)
        }
        TokenKind::Ident(name) => {
            if let Some(res) = typeof_builtin_call(tokens, index, file, source_len, env, name) {
                return res;
            }
            *index += 1;
            ident_expr_type(env, name).ok_or_else(|| {
                c11_error(
                    file,
                    span,
                    "E-C11-DECLARATION",
                    "type_check",
                    format!("unknown identifier {name}"),
                )
            })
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
    if sym_at(tokens, *index) == Some("{") {
        // GNU statement expression `({ ... })` (W9L-A2): typed from its last
        // expression statement, the block itself is not lowered.
        let ty = typeof_stmt_expr(tokens, index, file, source_len, env, depth)?;
        if sym_at(tokens, *index) == Some(")") {
            *index += 1;
        }
        return Ok(ty);
    }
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
                if sym_at(tokens, *index) == Some("{") {
                    // Compound literal `( type-name ){ ... }` (C11 6.5.2.5;
                    // kernel kzalloc(): `((kmalloc_token_t){})`, W9L-A1): the
                    // operand is that object, so its type is the type name.
                    // The initializer is skipped balanced; a length completed
                    // from it (`(int[]){1, 2}`) is not synthesized here.
                    *index += 1;
                    skip_balanced(tokens, index, "{", "}");
                    return Ok(ty);
                }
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

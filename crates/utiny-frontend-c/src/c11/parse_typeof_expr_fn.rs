use super::*;

mod typeof_builtin_call_fn;
mod typeof_expr_forms_fn;
mod typeof_helpers;
mod typeof_paren_fn;
mod typeof_stmt_expr_fn;
use typeof_builtin_call_fn::typeof_builtin_call;
use typeof_expr_forms_fn::{
    typeof_alignof_operand, typeof_expr_call, typeof_expr_forms, typeof_expr_generic,
};
use typeof_helpers::{
    assignment_sym, binary_sym, combine_binary, ident_expr_type, ident_is_function,
    member_field_type, skip_balanced, span_at, starts_expr, subscript_element_type, sym_at,
    typeof_expr_choose_expr,
};
use typeof_paren_fn::typeof_expr_paren;
use typeof_stmt_expr_fn::typeof_stmt_expr;

/// Depth cap for `typeof(expr)` type synthesis (GNU expression form).
const MAX_TYPEOF_EXPR_DEPTH: usize = 16;

/// A `typeof(...)` operand type: the synthesized type and whether it is a
/// function type (a function designator) rather than an object type.
/// `C11Type::FuncPtr` models both a function type and a pointer-to-function
/// object; the bit tells `parse_pointer_stars` whether a `*` over it builds
/// a function pointer (function-type base) or a pointer to the object
/// (W9M-4b, kernel `__READ_ONCE(rhp->func)`).
#[derive(Clone)]
pub(crate) struct SynthTy {
    pub(crate) ty: C11Type,
    pub(crate) fn_type: bool,
}

impl SynthTy {
    pub(super) fn object(ty: C11Type) -> Self {
        Self { ty, fn_type: false }
    }

    pub(super) fn typed(ty: C11Type, fn_type: bool) -> Self {
        Self { ty, fn_type }
    }
}

/// The type of a `typeof(expr)` operand for callers that only need the type.
pub(crate) fn typeof_expr_type(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    depth: usize,
) -> C11Result<C11Type> {
    typeof_expr_typed(tokens, index, file, source_len, env, depth).map(|s| s.ty)
}

/// Synthesizes the type of a general expression for `typeof(expr)` (GNU):
/// literals, identifiers, unary ops, subscript, member access, calls, coarse
/// binaries; `env` is mutated only by the shared type-name parser (GCC-like).
pub(crate) fn typeof_expr_typed(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    depth: usize,
) -> C11Result<SynthTy> {
    if depth > MAX_TYPEOF_EXPR_DEPTH {
        return Err(c11_error(
            file,
            span_at(tokens, *index, source_len),
            "E-C11-SYNTAX",
            "parse",
            "typeof(...) expression nesting is too deep",
        ));
    }
    let mut cur = typeof_expr_unary(tokens, index, file, source_len, env, depth)?;
    while let Some(op) = binary_sym(tokens, *index) {
        *index += 1;
        let right = typeof_expr_unary(tokens, index, file, source_len, env, depth + 1)?;
        cur = SynthTy::object(combine_binary(op, cur.ty, right.ty));
    }
    typeof_expr_forms(cur, tokens, index, file, source_len, env, depth)
}

pub(super) fn typeof_expr_unary(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    depth: usize,
) -> C11Result<SynthTy> {
    let mut cur = match tokens.get(*index) {
        Some(Token {
            kind: TokenKind::Symbol(s),
            ..
        }) if s == "*" => {
            *index += 1;
            let operand = typeof_expr_unary(tokens, index, file, source_len, env, depth + 1)?;
            let elem = subscript_element_type(&operand.ty)?;
            // `*` of a pointer-to-function names the function itself (a
            // function type); of an array it names an element object.
            let fn_type = matches!(operand.ty, C11Type::FuncPtr { .. });
            SynthTy::typed(elem, fn_type)
        }
        Some(Token {
            kind: TokenKind::Symbol(s),
            ..
        }) if s == "&" => {
            *index += 1;
            let operand = typeof_expr_unary(tokens, index, file, source_len, env, depth + 1)?;
            // `&fn` of a function designator keeps the function-pointer type:
            // `FuncPtr` *is* pointer-to-function in this model, and GCC's
            // `__same_type(initcall_t, &fn)` idiom relies on the types
            // matching (kernel init.h ____define_initcall). `&fp` of a
            // function-pointer object is a pointer to that object (W9M-4b).
            if operand.fn_type && matches!(operand.ty, C11Type::FuncPtr { .. }) {
                SynthTy::typed(operand.ty, false)
            } else {
                SynthTy::object(C11Type::Pointer {
                    target: Box::new(operand.ty),
                    quals: Qualifiers::default(),
                })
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
            SynthTy::object(C11Type::Int)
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
                // `fp[0]` on a pointer-to-function is a function designator;
                // an array element (`tab[0]`) is an object.
                let fn_type = matches!(cur.ty, C11Type::FuncPtr { .. });
                cur = SynthTy::typed(subscript_element_type(&cur.ty)?, fn_type);
            }
            Some(Token {
                kind: TokenKind::Symbol(s),
                ..
            }) if s == "(" => {
                cur = SynthTy::object(typeof_expr_call(
                    tokens, index, file, source_len, env, cur.ty, depth,
                )?);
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
                let ty = member_field_type(env, &cur.ty, arrow, &member).ok_or_else(|| {
                    c11_error(
                        file,
                        span_at(tokens, *index, source_len),
                        "E-C11-SYNTAX",
                        "parse",
                        "unknown member in typeof(...) expression",
                    )
                })?;
                cur = SynthTy::object(ty);
            }
            _ => break,
        }
    }
    Ok(cur)
}

fn typeof_expr_primary(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    depth: usize,
) -> C11Result<SynthTy> {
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
            Ok(SynthTy::object(parse_c11_int_literal(lit, file, span)?.0))
        }
        TokenKind::FloatLit(_) => {
            *index += 1;
            Ok(SynthTy::object(C11Type::Double))
        }
        TokenKind::CharLit(_) => {
            *index += 1;
            Ok(SynthTy::object(C11Type::Int))
        }
        TokenKind::Ident(name) if name == "__builtin_choose_expr" => {
            *index += 1;
            typeof_expr_choose_expr(tokens, index, file, source_len, env, depth)
        }
        TokenKind::Ident(name) => {
            if let Some(res) = typeof_builtin_call(tokens, index, file, source_len, env, name) {
                return res.map(SynthTy::object);
            }
            let name = name.clone();
            *index += 1;
            let ty = ident_expr_type(env, &name).ok_or_else(|| {
                c11_error(
                    file,
                    span,
                    "E-C11-DECLARATION",
                    "type_check",
                    format!("unknown identifier {name}"),
                )
            })?;
            Ok(SynthTy::typed(ty, ident_is_function(env, &name)))
        }
        TokenKind::StringLit(_) => {
            *index += 1;
            Ok(SynthTy::object(C11Type::Array(Box::new(C11Type::Char), 1)))
        }
        TokenKind::WideStringLit(units) => {
            let len = units.len() as u64 + 1;
            let elem = env
                .typedefs
                .get("wchar_t")
                .map(|b| b.ty.clone())
                .unwrap_or(C11Type::UShort);
            *index += 1;
            Ok(SynthTy::object(C11Type::Array(Box::new(elem), len)))
        }
        TokenKind::Keyword(k) if k == "_Generic" => {
            *index += 1;
            typeof_expr_generic(tokens, index, file, source_len, env, depth)
        }
        TokenKind::Keyword(k) if k == "sizeof" => {
            *index += 1;
            if sym_at(tokens, *index) == Some("(") {
                *index += 1;
                skip_balanced(tokens, index, "(", ")");
            } else {
                let _ = typeof_expr_unary(tokens, index, file, source_len, env, depth + 1)?;
            }
            Ok(SynthTy::object(C11Type::ULong))
        }
        TokenKind::Keyword(k) if k == "_Alignof" || k == "alignof" => {
            typeof_alignof_operand(tokens, index, file, source_len, env, depth)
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

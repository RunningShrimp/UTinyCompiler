//! Postfix chain of a `typeof(expr)` operand: subscript, call, member access
//! and post-increment/decrement, split out of `parse_typeof_expr_fn.rs` to
//! keep that file within the 300-line budget.

use super::typeof_expr_forms_fn::typeof_expr_call;
use super::typeof_helpers::{member_field_type, skip_balanced, span_at, subscript_element_type};
use super::*;

pub(super) fn typeof_postfix(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    mut cur: SynthTy,
    depth: usize,
) -> C11Result<SynthTy> {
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
            Some(Token {
                kind: TokenKind::Symbol(s),
                ..
            }) if s == "++" || s == "--" => {
                // Post-increment/decrement yields the operand type unchanged
                // (kernel READ_ONCE: `typeof(*old_fds++)`).
                *index += 1;
            }
            _ => break,
        }
    }
    Ok(cur)
}

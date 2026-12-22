//! `typeof(({ ... }))`: a GNU statement expression as the `typeof` operand
//! (W9L-A2; kernel container_of expands to it). The operand is unevaluated,
//! so the block is scanned rather than lowered: its type is the type of the
//! last expression statement (GCC manual, "Statement Exprs") and `void` for
//! an empty block or a last statement of another kind (clang 21.1.8
//! `-std=gnu11`, probes 2026-12-19: `typeof(({ int t = 1; })) v` is the
//! clang error `variable has incomplete type`). The block's declarations
//! are mirrored into one throwaway scope layer so the last expression can
//! name them; the layer is popped before returning and nothing of the block
//! reaches the IR.

use super::*;

mod decl_mirror_fn;
mod stmt_scan_fn;
use decl_mirror_fn::register_declaration;
use stmt_scan_fn::scan_statement;

/// What a top-level statement of the block contributes to the operand type.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stmt {
    /// A declaration (`int t = 1;`): its names join the scope layer.
    Decl,
    /// An expression statement: its type is the candidate result.
    Expr,
    /// Anything else (compound, selection, jump, asm, empty): no result.
    Other,
}

/// One top-level statement: `start` is its first token after labels and
/// attributes, `end` the `;` that closes a simple statement, the `}` of the
/// statement expression when that `;` is missing, or the token after the
/// `}` of a compound statement.
struct StmtRange {
    kind: Stmt,
    start: usize,
    end: usize,
}

/// Types the statement expression whose `{` sits at `*index`; on return the
/// index sits right after the matching `}` (the `)` of `typeof(({}))` is
/// left to the caller).
pub(super) fn typeof_stmt_expr(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    depth: usize,
) -> C11Result<SynthTy> {
    *index += 1; // opening `{`
    env.local_type_scopes.push(BTreeMap::new());
    env.push_local_enum_scope();
    env.local_typedef_scopes.push(BTreeMap::new());
    env.push_local_tag_scope();
    let result = stmt_expr_result(tokens, index, file, source_len, env, depth);
    env.pop_local_tag_scope();
    env.local_typedef_scopes.pop();
    env.local_type_scopes.pop();
    env.pop_local_enum_scope();
    result
}

fn stmt_expr_result(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    depth: usize,
) -> C11Result<SynthTy> {
    let mut result = SynthTy::object(C11Type::Void);
    loop {
        if closes_block(tokens, *index) {
            *index += 1;
            return Ok(result);
        }
        if tokens.get(*index).is_none() {
            return Err(c11_error(
                file,
                span_at(tokens, *index, source_len),
                "E-C11-SYNTAX",
                "parse",
                "unterminated statement expression in typeof(...)",
            ));
        }
        let stmt = scan_statement(tokens, index, file, source_len, env)?;
        let semi = sym_at(tokens, stmt.end) == Some(";");
        if semi {
            *index += 1;
        }
        let is_last = closes_block(tokens, *index) || tokens.get(*index).is_none();
        match stmt.kind {
            Stmt::Decl if !is_last => {
                let mut decl = stmt.start;
                register_declaration(tokens, &mut decl, file, source_len, env);
            }
            Stmt::Expr if is_last => {
                result = last_expression_type(tokens, &stmt, file, source_len, env, depth)?;
                if !semi {
                    expect_slice_sym(tokens, index, ";", file, source_len)?;
                }
            }
            _ => {}
        }
    }
}

/// Type of the last expression statement, the statement expression's type;
/// a comma expression has the type of its right operand (C11 6.5.17p3). The
/// typer must cover the whole statement: a form it stops in front of is not
/// a silently partial type.
fn last_expression_type(
    tokens: &[Token],
    stmt: &StmtRange,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    depth: usize,
) -> C11Result<SynthTy> {
    let mut index = stmt.start;
    let mut ty = typeof_expr_typed(tokens, &mut index, file, source_len, env, depth + 1)?;
    while sym_at(tokens, index) == Some(",") {
        index += 1;
        ty = typeof_expr_typed(tokens, &mut index, file, source_len, env, depth + 1)?;
    }
    if index != stmt.end {
        return Err(c11_error(
            file,
            span_at(tokens, index, source_len),
            "E-C11-SYNTAX",
            "parse",
            "expected expression in typeof(...)",
        ));
    }
    Ok(ty)
}

fn kw_at(tokens: &[Token], index: usize) -> Option<&str> {
    match tokens.get(index) {
        Some(Token {
            kind: TokenKind::Keyword(k),
            ..
        }) => Some(k.as_str()),
        _ => None,
    }
}

fn closes_block(tokens: &[Token], index: usize) -> bool {
    sym_at(tokens, index) == Some("}")
}

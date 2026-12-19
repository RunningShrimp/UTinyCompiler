//! Statement scan of a `typeof(({ ... }))` block: where each top-level
//! statement ends and whether it can carry the operand's type. Split out of
//! `typeof_stmt_expr_fn.rs` to stay within the 300-line file budget.

use super::*;

/// Scans one top-level statement from `*index` and leaves the index on what
/// ends it: the `;` of a simple statement, the `}` of the statement
/// expression when that `;` is missing, or the token after the `}` of a
/// compound one. Every token is stepped over, so the scan always advances.
pub(super) fn scan_statement(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<StmtRange> {
    skip_statement_prefix(tokens, index, file, source_len)?;
    let start = *index;
    let kind = statement_kind(tokens, start, env);
    let mut depth = 0usize;
    while let Some(token) = tokens.get(*index) {
        let TokenKind::Symbol(s) = &token.kind else {
            *index += 1;
            continue;
        };
        let closes = match s.as_str() {
            "(" | "[" | "{" => {
                depth += 1;
                false
            }
            ")" | "]" => {
                depth = depth.saturating_sub(1);
                false
            }
            "}" => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
                depth == 0 && block_closes_statement(tokens, start, *index)
            }
            ";" => depth == 0,
            _ => false,
        };
        if closes {
            if sym_at(tokens, *index) == Some("}") {
                *index += 1;
            }
            break;
        }
        *index += 1;
    }
    Ok(StmtRange {
        kind,
        start,
        end: *index,
    })
}

fn statement_kind(tokens: &[Token], start: usize, env: &C11TypeEnv) -> Stmt {
    if matches!(sym_at(tokens, start), Some(";") | Some("{")) {
        return Stmt::Other;
    }
    if is_type_specifier_start(tokens.get(start), env) {
        return Stmt::Decl;
    }
    let no_result = matches!(
        kw_at(tokens, start),
        Some(
            "return"
                | "goto"
                | "break"
                | "continue"
                | "if"
                | "for"
                | "while"
                | "do"
                | "switch"
                | "case"
                | "default"
                | "asm"
                | "__asm"
                | "__asm__"
                | "_Static_assert"
                | "static_assert"
        )
    ) || matches!(
        tokens.get(start),
        Some(Token {
            kind: TokenKind::Ident(name),
            ..
        }) if name == "__label__"
    );
    if no_result { Stmt::Other } else { Stmt::Expr }
}

/// Whether the `}` at `close` (which brought the nesting depth back to 0)
/// ends the statement starting at `start`: a compound statement, or the
/// block of a selection/iteration statement that no `else` follows.
fn block_closes_statement(tokens: &[Token], start: usize, close: usize) -> bool {
    let control = matches!(
        kw_at(tokens, start),
        Some("if" | "for" | "while" | "switch")
    );
    let compound = sym_at(tokens, start) == Some("{");
    (control || compound) && kw_at(tokens, close + 1) != Some("else")
}

/// Labels and GNU attribute groups that may lead a statement.
fn skip_statement_prefix(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
) -> C11Result<()> {
    loop {
        let named_label = matches!(
            (tokens.get(*index), tokens.get(*index + 1)),
            (
                Some(Token {
                    kind: TokenKind::Ident(_),
                    ..
                }),
                Some(Token {
                    kind: TokenKind::Symbol(s),
                    ..
                })
            ) if s == ":"
        );
        let before = *index;
        if named_label {
            *index += 2;
        } else if kw_at(tokens, *index) == Some("case") {
            *index += 1;
            skip_to_colon(tokens, index);
        } else if kw_at(tokens, *index) == Some("default") {
            *index += 1;
            if sym_at(tokens, *index) == Some(":") {
                *index += 1;
            }
        } else if is_declaration_attribute_start(tokens, *index) {
            consume_declaration_attribute(tokens, index, file, source_len)?;
        } else {
            return Ok(());
        }
        if *index == before {
            return Ok(());
        }
    }
}

/// Steps over a `case` label's constant expression up to and including its
/// `:` at bracket depth 0.
fn skip_to_colon(tokens: &[Token], index: &mut usize) {
    let mut depth = 0usize;
    while let Some(token) = tokens.get(*index) {
        let TokenKind::Symbol(s) = &token.kind else {
            *index += 1;
            continue;
        };
        match s.as_str() {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth = depth.saturating_sub(1),
            ":" if depth == 0 => {
                *index += 1;
                return;
            }
            _ => {}
        }
        *index += 1;
    }
}

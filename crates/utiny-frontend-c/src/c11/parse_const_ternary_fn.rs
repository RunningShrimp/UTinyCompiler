//! Lazy `?:` in C11 integer constant expressions: ISO C11 6.6 requires only
//! the *selected* operand of a conditional to be a constant expression; the
//! unevaluated operand is balance-scanned past without folding (clang
//! semantics). The kernel `ilog2(n)` macro (`include/linux/log2.h`) depends
//! on this: its non-constant arm holds `sizeof(n)` and function calls that
//! must not fold while the constant arm answers.

use super::parse_const_eq_fn::parse_const_logor;
use super::*;

/// `cond ? t : f` with clang's lazy semantics: both branches are parsed, but
/// a branch that fails to fold only has to balance-scan when the other one is
/// selected. When both fold, the result operands take the usual arithmetic
/// conversions (C11 6.5.15) as before, e.g. `(1 ? -1 : 1U) > 0` holds.
/// GNU omitted-middle `a ?: b` folds to `a != 0 ? a : b`: the taken branch is
/// the condition's own value, and `b` stays lazy (AC-STD-NATIVE-10).
pub(super) fn parse_const_ternary(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<ConstVal> {
    let cond = parse_const_logor(tokens, index, file, source_len, env)?;
    if !matches!(
        tokens.get(*index),
        Some(Token {
            kind: TokenKind::Symbol(s),
            ..
        }) if s == "?"
    ) {
        return Ok(cond);
    }
    *index += 1;
    let take_true = cond.bits != 0;
    let true_start = *index;
    let true_res = if matches!(
        tokens.get(*index),
        Some(Token {
            kind: TokenKind::Symbol(s),
            ..
        }) if s == ":"
    ) {
        // GNU `a ?: b` (omitted middle operand): the true branch is the
        // condition value itself; `b` is only folded when `cond == 0`.
        Ok(cond)
    } else {
        parse_const_ternary(tokens, index, file, source_len, env)
    };
    if true_res.is_err() {
        *index = true_start;
        skip_cond_branch(tokens, index, file, source_len, true)?;
    }
    expect_slice_sym(tokens, index, ":", file, source_len)?;
    let false_start = *index;
    let false_res = parse_const_ternary(tokens, index, file, source_len, env);
    if false_res.is_err() {
        *index = false_start;
        skip_cond_branch(tokens, index, file, source_len, false)?;
    }
    match (take_true, true_res, false_res) {
        (true, Ok(t), Ok(f)) => {
            let (tc, _) = ConstVal::conditional(t, f);
            Ok(tc)
        }
        (true, Ok(t), Err(_)) => Ok(t),
        (true, Err(e), _) => Err(e),
        (false, Ok(t), Ok(f)) => {
            let (_, fc) = ConstVal::conditional(t, f);
            Ok(fc)
        }
        (false, Err(_), Ok(f)) => Ok(f),
        (false, _, Err(e)) => Err(e),
    }
}

/// Balance-scans past one `?:` operand without folding it. The true operand
/// scans to its matching top-level `:` (a top-level `,` inside an unselected
/// true operand is part of that operand and is skipped); the false operand
/// ends at any token that can close the enclosing constant expression (`:` at
/// this level, `,`, `)`, `]`, `}`, `;`), which is left unconsumed.
fn skip_cond_branch(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    true_branch: bool,
) -> C11Result<()> {
    let mut depth = 0i32;
    let mut open_questions = 0i32;
    loop {
        let Some(tok) = tokens.get(*index) else {
            let sp = tokens
                .get(*index)
                .map(|t| t.span.clone())
                .unwrap_or(source_len..source_len);
            return Err(c11_error(
                file,
                sp,
                "E-C11-SYNTAX",
                "parse",
                "unterminated conditional expression operand",
            ));
        };
        if let TokenKind::Symbol(s) = &tok.kind {
            match s.as_str() {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => {
                    if depth == 0 {
                        return Ok(());
                    }
                    depth -= 1;
                }
                ":" if depth == 0 => {
                    if open_questions == 0 {
                        return Ok(());
                    }
                    open_questions -= 1;
                }
                "?" if depth == 0 => open_questions += 1,
                "," | ";" if depth == 0 && !true_branch => return Ok(()),
                _ => {}
            }
        }
        *index += 1;
    }
}

use super::max_parse_depth::MAX_PARSE_DEPTH;
use super::*;

use utiny_frontends_common::DepthGuard;

/// Helper to parse `matches!(expr, pat [if guard])`.
pub fn parse_matches_macro_args(
    file: &str,
    tokens: &[Token],
    limits: DiagnosticLimits,
    bag: &mut DiagnosticBag,
) -> Option<(Expr, Pattern, Option<Expr>)> {
    if tokens.is_empty() {
        return None;
    }
    let mut toks = tokens.to_vec();
    let end_span = toks.last().unwrap().span.clone();
    toks.push(Token {
        kind: TokenKind::Eof,
        span: SourceSpan {
            file: end_span.file,
            start: end_span.end,
            end: end_span.end,
        },
        origin: None,
    });
    let mut p = Parser {
        file: file.to_owned(),
        tokens: toks,
        pos: 0,
        pending_gt: false,
        depth: DepthGuard::new(MAX_PARSE_DEPTH),
        recovery_steps: 0,
        max_recovery_steps: limits.max_recovery_steps,
        bag,
    };
    let scrutinee = p.parse_expr(true);
    if !p.expect(&TokenKind::Comma, "`,`") {
        return None;
    }
    let pat = p.parse_pattern();
    let guard = if p.eat_kw("if") {
        Some(p.parse_expr(true))
    } else {
        None
    };
    let _ = p.eat(&TokenKind::Comma);
    Some((scrutinee, pat, guard))
}

//! Token-level lvalue path and alias-declaration primitives for guard scans.

use super::*;

pub(super) fn sym(tok: Option<&Token>, what: &str) -> bool {
    matches!(tok, Some(Token { kind: TokenKind::Symbol(s), .. }) if s == what)
}

pub(super) fn ident(tok: Option<&Token>) -> Option<&str> {
    match tok.map(|t| &t.kind) {
        Some(TokenKind::Ident(name)) => Some(name),
        _ => None,
    }
}

/// True when the lvalue spanning `start..end` is written by an assignment or
/// inc/dec operator.
pub(super) fn path_written(tokens: &[Token], start: usize, end: usize) -> bool {
    let prefix =
        start > 0 && (sym(tokens.get(start - 1), "++") || sym(tokens.get(start - 1), "--"));
    let Some(TokenKind::Symbol(s)) = tokens.get(end).map(|t| &t.kind) else {
        return prefix;
    };
    let ops = [
        "=", "+=", "-=", "*=", "/=", "%=", "<<=", ">>=", "&=", "^=", "|=", "++", "--",
    ];
    prefix || ops.contains(&s.as_str())
}

pub(super) fn simple_alias_lhs(tokens: &[Token], q_idx: usize) -> bool {
    if q_idx > 0
        && (sym(tokens.get(q_idx - 1), ".")
            || sym(tokens.get(q_idx - 1), "->")
            || sym(tokens.get(q_idx - 1), "["))
    {
        return false;
    }
    let mut k = q_idx;
    while k > 0 && sym(tokens.get(k - 1), "*") {
        k -= 1;
    }
    if k == q_idx {
        return true;
    }
    k > 0
        && match &tokens[k - 1].kind {
            TokenKind::Ident(_) => true,
            TokenKind::Keyword(kw) => ![
                "return", "if", "else", "while", "for", "do", "switch", "case", "goto", "sizeof",
                "break", "continue",
            ]
            .contains(&kw.as_str()),
            _ => false,
        }
}

pub(super) fn is_void_use(tokens: &[Token], i: usize) -> bool {
    i >= 3
        && sym(tokens.get(i - 1), ")")
        && sym(tokens.get(i - 3), "(")
        && match &tokens[i - 2].kind {
            TokenKind::Keyword(k) | TokenKind::Ident(k) => k == "void",
            _ => false,
        }
}

/// True when a single-segment root lvalue begins a declaration (`int *p =`)
/// rather than an expression write (`*p =`).
pub(super) fn is_decl_lvalue(tokens: &[Token], start: usize) -> bool {
    if sym(tokens.get(start), "(") {
        return false;
    }
    let mut k = start;
    while k > 0 && sym(tokens.get(k - 1), "*") {
        k -= 1;
    }
    if k == 0 {
        return false;
    }
    match &tokens[k - 1].kind {
        TokenKind::Ident(_) => true,
        TokenKind::Keyword(kw) => ![
            "return", "if", "else", "while", "for", "do", "switch", "case", "default", "goto",
            "sizeof", "break", "continue",
        ]
        .contains(&kw.as_str()),
        _ => false,
    }
}

pub(super) fn skip_brackets(tokens: &[Token], mut j: usize) -> Option<usize> {
    let mut depth = 0usize;
    while let Some(tok) = tokens.get(j) {
        match &tok.kind {
            TokenKind::Symbol(s) if s == "[" => depth += 1,
            TokenKind::Symbol(s) if s == "]" => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(j + 1);
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

/// Returns the index of the `)` matching the `(` at `open`.
pub(super) fn matching_paren(tokens: &[Token], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut j = open;
    while let Some(tok) = tokens.get(j) {
        match &tok.kind {
            TokenKind::Symbol(s) if s == "(" => depth += 1,
            TokenKind::Symbol(s) if s == ")" => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(j);
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

/// Parses an lvalue/operand path (`p->a->b`, `(*p).b`, `(p->a)`, `s.f`,
/// `p[0].f`, `((struct S *)p)->f`) into `root:field:...`; returns the path and
/// the token index just past it.
pub(super) fn parse_path(tokens: &[Token], idx: usize) -> Option<(String, usize)> {
    let (mut path, mut j) = match &tokens.get(idx)?.kind {
        TokenKind::Ident(name) => (name.clone(), idx + 1),
        TokenKind::Symbol(s) if s == "(" => {
            if let Some((inner, after)) = parse_path(tokens, idx + 1)
                && Some(after) == matching_paren(tokens, idx)
            {
                (inner, after + 1)
            } else {
                // Cast prefix `(type)operand`: keep the operand path after
                // the matching `)`; the surrounding grouping parens still
                // have to match at this level.
                let close = matching_paren(tokens, idx)?;
                parse_path(tokens, close + 1)?
            }
        }
        TokenKind::Symbol(s) if s == "*" || s == "&" => parse_path(tokens, idx + 1)?,
        _ => return None,
    };
    loop {
        if sym(tokens.get(j), ".") || sym(tokens.get(j), "->") {
            let Some(TokenKind::Ident(field)) = tokens.get(j + 1).map(|t| &t.kind) else {
                break;
            };
            path.push(':');
            path.push_str(field);
            j += 2;
            continue;
        }
        if sym(tokens.get(j), "[") {
            j = skip_brackets(tokens, j)?;
            continue;
        }
        break;
    }
    Some((path, j))
}

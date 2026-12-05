use super::*;

pub(super) fn match_fragment(
    frag: FragKind,
    input: &[TokenTree],
    start: usize,
    follow: Option<&TokenKind>,
) -> Option<usize> {
    if start >= input.len() {
        return match frag {
            FragKind::Vis => Some(start),
            _ => None,
        };
    }
    match frag {
        FragKind::Tt => Some(start + 1),
        FragKind::Ident => match &input[start] {
            TokenTree::Leaf(Token {
                kind: TokenKind::Ident(_),
                ..
            }) => Some(start + 1),
            _ => None,
        },
        FragKind::Block => match &input[start] {
            TokenTree::Group {
                delim: Delim::Brace,
                ..
            } => Some(start + 1),
            _ => None,
        },
        FragKind::Literal => {
            let mut pos = start;
            if matches!(
                input.get(pos),
                Some(TokenTree::Leaf(Token {
                    kind: TokenKind::Minus,
                    ..
                }))
            ) {
                pos += 1;
            }
            match input.get(pos) {
                Some(TokenTree::Leaf(Token {
                    kind:
                        TokenKind::IntLit { .. }
                        | TokenKind::FloatLit { .. }
                        | TokenKind::StrLit(_)
                        | TokenKind::ByteStrLit(_)
                        | TokenKind::CharLit(_)
                        | TokenKind::ByteLit(_),
                    ..
                })) => Some(pos + 1),
                Some(TokenTree::Leaf(t)) if t.is_kw("true") || t.is_kw("false") => Some(pos + 1),
                _ => None,
            }
        }
        FragKind::Vis => {
            if let TokenTree::Leaf(t) = &input[start] {
                if t.is_kw("pub") {
                    if matches!(
                        input.get(start + 1),
                        Some(TokenTree::Group {
                            delim: Delim::Paren,
                            ..
                        })
                    ) {
                        return Some(start + 2);
                    }
                    return Some(start + 1);
                }
            }
            Some(start)
        }
        FragKind::Meta => {
            let mut pos = start;
            while pos < input.len() {
                if let Some(f) = follow {
                    if matches!(&input[pos], TokenTree::Leaf(t) if &t.kind == f) {
                        break;
                    }
                }
                pos += 1;
            }
            (pos > start).then_some(pos)
        }
        FragKind::Ty => scan_type_fragment(input, start, follow),
        FragKind::Path => scan_path_fragment(input, start),
        FragKind::Pat => scan_until_follow(
            input,
            start,
            follow,
            &[
                TokenKind::FatArrow,
                TokenKind::Comma,
                TokenKind::Semi,
                TokenKind::Eq,
            ],
        ),
        FragKind::Expr => scan_until_follow(
            input,
            start,
            follow,
            &[TokenKind::Comma, TokenKind::Semi, TokenKind::FatArrow],
        ),
        FragKind::Stmt => scan_stmt_fragment(input, start, follow),
        FragKind::Item => scan_item_fragment(input, start),
    }
}

pub(super) fn scan_type_fragment(
    input: &[TokenTree],
    start: usize,
    follow: Option<&TokenKind>,
) -> Option<usize> {
    let mut pos = start;
    let mut angle_depth = 0_usize;
    while pos < input.len() {
        if angle_depth == 0 {
            if let Some(f) = follow {
                if matches!(&input[pos], TokenTree::Leaf(t) if &t.kind == f) {
                    break;
                }
            }
            if matches!(
                &input[pos],
                TokenTree::Leaf(Token {
                    kind: TokenKind::Comma | TokenKind::Semi | TokenKind::Eq | TokenKind::FatArrow,
                    ..
                })
            ) {
                break;
            }
        }
        if let TokenTree::Leaf(tok) = &input[pos] {
            match tok.kind {
                TokenKind::Lt => angle_depth += 1,
                TokenKind::Gt => angle_depth = angle_depth.saturating_sub(1),
                TokenKind::Shr => angle_depth = angle_depth.saturating_sub(2),
                _ => {}
            }
        }
        pos += 1;
    }
    (pos > start).then_some(pos)
}

pub(super) fn scan_path_fragment(input: &[TokenTree], start: usize) -> Option<usize> {
    let mut pos = start;
    if matches!(
        input.get(pos),
        Some(TokenTree::Leaf(Token {
            kind: TokenKind::ColonColon,
            ..
        }))
    ) {
        pos += 1;
    }
    let mut matched = false;
    while pos < input.len() {
        if matches!(
            input.get(pos),
            Some(TokenTree::Leaf(Token {
                kind: TokenKind::Ident(_),
                ..
            }))
        ) {
            matched = true;
            pos += 1;
            if matches!(
                input.get(pos),
                Some(TokenTree::Leaf(Token {
                    kind: TokenKind::ColonColon,
                    ..
                }))
            ) {
                pos += 1;
                continue;
            }
        }
        break;
    }
    matched.then_some(pos)
}

pub(super) fn scan_until_follow(
    input: &[TokenTree],
    start: usize,
    follow: Option<&TokenKind>,
    default_stops: &[TokenKind],
) -> Option<usize> {
    let mut pos = start;
    while pos < input.len() {
        if let TokenTree::Leaf(tok) = &input[pos] {
            if let Some(f) = follow {
                if &tok.kind == f {
                    break;
                }
            } else if default_stops.contains(&tok.kind) {
                break;
            }
        }
        pos += 1;
    }
    (pos > start).then_some(pos)
}

pub(super) fn scan_stmt_fragment(
    input: &[TokenTree],
    start: usize,
    follow: Option<&TokenKind>,
) -> Option<usize> {
    let mut pos = start;
    while pos < input.len() {
        if let TokenTree::Leaf(tok) = &input[pos] {
            if let Some(f) = follow {
                if &tok.kind == f {
                    break;
                }
            }
            if tok.kind == TokenKind::Semi {
                break;
            }
        }
        pos += 1;
    }
    (pos > start).then_some(pos)
}

pub(super) fn scan_item_fragment(input: &[TokenTree], start: usize) -> Option<usize> {
    let mut pos = start;
    while pos < input.len() {
        match &input[pos] {
            TokenTree::Group {
                delim: Delim::Brace,
                ..
            } => return Some(pos + 1),
            TokenTree::Leaf(Token {
                kind: TokenKind::Semi,
                ..
            }) => return Some(pos + 1),
            TokenTree::Leaf(tok) if pos > start && is_item_lead_kw(tok) => {
                // Only stop if we didn't just see visibility or attributes
                pos += 1;
            }
            _ => pos += 1,
        }
    }
    (pos > start).then_some(pos)
}

pub(super) fn is_item_lead_kw(tok: &Token) -> bool {
    matches!(&tok.kind, TokenKind::Ident(s) if is_rust_keyword(s))
}

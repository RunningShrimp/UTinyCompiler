use super::*;

/// Classify the punctuation token starting at byte offset `i`.
///
/// Returns the token kind and its byte width, or `None` when the byte does
/// not start a known punctuation token.
pub(super) fn lex_punctuation(bytes: &[u8], i: usize, b: u8) -> Option<(TokenKind, usize)> {
    let rest = &bytes[i..];
    if rest.starts_with(b"..=") {
        Some((TokenKind::DotDotEq, 3))
    } else if rest.starts_with(b"...") {
        Some((TokenKind::DotDotDot, 3))
    } else if rest.starts_with(b"<<=") {
        Some((TokenKind::ShlEq, 3))
    } else if rest.starts_with(b">>=") {
        Some((TokenKind::ShrEq, 3))
    } else if rest.starts_with(b"::") {
        Some((TokenKind::ColonColon, 2))
    } else if rest.starts_with(b"->") {
        Some((TokenKind::Arrow, 2))
    } else if rest.starts_with(b"=>") {
        Some((TokenKind::FatArrow, 2))
    } else if rest.starts_with(b"..") {
        Some((TokenKind::DotDot, 2))
    } else if rest.starts_with(b"==") {
        Some((TokenKind::EqEq, 2))
    } else if rest.starts_with(b"!=") {
        Some((TokenKind::NotEq, 2))
    } else if rest.starts_with(b"<=") {
        Some((TokenKind::Le, 2))
    } else if rest.starts_with(b">=") {
        Some((TokenKind::Ge, 2))
    } else if rest.starts_with(b"&&") {
        Some((TokenKind::AndAnd, 2))
    } else if rest.starts_with(b"||") {
        Some((TokenKind::OrOr, 2))
    } else if rest.starts_with(b"<<") {
        Some((TokenKind::Shl, 2))
    } else if rest.starts_with(b">>") {
        Some((TokenKind::Shr, 2))
    } else if rest.starts_with(b"+=") {
        Some((TokenKind::PlusEq, 2))
    } else if rest.starts_with(b"-=") {
        Some((TokenKind::MinusEq, 2))
    } else if rest.starts_with(b"*=") {
        Some((TokenKind::StarEq, 2))
    } else if rest.starts_with(b"/=") {
        Some((TokenKind::SlashEq, 2))
    } else if rest.starts_with(b"%=") {
        Some((TokenKind::PercentEq, 2))
    } else if rest.starts_with(b"&=") {
        Some((TokenKind::AmpEq, 2))
    } else if rest.starts_with(b"|=") {
        Some((TokenKind::PipeEq, 2))
    } else if rest.starts_with(b"^=") {
        Some((TokenKind::CaretEq, 2))
    } else {
        match b {
            b'(' => Some((TokenKind::LParen, 1)),
            b')' => Some((TokenKind::RParen, 1)),
            b'[' => Some((TokenKind::LBracket, 1)),
            b']' => Some((TokenKind::RBracket, 1)),
            b'{' => Some((TokenKind::LBrace, 1)),
            b'}' => Some((TokenKind::RBrace, 1)),
            b'+' => Some((TokenKind::Plus, 1)),
            b'-' => Some((TokenKind::Minus, 1)),
            b'*' => Some((TokenKind::Star, 1)),
            b'/' => Some((TokenKind::Slash, 1)),
            b'%' => Some((TokenKind::Percent, 1)),
            b'!' => Some((TokenKind::Bang, 1)),
            b'&' => Some((TokenKind::Amp, 1)),
            b'|' => Some((TokenKind::Pipe, 1)),
            b'^' => Some((TokenKind::Caret, 1)),
            b'=' => Some((TokenKind::Eq, 1)),
            b'<' => Some((TokenKind::Lt, 1)),
            b'>' => Some((TokenKind::Gt, 1)),
            b'.' => Some((TokenKind::Dot, 1)),
            b',' => Some((TokenKind::Comma, 1)),
            b';' => Some((TokenKind::Semi, 1)),
            b':' => Some((TokenKind::Colon, 1)),
            b'@' => Some((TokenKind::At, 1)),
            b'#' => Some((TokenKind::Pound, 1)),
            b'$' => Some((TokenKind::Dollar, 1)),
            b'?' => Some((TokenKind::Question, 1)),
            b'~' => Some((TokenKind::Tilde, 1)),
            _ => None,
        }
    }
}

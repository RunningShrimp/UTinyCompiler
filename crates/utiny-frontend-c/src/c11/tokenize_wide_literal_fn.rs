use super::*;

/// Scans a wide string literal `L"..."` starting at `start`, decoding escapes
/// into UTF-16 code units (short-wchar semantics used by the kernel).
pub(super) fn scan_wide_string_literal(
    bytes: &[u8],
    start: usize,
) -> Result<(Token, usize), (Range<usize>, &'static str)> {
    let mut i = start + 2;
    let mut decoded: Vec<u16> = Vec::new();
    while i < bytes.len() {
        if bytes[i] == b'"' {
            i += 1;
            return Ok((
                Token {
                    kind: TokenKind::WideStringLit(decoded),
                    span: start..i,
                },
                i,
            ));
        }
        if bytes[i] == b'\n' {
            break;
        }
        if bytes[i] == b'\\' {
            match decode_escape_at(bytes, i) {
                Ok((val, next)) => {
                    decoded.push(u16::from(val));
                    i = next;
                    continue;
                }
                Err(msg) => return Err((start..i, msg)),
            }
        }
        decoded.push(u16::from(bytes[i]));
        i += 1;
    }
    Err((start..i, "unterminated string literal"))
}

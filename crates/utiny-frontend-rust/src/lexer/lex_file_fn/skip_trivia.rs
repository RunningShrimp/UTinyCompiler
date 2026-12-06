use super::*;

/// Skip whitespace and comments starting at byte offset `i`.
///
/// Returns the offset of the first byte that is neither whitespace nor part of
/// a line or block comment.
pub(super) fn skip_trivia(
    file: &str,
    bytes: &[u8],
    mut i: usize,
    bag: &mut DiagnosticBag,
) -> usize {
    let len = bytes.len();
    loop {
        if i >= len {
            return i;
        }
        let b = bytes[i];
        // Whitespace
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment `//...`
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Nested block comment `/* ... */`
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            let mut depth = 1_usize;
            while i < len && depth > 0 {
                if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if depth > 0 {
                bag.push_boxed(Diagnostic::user_source_with_span(
                    "E-RUST-SYNTAX",
                    "parse",
                    "unterminated block comment",
                    SourceSpan {
                        file: file.to_owned(),
                        start,
                        end: len,
                    },
                    "close every `/*` comment with a matching `*/`",
                ));
            }
            continue;
        }
        return i;
    }
}

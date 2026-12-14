//! GNU named variadic macro parameters (`#define F(TAG, MEMBERS...) ...`):
//! the definition stores a standard variadic macro and every occurrence of
//! the named parameter in the body is rewritten to `__VA_ARGS__` so
//! substitution keeps using the C11 path.

use super::*;

/// Rewrite every whole-word occurrence of `from` in `body` to `to`, leaving
/// string/char literals untouched (identifier-safe word scan).
pub(crate) fn rename_word(body: &str, from: &str, to: &str) -> String {
    let b = body.as_bytes();
    let mut out = String::with_capacity(body.len());
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_alphabetic() || b[i] == b'_' {
            let s = i;
            i += 1;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            let w = &body[s..i];
            if w == from {
                out.push_str(to);
            } else {
                out.push_str(w);
            }
            continue;
        }
        if b[i] == b'"' || b[i] == b'\'' {
            let s = i;
            i = skip_quoted(b, i);
            out.push_str(&body[s..i]);
            continue;
        }
        out.push(b[i] as char);
        i += 1;
    }
    out
}

//! Byte-preserving append for preprocessor text loops (W5-M, 2026-12-18).
//!
//! Every text loop that rebuilt a `String` byte by byte used to push each
//! byte as a Latin-1 `char` (`out.push(bytes[i] as char)`), double-encoding
//! every non-ASCII UTF-8 sequence. `strip_comments_and_splice` applied that
//! twice (line-splicing pass + comment-stripping pass), so a string literal
//! containing "é" grew from 2 payload bytes to 8. These helpers append the
//! whole UTF-8 character at `i` instead; source bytes pass through
//! unchanged (SPEC-STD-001 AC-STD-NATIVE-19).

/// Appends the UTF-8 character starting at `src[i]` to `out` and returns its
/// byte length. `src[i]` must be on a character boundary (all call sites
/// scan ASCII structure bytes first, so any non-ASCII byte they forward sits
/// on a boundary).
pub(crate) fn push_utf8_at(out: &mut String, src: &str, i: usize) -> usize {
    let ch = src[i..]
        .chars()
        .next()
        .expect("call sites forward char boundaries");
    out.push_str(&src[i..i + ch.len_utf8()]);
    ch.len_utf8()
}

//! `_Pragma("...")` operator skipping for the C-family preprocessor.
//!
//! ISO C99 6.10.9: `_Pragma` is a preprocessing operator, not ordinary source
//! text. The `#pragma` directive path already ignores unknown pragmas cleanly
//! (see `process_file`), so the operator form must be consumed and discarded
//! the same way; otherwise stringizing macros like `#define P(x) _Pragma(#x)`
//! leak raw operator tokens into the parser (fmt/base.h routes all pragmas
//! through such macros).

use crate::pp_text_utils::parse_macro_args;

/// If a `_Pragma` invocation starts at `cursor` (the offset just past the
/// `_Pragma` identifier), return the offset just past its closing `)`;
/// otherwise `None` so the caller keeps the identifier as ordinary text.
pub(crate) fn skip_pragma_operator(work: &str, cursor: usize) -> Option<usize> {
    let bytes = work.as_bytes();
    let mut j = cursor;
    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
        j += 1;
    }
    if j >= bytes.len() || bytes[j] != b'(' {
        return None;
    }
    parse_macro_args(work, j + 1).map(|(_, end)| end)
}

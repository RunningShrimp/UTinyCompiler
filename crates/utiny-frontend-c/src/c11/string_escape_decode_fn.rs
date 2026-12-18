//! C11 6.4.4.4 escape-sequence decoding for string literal bodies.
//!
//! W5-M (2026-12-18): the naive decoder only knew the simple escapes and
//! kept the character after an unknown `\X`, so `"\x41"` decoded to `x41`,
//! `"\0"` to `0` and `"\101"` to `101`, silently producing bytes that differ
//! from clang. The simple-escape table mirrors the already correct
//! char-literal decoder in `restore_tokens_fn.rs`; octal reads 1-3 digits,
//! hexadecimal greedily consumes hex digits, and out-of-range values are
//! rejected the way clang 21.1.8 rejects them (measured 2026-12-18).
//! Unknown escapes keep the escaped character itself; clang warns, but this
//! frontend has no lexical warning channel for string bodies, so acceptance
//! stays silent (recorded in SPEC-STD-001 AC-STD-NATIVE-19).

/// Decodes the escape sequence whose `\` sits at `bytes[i]`.
/// Returns `(byte, index just past the sequence)`, or the error reason.
pub(crate) fn decode_escape_at(bytes: &[u8], i: usize) -> Result<(u8, usize), &'static str> {
    debug_assert_eq!(bytes[i], b'\\');
    let c = *bytes.get(i + 1).ok_or("unterminated escape sequence")?;
    let mut j = i + 2;
    let val = match c {
        b'a' => 0x07,
        b'b' => 0x08,
        b'f' => 0x0c,
        b'n' => b'\n',
        b'r' => b'\r',
        b't' => b'\t',
        b'v' => 0x0b,
        b'\\' => b'\\',
        b'"' => b'"',
        b'\'' => b'\'',
        b'?' => b'?',
        // GNU escape (clang -std=gnu11 accepts silently; measured
        // 2026-12-18: sizeof("\\e") == 2, byte 27, no -Wall -Werror diag).
        b'e' => 0x1b,
        b'x' => {
            let start = j;
            while j < bytes.len() && bytes[j].is_ascii_hexdigit() {
                j += 1;
            }
            if j == start {
                return Err("\\x used with no following hex digits");
            }
            let text = std::str::from_utf8(&bytes[start..j]).unwrap_or("0");
            let v =
                u32::from_str_radix(text, 16).map_err(|_| "\\x escape sequence out of range")?;
            u8::try_from(v).map_err(|_| "\\x escape sequence out of range")?
        }
        b'0'..=b'7' => {
            let start = j - 1;
            while j < bytes.len() && j - start < 3 && (b'0'..=b'7').contains(&bytes[j]) {
                j += 1;
            }
            let text = std::str::from_utf8(&bytes[start..j]).unwrap_or("0");
            let v =
                u32::from_str_radix(text, 8).map_err(|_| "octal escape sequence out of range")?;
            u8::try_from(v).map_err(|_| "octal escape sequence out of range")?
        }
        // C11 6.4.3 universal character names have no decoder here yet; decoding
        // `\u00e9` to the letters `u00e9` would be a silent wrong value, so they are
        // hard-rejected until one lands (SPEC-STD-001 AC-STD-NATIVE-19).
        b'u' | b'U' => {
            return Err("universal character names are not supported in string literals");
        }
        other => other,
    };
    Ok((val, j))
}

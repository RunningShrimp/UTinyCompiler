pub(super) fn try_lex_raw_string(src: &str, i: usize) -> Option<(Vec<u8>, usize)> {
    let bytes = src.as_bytes();
    let r_pos = if bytes.get(i) == Some(&b'R') && bytes.get(i + 1) == Some(&b'"') {
        i
    } else if bytes.get(i..i + 4) == Some(b"u8R\"") {
        i + 2
    } else if bytes
        .get(i..i + 3)
        .is_some_and(|s| matches!(s[0], b'u' | b'U' | b'L') && s[1] == b'R' && s[2] == b'"')
    {
        i + 1
    } else {
        return None;
    };
    let delim_start = r_pos + 2;
    let mut j = delim_start;
    while j < bytes.len() && bytes[j] != b'(' {
        if bytes[j].is_ascii_whitespace() || bytes[j] == b')' || bytes[j] == b'\\' {
            return None;
        }
        j += 1;
    }
    if j >= bytes.len() || bytes[j] != b'(' {
        return None;
    }
    let delim = &src[delim_start..j];
    let content_start = j + 1;
    let closing = format!("){delim}\"");
    let rest = &src[content_start..];
    if let Some(rel_end) = rest.find(&closing) {
        let content_end = content_start + rel_end;
        let next_i = content_end + closing.len();
        return Some((rest.as_bytes()[..rel_end].to_vec(), next_i));
    }
    Some((rest.as_bytes().to_vec(), bytes.len()))
}

pub(super) fn lex_escape(bytes: &[u8], i: usize) -> (u8, usize) {
    if i >= bytes.len() {
        return (0, i);
    }
    match bytes[i] {
        b'n' => (b'\n', i + 1),
        b'r' => (b'\r', i + 1),
        b't' => (b'\t', i + 1),
        b'\\' => (b'\\', i + 1),
        b'\'' => (b'\'', i + 1),
        b'"' => (b'"', i + 1),
        b'a' => (0x07, i + 1),
        b'b' => (0x08, i + 1),
        b'f' => (0x0c, i + 1),
        b'v' => (0x0b, i + 1),
        b'?' => (b'?', i + 1),
        b'x' => {
            let mut j = i + 1;
            let mut val = 0_u32;
            while j < bytes.len() && bytes[j].is_ascii_hexdigit() {
                val = (val << 4) | hex_val(bytes[j]);
                j += 1;
            }
            (val as u8, j)
        }
        b'0'..=b'7' => {
            let mut j = i;
            let mut val = 0_u32;
            let mut cnt = 0;
            while j < bytes.len() && cnt < 3 && (b'0'..=b'7').contains(&bytes[j]) {
                val = (val << 3) | u32::from(bytes[j] - b'0');
                j += 1;
                cnt += 1;
            }
            (val as u8, j)
        }
        other => (other, i + 1),
    }
}

pub(super) fn hex_val(b: u8) -> u32 {
    match b {
        b'0'..=b'9' => u32::from(b - b'0'),
        b'a'..=b'f' => u32::from(b - b'a' + 10),
        b'A'..=b'F' => u32::from(b - b'A' + 10),
        _ => 0,
    }
}

pub(super) fn lex_string_lit(bytes: &[u8], start: usize) -> (Vec<u8>, usize, bool) {
    let mut out = Vec::new();
    let mut i = start + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            return (out, i + 1, true);
        }
        if b == b'\n' {
            return (out, i, false);
        }
        if b == b'\\' {
            let (esc, next_i) = lex_escape(bytes, i + 1);
            out.push(esc);
            i = next_i;
            continue;
        }
        out.push(b);
        i += 1;
    }
    (out, i, false)
}

pub(super) fn lex_char_lit(bytes: &[u8], start: usize) -> (i8, usize, bool) {
    let mut i = start + 1;
    if i >= bytes.len() || bytes[i] == b'\'' || bytes[i] == b'\n' {
        if i < bytes.len() && bytes[i] == b'\'' {
            i += 1;
        }
        return (0, i, false);
    }
    let ch = if bytes[i] == b'\\' {
        let (esc, next_i) = lex_escape(bytes, i + 1);
        i = next_i;
        esc as i8
    } else {
        let c = bytes[i] as i8;
        i += 1;
        c
    };
    if i < bytes.len() && bytes[i] == b'\'' {
        return (ch, i + 1, true);
    }
    while i < bytes.len() && bytes[i] != b'\'' && bytes[i] != b'\n' {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'\'' {
        i += 1;
    }
    (ch, i, false)
}

use super::*;

pub(super) fn lex_number(src: &str, start: usize) -> (TokenKind, usize, Option<String>) {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = start;

    // Hex / Binary integer
    if bytes[i] == b'0' && i + 1 < len && matches!(bytes[i + 1], b'x' | b'X' | b'b' | b'B') {
        let is_hex = matches!(bytes[i + 1], b'x' | b'X');
        let radix = if is_hex { 16 } else { 2 };
        i += 2;
        let digit_start = i;
        let mut clean = String::new();
        let mut prev_sep = false;
        let mut bad = false;
        while i < len {
            let b = bytes[i];
            if b == b'\'' {
                if prev_sep || clean.is_empty() {
                    bad = true;
                }
                prev_sep = true;
                i += 1;
                continue;
            }
            if b.is_ascii_alphanumeric() {
                let valid_digit = if is_hex {
                    b.is_ascii_hexdigit()
                } else {
                    b == b'0' || b == b'1'
                };
                if !valid_digit {
                    // Check if integer suffix starts here
                    if matches!(b, b'u' | b'U' | b'l' | b'L' | b'z' | b'Z') {
                        break;
                    }
                    bad = true;
                }
                prev_sep = false;
                clean.push(b as char);
                i += 1;
                continue;
            }
            break;
        }
        let (suffix, next_i) = parse_int_suffix(bytes, i);
        if bad || prev_sep || i == digit_start || clean.is_empty() {
            return (
                TokenKind::IntLit { value: 0, suffix },
                next_i,
                Some(format!("invalid numeric literal `{}`", &src[start..next_i])),
            );
        }
        match u128::from_str_radix(&clean, radix) {
            Ok(val) => return (TokenKind::IntLit { value: val, suffix }, next_i, None),
            Err(_) => {
                return (
                    TokenKind::IntLit { value: 0, suffix },
                    next_i,
                    Some(format!(
                        "numeric literal overflow `{}`",
                        &src[start..next_i]
                    )),
                );
            }
        }
    }

    // Decimal integer or float
    let mut is_float = false;
    let mut clean = String::new();
    let mut prev_sep = false;
    let mut bad = false;

    while i < len {
        let b = bytes[i];
        if b.is_ascii_digit() {
            prev_sep = false;
            clean.push(b as char);
            i += 1;
        } else if b == b'\'' {
            if prev_sep || clean.is_empty() {
                bad = true;
            }
            prev_sep = true;
            i += 1;
        } else {
            break;
        }
    }
    if i < len && bytes[i] == b'.' {
        is_float = true;
        clean.push('.');
        i += 1;
        while i < len {
            let b = bytes[i];
            if b.is_ascii_digit() {
                prev_sep = false;
                clean.push(b as char);
                i += 1;
            } else if b == b'\'' {
                if prev_sep {
                    bad = true;
                }
                prev_sep = true;
                i += 1;
            } else {
                break;
            }
        }
    }
    if i < len && matches!(bytes[i], b'e' | b'E') {
        is_float = true;
        clean.push('e');
        i += 1;
        if i < len && matches!(bytes[i], b'+' | b'-') {
            clean.push(bytes[i] as char);
            i += 1;
        }
        let exp_start = i;
        while i < len {
            let b = bytes[i];
            if b.is_ascii_digit() {
                prev_sep = false;
                clean.push(b as char);
                i += 1;
            } else if b == b'\'' {
                prev_sep = true;
                i += 1;
            } else {
                break;
            }
        }
        if i == exp_start {
            bad = true;
        }
    }

    if is_float {
        let mut is_f32 = false;
        if i < len && matches!(bytes[i], b'f' | b'F') {
            is_f32 = true;
            i += 1;
        } else if i < len && matches!(bytes[i], b'l' | b'L') {
            i += 1;
        }
        if bad || prev_sep {
            return (
                TokenKind::FloatLit { value: 0.0, is_f32 },
                i,
                Some(format!("invalid floating literal `{}`", &src[start..i])),
            );
        }
        match clean.parse::<f64>() {
            Ok(v) => (TokenKind::FloatLit { value: v, is_f32 }, i, None),
            Err(_) => (
                TokenKind::FloatLit { value: 0.0, is_f32 },
                i,
                Some(format!("invalid floating literal `{}`", &src[start..i])),
            ),
        }
    } else {
        let (suffix, next_i) = parse_int_suffix(bytes, i);
        if bad || prev_sep {
            return (
                TokenKind::IntLit { value: 0, suffix },
                next_i,
                Some(format!("invalid integer literal `{}`", &src[start..next_i])),
            );
        }
        // Check octal
        let parsed = if clean.len() > 1 && clean.starts_with('0') {
            u128::from_str_radix(&clean[1..], 8)
        } else {
            clean.parse::<u128>()
        };
        match parsed {
            Ok(val) => (TokenKind::IntLit { value: val, suffix }, next_i, None),
            Err(_) => (
                TokenKind::IntLit { value: 0, suffix },
                next_i,
                Some(format!("invalid integer literal `{}`", &src[start..next_i])),
            ),
        }
    }
}

pub(super) fn parse_int_suffix(bytes: &[u8], mut i: usize) -> (IntSuffix, usize) {
    let mut is_u = false;
    let mut l_cnt = 0_u8;
    while i < bytes.len() {
        match bytes[i] {
            b'u' | b'U' => {
                is_u = true;
                i += 1;
            }
            b'l' | b'L' => {
                l_cnt = l_cnt.saturating_add(1);
                i += 1;
            }
            b'z' | b'Z' => {
                l_cnt = l_cnt.max(1);
                i += 1;
            }
            _ => break,
        }
    }
    let suf = match (is_u, l_cnt) {
        (false, 0) => IntSuffix::None,
        (true, 0) => IntSuffix::U,
        (false, 1) => IntSuffix::L,
        (true, 1) => IntSuffix::UL,
        (false, _) => IntSuffix::LL,
        (true, _) => IntSuffix::ULL,
    };
    (suf, i)
}

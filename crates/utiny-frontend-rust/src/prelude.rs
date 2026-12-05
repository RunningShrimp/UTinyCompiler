//! Embedded deterministic virtual `core`/`std` prelude for `rust2024/0.1`.
//!
//! Written in the supported Safe Rust 2024 subset and compiled by the same pipeline
//! (lex -> macro expand -> parse -> sema -> borrowck -> lower) as user code.

/// Prelude source text injected as module `__rust_prelude__`.
pub const RUST2024_PRELUDE_SRC: &str = r#"
pub fn __std_vec_sort<T: Ord>(v: &mut Vec<T>) {
    let n = v.len();
    let mut i = 1;
    while i < n {
        let mut j = i;
        while j > 0 && v[j - 1] > v[j] {
            v.swap(j, j - 1);
            j -= 1;
        }
        i += 1;
    }
}

pub fn __std_vec_reverse<T>(v: &mut Vec<T>) {
    let n = v.len();
    let mut i = 0;
    while i < n / 2 {
        v.swap(i, n - 1 - i);
        i += 1;
    }
}

pub fn __std_vec_contains<T: PartialEq>(v: &Vec<T>, x: &T) -> bool {
    let mut i = 0;
    while i < v.len() {
        if &v[i] == x {
            return true;
        }
        i += 1;
    }
    false
}

pub fn __std_vec_is_empty<T>(v: &Vec<T>) -> bool {
    v.len() == 0
}

pub fn __std_vec_clear<T>(v: &mut Vec<T>) {
    *v = Vec::new();
}

pub fn __std_vec_extend<T: Clone>(v: &mut Vec<T>, other: &Vec<T>) {
    for x in other {
        v.push(x.clone());
    }
}

pub fn __std_slice_contains<T: PartialEq>(s: &[T], x: &T) -> bool {
    let mut i = 0;
    while i < s.len() {
        if &s[i] == x {
            return true;
        }
        i += 1;
    }
    false
}

pub fn __std_str_trim(s: &str) -> &str {
    let mut start = 0;
    for (i, c) in s.chars().enumerate() {
        if c == ' ' || c == '\n' || c == '\t' || c == '\r' {
            start = i + 1;
        } else {
            break;
        }
    }
    let mut end = start;
    for (i, c) in s.chars().enumerate() {
        if !(c == ' ' || c == '\n' || c == '\t' || c == '\r') {
            end = i + 1;
        }
    }
    &s[start..end]
}

pub fn __std_str_starts_with(s: &str, pat: &str) -> bool {
    if pat.len() > s.len() {
        return false;
    }
    &s[..pat.len()] == pat
}

pub fn __std_str_ends_with(s: &str, pat: &str) -> bool {
    if pat.len() > s.len() {
        return false;
    }
    &s[s.len() - pat.len()..] == pat
}

pub fn __std_str_contains(s: &str, pat: &str) -> bool {
    if pat.len() == 0 {
        return true;
    }
    if pat.len() > s.len() {
        return false;
    }
    let mut i = 0;
    while i + pat.len() <= s.len() {
        if &s[i..i + pat.len()] == pat {
            return true;
        }
        i += 1;
    }
    false
}

pub fn __std_str_replace(s: &str, from: &str, to: &str) -> String {

    let mut out = String::new();
    if from.len() == 0 {
        out.push_str(s);
        return out;
    }
    let mut i = 0;
    while i < s.len() {
        if i + from.len() <= s.len() && &s[i..i + from.len()] == from {
            out.push_str(to);
            i += from.len();
        } else {
            out.push_str(&s[i..i + 1]);
            i += 1;
        }
    }
    out
}

pub fn __std_str_split<'a>(s: &'a str, delim: &str) -> Vec<&'a str> {
    let mut parts: Vec<&str> = Vec::new();
    if delim.len() == 0 {
        parts.push(s);
        return parts;
    }
    let mut start = 0;
    let mut i = 0;
    while i + delim.len() <= s.len() {
        if &s[i..i + delim.len()] == delim {
            parts.push(&s[start..i]);
            i += delim.len();
            start = i;
        } else {
            i += 1;
        }
    }
    parts.push(&s[start..]);
    parts
}

pub fn __std_str_to_string(s: &str) -> String {
    let mut out = String::new();
    out.push_str(s);
    out
}
"#;

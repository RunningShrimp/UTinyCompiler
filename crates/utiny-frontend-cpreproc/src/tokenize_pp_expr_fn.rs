use super::*;

pub(crate) fn tokenize_pp_expr(s: &str) -> Vec<String> {
    let mut toks = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let rest = &s[i..];
        if let Some(op) = ["||", "&&", "==", "!=", "<=", ">=", "<<", ">>"]
            .into_iter()
            .find(|o| rest.starts_with(o))
        {
            toks.push(op.to_owned());
            i += op.len();
            continue;
        }
        if b[i].is_ascii_alphanumeric() || b[i] == b'_' {
            let start = i;
            i += 1;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            toks.push(s[start..i].to_owned());
            continue;
        }
        if b[i] == b'\'' {
            let start = i;
            i += 1;
            while i < b.len() {
                if b[i] == b'\\' && i + 1 < b.len() {
                    i += 2;
                    continue;
                }
                if b[i] == b'\'' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            toks.push(s[start..i].to_owned());
            continue;
        }
        toks.push((b[i] as char).to_string());
        i += 1;
    }
    toks
}

pub(crate) struct PpExprParser<'a> {
    pub(crate) toks: &'a [String],
    pub(crate) pos: usize,
    pub(crate) file: &'a str,
    pub(crate) span: &'a Range<usize>,
}

impl<'a> PpExprParser<'a> {
    pub(crate) fn new(toks: &'a [String], file: &'a str, span: &'a Range<usize>) -> Self {
        Self {
            toks,
            pos: 0,
            file,
            span,
        }
    }
}

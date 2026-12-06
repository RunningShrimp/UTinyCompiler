//! Python-compatible value rendering (`str`/`repr` formatting).

use super::*;

impl DynArena {
    pub fn format_val(&self, v: &DynVal, repr: bool, depth: usize) -> String {
        if depth > 16 {
            return "...".to_owned();
        }
        match v {
            DynVal::Null => "None".to_owned(),
            DynVal::Bool(b) => if *b { "True" } else { "False" }.to_owned(),
            DynVal::Int(n) => n.to_decimal(),
            DynVal::Float(bits) => format_py_float(f64::from_bits(*bits)),
            DynVal::Complex { re_bits, im_bits } => {
                let re = f64::from_bits(*re_bits);
                let im = f64::from_bits(*im_bits);
                if re == 0.0 && re.is_sign_positive() {
                    format!("{}j", format_py_float_compact(im))
                } else {
                    let sign = if im < 0.0 { "" } else { "+" };
                    format!(
                        "({}{sign}{}j)",
                        format_py_float_compact(re),
                        format_py_float_compact(im)
                    )
                }
            }
            DynVal::Str(bytes) => {
                let s = String::from_utf8_lossy(bytes).into_owned();
                if repr { format_py_str_repr(&s) } else { s }
            }
            DynVal::Bytes(bytes) => {
                let mut out = String::from("b'");
                for &b in bytes {
                    match b {
                        b'\\' => out.push_str("\\\\"),
                        b'\'' => out.push_str("\\'"),
                        b'\n' => out.push_str("\\n"),
                        b'\r' => out.push_str("\\r"),
                        b'\t' => out.push_str("\\t"),
                        0x20..=0x7e => out.push(b as char),
                        _ => out.push_str(&format!("\\x{b:02x}")),
                    }
                }
                out.push('\'');
                out
            }
            DynVal::Tuple(items) => {
                if items.is_empty() {
                    "()".to_owned()
                } else if items.len() == 1 {
                    format!("({},)", self.format_val(&items[0], true, depth + 1))
                } else {
                    let inner: Vec<String> = items
                        .iter()
                        .map(|x| self.format_val(x, true, depth + 1))
                        .collect();
                    format!("({})", inner.join(", "))
                }
            }
            DynVal::List(id) => {
                let items = self.list(*id).map(Vec::as_slice).unwrap_or(&[]);
                let inner: Vec<String> = items
                    .iter()
                    .map(|x| self.format_val(x, true, depth + 1))
                    .collect();
                format!("[{}]", inner.join(", "))
            }
            DynVal::Dict(id) => {
                let entries = self.dict(*id).map(Vec::as_slice).unwrap_or(&[]);
                let inner: Vec<String> = entries
                    .iter()
                    .map(|(_, k, val)| {
                        format!(
                            "{}: {}",
                            self.format_val(k, true, depth + 1),
                            self.format_val(val, true, depth + 1)
                        )
                    })
                    .collect();
                format!("{{{}}}", inner.join(", "))
            }
            DynVal::Set(id) => {
                let entries = self.set(*id).map(Vec::as_slice).unwrap_or(&[]);
                if entries.is_empty() {
                    "set()".to_owned()
                } else {
                    let inner: Vec<String> = entries
                        .iter()
                        .map(|(_, k)| self.format_val(k, true, depth + 1))
                        .collect();
                    format!("{{{}}}", inner.join(", "))
                }
            }
            DynVal::Object { class_id, .. } => format!("<object class#{class_id}>"),
            DynVal::Func { function, .. } => format!("<function #{function}>"),
        }
    }
}

fn format_py_float(x: f64) -> String {
    if x.is_nan() {
        "nan".to_owned()
    } else if x.is_infinite() {
        if x.is_sign_positive() {
            "inf".to_owned()
        } else {
            "-inf".to_owned()
        }
    } else if x == 0.0 {
        if x.is_sign_negative() {
            "-0.0".to_owned()
        } else {
            "0.0".to_owned()
        }
    } else {
        let s = format!("{x}");
        if s.contains('.') || s.contains('e') || s.contains('E') {
            s
        } else {
            format!("{s}.0")
        }
    }
}

fn format_py_float_compact(x: f64) -> String {
    if x.fract() == 0.0 && x.is_finite() && x.abs() < 1e16 {
        format!("{}", x as i64)
    } else {
        format!("{x}")
    }
}

fn format_py_str_repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::new();
    out.push(quote);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(quote);
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

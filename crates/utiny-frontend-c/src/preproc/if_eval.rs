//! ISO C11/C23/GNU11 `#if` / `#elif` constant-expression evaluator (`§6.10.1`).
//!
//! Resolves `defined`, `__has_include`, `__has_include_next`, `__has_builtin`,
//! `__has_attribute`, `__has_c_attribute`, `__has_feature`, and `__has_extension`
//! before macro-expanding remaining tokens, then evaluates 64-bit signed/unsigned
//! arithmetic with true short-circuiting for `&&`, `||`, and `?:`.

use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_frontend_kit::diag::syntax_error;

use crate::preproc::directives::{
    IncludeQuery, is_known_attribute, is_known_builtin, is_known_c_attribute, is_known_feature,
};
use crate::preproc::lexer::{PpLocation, PpToken, PpTokenKind};
use crate::preproc::macro_expand::ExpandState;

/// 64-bit integer value obeying `intmax_t` / `uintmax_t` promotion rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PpVal {
    pub bits: u64,
    pub signed: bool,
}

impl PpVal {
    pub const fn signed(v: i64) -> Self {
        Self {
            bits: v as u64,
            signed: true,
        }
    }

    pub const fn unsigned(v: u64) -> Self {
        Self {
            bits: v,
            signed: false,
        }
    }

    pub const fn is_true(self) -> bool {
        self.bits != 0
    }

    fn as_i64(self) -> i64 {
        self.bits as i64
    }

    fn common_signed(a: Self, b: Self) -> bool {
        a.signed && b.signed
    }
}

/// Evaluates the token slice following `#if` or `#elif`.
pub fn eval_if_expr(
    tokens: &[PpToken],
    err_loc: &PpLocation,
    expand: &mut ExpandState<'_>,
    is_c23: bool,
    char_unsigned: bool,
    mut include_query: impl FnMut(IncludeQuery<'_>) -> bool,
) -> bool {
    if tokens.is_empty() {
        expand.diagnostics.push_boxed(syntax_error(
            "E-C-PREPROC",
            "expected expression after `#if` / `#elif`",
            err_loc.to_source_span(),
            "provide a constant integer expression",
        ));
        return false;
    }

    // Step 1: resolve direct `defined` and `__has_*` probes while preserving macro operands.
    let pre = preprocess_if_tokens(tokens, expand, is_c23, &mut include_query);
    // Step 2: macro-expand remaining tokens, preserving operands of macro-expanded `defined`.
    let expanded = expand.expand_if_tokens(pre);
    // Step 3: resolve any `defined` operator produced via macro expansion (GCC/Clang compatibility).
    let expanded = resolve_defined_after_expand(expanded, expand);
    // Step 4: replace any remaining identifiers (C23 `true` -> `1`, else `0`).
    let normalized: Vec<PpToken> = expanded
        .into_iter()
        .filter(|t| !t.placemarker)
        .map(|mut t| {
            if t.kind == PpTokenKind::Ident {
                let val = if is_c23 && t.text.as_ref() == "true" {
                    1
                } else {
                    0
                };
                t.kind = PpTokenKind::Number;
                t.text = crate::preproc::lexer::intern_small_num(val);
            }
            t
        })
        .collect();

    if normalized.is_empty() {
        expand.diagnostics.push_boxed(syntax_error(
            "E-C-PREPROC",
            "expression in `#if` / `#elif` expanded to nothing",
            err_loc.to_source_span(),
            "provide a constant integer expression",
        ));
        return false;
    }

    let mut parser = IfParser {
        tokens: &normalized,
        pos: 0,
        err_loc,
        char_unsigned,
        diagnostics: expand.diagnostics,
    };
    let val = parser.parse_comma(true);
    if parser.pos < parser.tokens.len() {
        let extra = &parser.tokens[parser.pos];
        parser.diagnostics.push_boxed(syntax_error(
            "E-C-PREPROC",
            format!("unexpected token `{}` in `#if` expression", extra.text),
            extra.loc.to_source_span(),
            "check `#if` operator syntax and balanced parentheses",
        ));
    }
    val.is_true()
}

fn make_num_tok(val: u64, loc: &PpLocation) -> PpToken {
    PpToken {
        kind: PpTokenKind::Number,
        text: crate::preproc::lexer::intern_small_num(val),
        loc: loc.clone(),
        leading_space: true,
        at_bol: false,
        hide_set: None,
        placemarker: false,
    }
}

fn preprocess_if_tokens(
    tokens: &[PpToken],
    expand: &mut ExpandState<'_>,
    is_c23: bool,
    include_query: &mut impl FnMut(IncludeQuery<'_>) -> bool,
) -> Vec<PpToken> {
    let mut out = Vec::with_capacity(tokens.len());
    let mut i = 0usize;
    while i < tokens.len() {
        let tok = &tokens[i];
        if tok.kind == PpTokenKind::Ident {
            if tok.text.as_ref() == "defined" {
                let (val, next_i) = consume_defined(tokens, i, expand);
                out.push(make_num_tok(u64::from(val), &tok.loc));
                i = next_i;
                continue;
            }
            if matches!(
                tok.text.as_ref(),
                "__has_include"
                    | "__has_include_next"
                    | "__has_builtin"
                    | "__has_attribute"
                    | "__has_c_attribute"
                    | "__has_feature"
                    | "__has_extension"
                    | "__building_module"
                    | "__has_declspec_attribute"
                    | "__has_cpp_attribute"
                    | "__is_identifier"
            ) {
                if let Some((val, next_i)) =
                    consume_has_query(tokens, i, expand, is_c23, include_query)
                {
                    out.push(make_num_tok(val, &tok.loc));
                    i = next_i;
                    continue;
                }
            }
        }
        out.push(tok.clone());
        i += 1;
    }
    out
}

fn resolve_defined_after_expand(
    tokens: Vec<PpToken>,
    expand: &mut ExpandState<'_>,
) -> Vec<PpToken> {
    if !tokens.iter().any(|t| t.is_ident("defined")) {
        return tokens;
    }
    let mut out = Vec::with_capacity(tokens.len());
    let mut i = 0usize;
    while i < tokens.len() {
        if tokens[i].is_ident("defined") {
            let (val, next_i) = consume_defined(&tokens, i, expand);
            out.push(make_num_tok(u64::from(val), &tokens[i].loc));
            i = next_i;
            continue;
        }
        out.push(tokens[i].clone());
        i += 1;
    }
    out
}

fn consume_defined(tokens: &[PpToken], idx: usize, expand: &mut ExpandState<'_>) -> (bool, usize) {
    let Some(next) = tokens.get(idx + 1) else {
        expand.diagnostics.push_boxed(syntax_error(
            "E-C-PREPROC",
            "expected macro name after `defined`",
            tokens[idx].loc.to_source_span(),
            "use `defined(MACRO)` or `defined MACRO`",
        ));
        return (false, idx + 1);
    };
    if next.is_punct("(") {
        let Some(name_tok) = tokens.get(idx + 2) else {
            return (false, idx + 2);
        };
        let is_def =
            name_tok.kind == PpTokenKind::Ident && expand.macros.is_defined(&name_tok.text);
        let rp_idx = if tokens.get(idx + 3).is_some_and(|t| t.is_punct(")")) {
            idx + 4
        } else {
            expand.diagnostics.push_boxed(syntax_error(
                "E-C-PREPROC",
                "expected `)` after macro name in `defined(...)`",
                name_tok.loc.to_source_span(),
                "close the `defined(MACRO)` expression",
            ));
            idx + 3
        };
        return (is_def, rp_idx);
    }
    if next.kind == PpTokenKind::Ident {
        return (expand.macros.is_defined(&next.text), idx + 2);
    }
    (false, idx + 2)
}

fn is_c_keyword(name: &str, is_c23: bool) -> bool {
    let base = matches!(
        name,
        "auto"
            | "break"
            | "case"
            | "char"
            | "const"
            | "continue"
            | "default"
            | "do"
            | "double"
            | "else"
            | "enum"
            | "extern"
            | "float"
            | "for"
            | "goto"
            | "if"
            | "inline"
            | "int"
            | "long"
            | "register"
            | "restrict"
            | "return"
            | "short"
            | "signed"
            | "sizeof"
            | "static"
            | "struct"
            | "switch"
            | "typedef"
            | "union"
            | "unsigned"
            | "void"
            | "volatile"
            | "while"
            | "_Alignas"
            | "_Alignof"
            | "_Atomic"
            | "_Bool"
            | "_Complex"
            | "_Generic"
            | "_Imaginary"
            | "_Noreturn"
            | "_Static_assert"
            | "_Thread_local"
    );
    if base {
        return true;
    }
    is_c23
        && matches!(
            name,
            "alignas"
                | "alignof"
                | "bool"
                | "constexpr"
                | "false"
                | "nullptr"
                | "static_assert"
                | "thread_local"
                | "true"
                | "typeof"
                | "typeof_unqual"
                | "_BitInt"
                | "_Decimal32"
                | "_Decimal64"
                | "_Decimal128"
        )
}

fn consume_has_query(
    tokens: &[PpToken],
    idx: usize,
    expand: &mut ExpandState<'_>,
    is_c23: bool,
    include_query: &mut impl FnMut(IncludeQuery<'_>) -> bool,
) -> Option<(u64, usize)> {
    let kind = tokens[idx].text.as_ref();
    if !tokens.get(idx + 1).is_some_and(|t| t.is_punct("(")) {
        return None;
    }
    let mut depth = 1usize;
    let mut j = idx + 2;
    while j < tokens.len() && depth > 0 {
        if tokens[j].is_punct("(") {
            depth += 1;
        } else if tokens[j].is_punct(")") {
            depth -= 1;
            if depth == 0 {
                break;
            }
        }
        j += 1;
    }
    let inner = &tokens[idx + 2..j];
    let next_i = (j + 1).min(tokens.len());

    let val: u64 = match kind {
        "__has_include" | "__has_include_next" => {
            let is_next = kind == "__has_include_next";
            let (name, is_angle) = parse_has_include_arg(inner, expand)?;
            u64::from(include_query(IncludeQuery {
                name: &name,
                is_angle,
                is_next,
            }))
        }
        "__has_builtin" => {
            let name = inner
                .iter()
                .find(|t| t.kind == PpTokenKind::Ident)
                .map(|t| t.text.as_ref());
            u64::from(name.is_some_and(is_known_builtin))
        }
        "__has_attribute" => {
            let name = inner
                .iter()
                .find(|t| t.kind == PpTokenKind::Ident)
                .map(|t| t.text.as_ref());
            u64::from(name.is_some_and(is_known_attribute))
        }
        "__has_c_attribute" => {
            let name = inner
                .iter()
                .find(|t| t.kind == PpTokenKind::Ident)
                .map(|t| t.text.as_ref());
            name.map_or(0, is_known_c_attribute)
        }
        "__has_feature" | "__has_extension" => {
            let name = inner
                .iter()
                .find(|t| t.kind == PpTokenKind::Ident)
                .map(|t| t.text.as_ref());
            u64::from(name.is_some_and(is_known_feature))
        }
        "__is_identifier" => {
            let name = inner
                .iter()
                .find(|t| t.kind == PpTokenKind::Ident)
                .map(|t| t.text.as_ref());
            u64::from(name.is_some_and(|n| !is_c_keyword(n, is_c23)))
        }
        _ => 0,
    };
    Some((val, next_i))
}

fn parse_has_include_arg(
    inner: &[PpToken],
    expand: &mut ExpandState<'_>,
) -> Option<(String, bool)> {
    if inner.is_empty() {
        return None;
    }
    if inner.len() == 1 {
        if inner[0].kind == PpTokenKind::HeaderName {
            let s = inner[0].text.as_ref();
            let name = s
                .strip_prefix('<')
                .and_then(|x| x.strip_suffix('>'))
                .unwrap_or(s);
            return Some((name.to_owned(), true));
        }
        if inner[0].kind == PpTokenKind::StringLit {
            let s = inner[0].text.as_ref();
            let name = s
                .strip_prefix('"')
                .and_then(|x| x.strip_suffix('"'))
                .unwrap_or(s);
            return Some((name.to_owned(), false));
        }
    }
    if inner.first().is_some_and(|t| t.is_punct("<"))
        && inner.last().is_some_and(|t| t.is_punct(">"))
    {
        let mut s = String::new();
        for t in &inner[1..inner.len() - 1] {
            s.push_str(&t.text);
        }
        return Some((s, true));
    }
    // Macro operand case: expand first.
    let exp = expand.expand_tokens(inner.to_vec());
    if exp.len() == 1 && exp[0].kind == PpTokenKind::StringLit {
        let s = exp[0].text.as_ref();
        let name = s
            .strip_prefix('"')
            .and_then(|x| x.strip_suffix('"'))
            .unwrap_or(s);
        return Some((name.to_owned(), false));
    }
    if exp.len() == 1 && exp[0].kind == PpTokenKind::HeaderName {
        let s = exp[0].text.as_ref();
        let name = s
            .strip_prefix('<')
            .and_then(|x| x.strip_suffix('>'))
            .unwrap_or(s);
        return Some((name.to_owned(), true));
    }
    if exp.first().is_some_and(|t| t.is_punct("<")) && exp.last().is_some_and(|t| t.is_punct(">")) {
        let mut s = String::new();
        for t in &exp[1..exp.len() - 1] {
            s.push_str(&t.text);
        }
        return Some((s, true));
    }
    None
}

struct IfParser<'a> {
    tokens: &'a [PpToken],
    pos: usize,
    err_loc: &'a PpLocation,
    char_unsigned: bool,
    diagnostics: &'a mut DiagnosticBag,
}

impl<'a> IfParser<'a> {
    fn peek(&self) -> Option<&'a PpToken> {
        self.tokens.get(self.pos)
    }

    fn eat_punct(&mut self, p: &str) -> bool {
        if self.peek().is_some_and(|t| t.is_punct(p)) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn parse_comma(&mut self, eval: bool) -> PpVal {
        let mut v = self.parse_ternary(eval);
        while self.eat_punct(",") {
            v = self.parse_ternary(eval);
        }
        v
    }

    fn parse_ternary(&mut self, eval: bool) -> PpVal {
        let cond = self.parse_log_or(eval);
        if self.eat_punct("?") {
            let then_v = self.parse_comma(eval && cond.is_true());
            if !self.eat_punct(":") && eval {
                self.diagnostics.push_boxed(syntax_error(
                    "E-C-PREPROC",
                    "expected `:` in ternary `#if` expression",
                    self.err_loc.to_source_span(),
                    "match `?` with `:`",
                ));
            }
            let else_v = self.parse_ternary(eval && !cond.is_true());
            let signed = PpVal::common_signed(then_v, else_v);
            let bits = if cond.is_true() {
                then_v.bits
            } else {
                else_v.bits
            };
            PpVal { bits, signed }
        } else {
            cond
        }
    }

    fn parse_log_or(&mut self, eval: bool) -> PpVal {
        let mut lhs = self.parse_log_and(eval);
        while self.eat_punct("||") {
            let rhs = self.parse_log_and(eval && !lhs.is_true());
            lhs = PpVal::signed(i64::from(lhs.is_true() || rhs.is_true()));
        }
        lhs
    }

    fn parse_log_and(&mut self, eval: bool) -> PpVal {
        let mut lhs = self.parse_bit_or(eval);
        while self.eat_punct("&&") {
            let rhs = self.parse_bit_or(eval && lhs.is_true());
            lhs = PpVal::signed(i64::from(lhs.is_true() && rhs.is_true()));
        }
        lhs
    }

    fn parse_bit_or(&mut self, eval: bool) -> PpVal {
        let mut lhs = self.parse_bit_xor(eval);
        while self.eat_punct("|") {
            let rhs = self.parse_bit_xor(eval);
            lhs = PpVal {
                bits: lhs.bits | rhs.bits,
                signed: PpVal::common_signed(lhs, rhs),
            };
        }
        lhs
    }

    fn parse_bit_xor(&mut self, eval: bool) -> PpVal {
        let mut lhs = self.parse_bit_and(eval);
        while self.eat_punct("^") {
            let rhs = self.parse_bit_and(eval);
            lhs = PpVal {
                bits: lhs.bits ^ rhs.bits,
                signed: PpVal::common_signed(lhs, rhs),
            };
        }
        lhs
    }

    fn parse_bit_and(&mut self, eval: bool) -> PpVal {
        let mut lhs = self.parse_eq(eval);
        while self.eat_punct("&") {
            let rhs = self.parse_eq(eval);
            lhs = PpVal {
                bits: lhs.bits & rhs.bits,
                signed: PpVal::common_signed(lhs, rhs),
            };
        }
        lhs
    }

    fn parse_eq(&mut self, eval: bool) -> PpVal {
        let mut lhs = self.parse_rel(eval);
        loop {
            if self.eat_punct("==") {
                let rhs = self.parse_rel(eval);
                lhs = PpVal::signed(i64::from(lhs.bits == rhs.bits));
            } else if self.eat_punct("!=") {
                let rhs = self.parse_rel(eval);
                lhs = PpVal::signed(i64::from(lhs.bits != rhs.bits));
            } else {
                break;
            }
        }
        lhs
    }

    fn parse_rel(&mut self, eval: bool) -> PpVal {
        let mut lhs = self.parse_shift(eval);
        loop {
            let op = if self.eat_punct("<") {
                0
            } else if self.eat_punct("<=") {
                1
            } else if self.eat_punct(">") {
                2
            } else if self.eat_punct(">=") {
                3
            } else {
                break;
            };
            let rhs = self.parse_shift(eval);
            let res = if PpVal::common_signed(lhs, rhs) {
                match op {
                    0 => lhs.as_i64() < rhs.as_i64(),
                    1 => lhs.as_i64() <= rhs.as_i64(),
                    2 => lhs.as_i64() > rhs.as_i64(),
                    _ => lhs.as_i64() >= rhs.as_i64(),
                }
            } else {
                match op {
                    0 => lhs.bits < rhs.bits,
                    1 => lhs.bits <= rhs.bits,
                    2 => lhs.bits > rhs.bits,
                    _ => lhs.bits >= rhs.bits,
                }
            };
            lhs = PpVal::signed(i64::from(res));
        }
        lhs
    }

    fn parse_shift(&mut self, eval: bool) -> PpVal {
        let mut lhs = self.parse_add(eval);
        loop {
            if self.eat_punct("<<") {
                let rhs = self.parse_add(eval);
                let sh = (rhs.bits & 63) as u32;
                lhs = PpVal {
                    bits: lhs.bits.wrapping_shl(sh),
                    signed: lhs.signed,
                };
            } else if self.eat_punct(">>") {
                let rhs = self.parse_add(eval);
                let sh = (rhs.bits & 63) as u32;
                let bits = if lhs.signed {
                    lhs.as_i64().wrapping_shr(sh) as u64
                } else {
                    lhs.bits.wrapping_shr(sh)
                };
                lhs = PpVal {
                    bits,
                    signed: lhs.signed,
                };
            } else {
                break;
            }
        }
        lhs
    }

    fn parse_add(&mut self, eval: bool) -> PpVal {
        let mut lhs = self.parse_mul(eval);
        loop {
            if self.eat_punct("+") {
                let rhs = self.parse_mul(eval);
                lhs = PpVal {
                    bits: lhs.bits.wrapping_add(rhs.bits),
                    signed: PpVal::common_signed(lhs, rhs),
                };
            } else if self.eat_punct("-") {
                let rhs = self.parse_mul(eval);
                lhs = PpVal {
                    bits: lhs.bits.wrapping_sub(rhs.bits),
                    signed: PpVal::common_signed(lhs, rhs),
                };
            } else {
                break;
            }
        }
        lhs
    }

    fn parse_mul(&mut self, eval: bool) -> PpVal {
        let mut lhs = self.parse_unary(eval);
        loop {
            let op = if self.eat_punct("*") {
                0
            } else if self.eat_punct("/") {
                1
            } else if self.eat_punct("%") {
                2
            } else {
                break;
            };
            let rhs = self.parse_unary(eval);
            if !eval {
                continue;
            }
            let signed = PpVal::common_signed(lhs, rhs);
            match op {
                0 => {
                    lhs = PpVal {
                        bits: lhs.bits.wrapping_mul(rhs.bits),
                        signed,
                    };
                }
                1 | 2 => {
                    if rhs.bits == 0 {
                        self.diagnostics.push_boxed(syntax_error(
                            "E-C-PREPROC",
                            "division by zero in `#if` expression",
                            self.err_loc.to_source_span(),
                            "guard divisor with a short-circuit condition or fix the constant",
                        ));
                        lhs = PpVal::signed(0);
                    } else if signed {
                        let bits = if op == 1 {
                            lhs.as_i64().wrapping_div(rhs.as_i64()) as u64
                        } else {
                            lhs.as_i64().wrapping_rem(rhs.as_i64()) as u64
                        };
                        lhs = PpVal { bits, signed: true };
                    } else {
                        let bits = if op == 1 {
                            lhs.bits.wrapping_div(rhs.bits)
                        } else {
                            lhs.bits.wrapping_rem(rhs.bits)
                        };
                        lhs = PpVal {
                            bits,
                            signed: false,
                        };
                    }
                }
                _ => unreachable!(),
            }
        }
        lhs
    }

    fn parse_unary(&mut self, eval: bool) -> PpVal {
        if self.eat_punct("+") {
            return self.parse_unary(eval);
        }
        if self.eat_punct("-") {
            let v = self.parse_unary(eval);
            return PpVal {
                bits: (0u64).wrapping_sub(v.bits),
                signed: v.signed,
            };
        }
        if self.eat_punct("~") {
            let v = self.parse_unary(eval);
            return PpVal {
                bits: !v.bits,
                signed: v.signed,
            };
        }
        if self.eat_punct("!") {
            let v = self.parse_unary(eval);
            return PpVal::signed(i64::from(!v.is_true()));
        }
        self.parse_primary(eval)
    }

    fn parse_primary(&mut self, eval: bool) -> PpVal {
        let Some(tok) = self.peek() else {
            if eval {
                self.diagnostics.push_boxed(syntax_error(
                    "E-C-PREPROC",
                    "unexpected end of `#if` expression",
                    self.err_loc.to_source_span(),
                    "complete the `#if` expression",
                ));
            }
            return PpVal::signed(0);
        };
        if tok.is_punct("(") {
            self.pos += 1;
            let v = self.parse_comma(eval);
            if !self.eat_punct(")") && eval {
                self.diagnostics.push_boxed(syntax_error(
                    "E-C-PREPROC",
                    "expected `)` in `#if` expression",
                    tok.loc.to_source_span(),
                    "balance parentheses in `#if`",
                ));
            }
            return v;
        }
        self.pos += 1;
        match tok.kind {
            PpTokenKind::Number => {
                if is_float_pp_number(&tok.text) {
                    if eval {
                        self.diagnostics.push_boxed(syntax_error(
                            "E-C-PREPROC",
                            format!("floating constant `{}` in `#if` expression", tok.text),
                            tok.loc.to_source_span(),
                            "use integer or character constant expressions in `#if`",
                        ));
                    }
                    return PpVal::signed(0);
                }
                parse_pp_int(&tok.text)
            }
            PpTokenKind::CharLit => parse_pp_char(&tok.text, self.char_unsigned),
            _ => {
                if eval {
                    self.diagnostics.push_boxed(syntax_error(
                        "E-C-PREPROC",
                        format!("invalid token `{}` in `#if` expression", tok.text),
                        tok.loc.to_source_span(),
                        "use integer or character constant expressions",
                    ));
                }
                PpVal::signed(0)
            }
        }
    }
}

fn is_float_pp_number(raw: &str) -> bool {
    let is_hex = raw.starts_with("0x") || raw.starts_with("0X");
    raw.chars().any(|c| match c {
        '.' | 'p' | 'P' => true,
        'e' | 'E' => !is_hex,
        _ => false,
    })
}

/// Parses an integer preprocessing literal into a signed/unsigned 64-bit [`PpVal`].
pub fn parse_pp_int(raw: &str) -> PpVal {
    let mut s = raw.as_bytes();
    let mut unsigned = false;
    while let Some(&last) = s.last() {
        match last {
            b'u' | b'U' => {
                unsigned = true;
                s = &s[..s.len() - 1];
            }
            b'l' | b'L' | b'z' | b'Z' | b'w' | b'W' | b'b' | b'B' => {
                s = &s[..s.len() - 1];
            }
            _ => break,
        }
    }
    let cleaned: String = std::str::from_utf8(s)
        .unwrap_or("0")
        .chars()
        .filter(|c| *c != '\'')
        .collect();
    let (radix, digits) = if let Some(rest) = cleaned
        .strip_prefix("0x")
        .or_else(|| cleaned.strip_prefix("0X"))
    {
        (16u32, rest)
    } else if let Some(rest) = cleaned
        .strip_prefix("0b")
        .or_else(|| cleaned.strip_prefix("0B"))
    {
        (2u32, rest)
    } else if cleaned.len() > 1 && cleaned.starts_with('0') {
        (8u32, &cleaned[1..])
    } else {
        (10u32, cleaned.as_str())
    };
    let mut val = 0u64;
    for ch in digits.chars() {
        let Some(d) = ch.to_digit(radix) else {
            break;
        };
        val = val
            .wrapping_mul(u64::from(radix))
            .wrapping_add(u64::from(d));
    }
    // ISO C11 §6.4.4.1 / §6.10.1: literals exceeding i64::MAX promote to unsigned.
    if !unsigned && val > i64::MAX as u64 {
        unsigned = true;
    }
    PpVal {
        bits: val,
        signed: !unsigned,
    }
}

/// Parses a character literal (`'A'`, `'\n'`, `'\x41'`, `'\101'`, `L'...'`, etc.).
pub fn parse_pp_char(raw: &str, char_unsigned: bool) -> PpVal {
    let (prefixed, s) = if let Some(rest) = raw.strip_prefix('L') {
        (true, rest)
    } else if let Some(rest) = raw.strip_prefix("u8") {
        (true, rest)
    } else if let Some(rest) = raw.strip_prefix('u') {
        (true, rest)
    } else if let Some(rest) = raw.strip_prefix('U') {
        (true, rest)
    } else {
        (false, raw)
    };
    let inner = s
        .strip_prefix('\'')
        .and_then(|x| x.strip_suffix('\''))
        .unwrap_or(s);
    let mut chars = inner.chars().peekable();
    let Some(c) = chars.next() else {
        return PpVal::signed(0);
    };
    let val: u64 = if c != '\\' {
        u64::from(c as u32)
    } else {
        match chars.next() {
            Some('a') => 0x07,
            Some('b') => 0x08,
            Some('f') => 0x0c,
            Some('n') => 0x0a,
            Some('r') => 0x0d,
            Some('t') => 0x09,
            Some('v') => 0x0b,
            Some('\\') => b'\\' as u64,
            Some('\'') => b'\'' as u64,
            Some('"') => b'"' as u64,
            Some('?') => b'?' as u64,
            Some('x') => {
                let mut acc = 0u64;
                while let Some(&nc) = chars.peek() {
                    let Some(d) = nc.to_digit(16) else { break };
                    acc = acc.wrapping_mul(16).wrapping_add(u64::from(d));
                    let _ = chars.next();
                }
                acc
            }
            Some('u') | Some('U') => {
                let mut acc = 0u64;
                while let Some(&nc) = chars.peek() {
                    let Some(d) = nc.to_digit(16) else { break };
                    acc = acc.wrapping_mul(16).wrapping_add(u64::from(d));
                    let _ = chars.next();
                }
                acc
            }
            Some(d0 @ '0'..='7') => {
                let mut acc = u64::from(d0 as u8 - b'0');
                for _ in 0..2 {
                    if let Some(&nc @ '0'..='7') = chars.peek() {
                        acc = acc * 8 + u64::from(nc as u8 - b'0');
                        let _ = chars.next();
                    } else {
                        break;
                    }
                }
                acc
            }
            Some(other) => u64::from(other as u32),
            None => 0,
        }
    };
    if !prefixed && !char_unsigned && val <= 0xff {
        PpVal::signed(i64::from((val as u8) as i8))
    } else {
        PpVal::signed(val as i64)
    }
}

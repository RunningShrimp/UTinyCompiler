use super::*;

use utiny_frontends_common::DepthGuard;

impl<'a> Parser<'a> {
    pub(super) fn parse_fstring_parts(
        &mut self,
        content: &str,
        raw: bool,
        body_offset: usize,
        out: &mut Vec<FStringPart>,
    ) {
        let bytes = content.as_bytes();
        let mut i = 0usize;
        let mut lit_buf = String::new();

        while i < bytes.len() {
            if bytes[i] == b'{' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                    lit_buf.push('{');
                    i += 2;
                    continue;
                }
                if !lit_buf.is_empty() {
                    let dec = unescape_fstring_chunk(&lit_buf, raw);
                    if !dec.is_empty() {
                        out.push(FStringPart::Literal(dec));
                    }
                    lit_buf.clear();
                }
                let expr_open = i;
                i += 1;
                let expr_start = i;
                // Scan matching `}` respecting nested quotes & brackets
                let mut depth = 1usize;
                let mut quote: Option<(u8, bool)> = None;
                let mut conv_pos: Option<usize> = None;
                let mut spec_pos: Option<usize> = None;
                let mut paren_d = 0usize;

                while i < bytes.len() && depth > 0 {
                    let b = bytes[i];
                    if let Some((q, tri)) = quote {
                        if b == b'\\' && i + 1 < bytes.len() {
                            i += 2;
                            continue;
                        }
                        if b == q {
                            if tri {
                                if i + 2 < bytes.len() && bytes[i + 1] == q && bytes[i + 2] == q {
                                    i += 3;
                                    quote = None;
                                    continue;
                                }
                            } else {
                                i += 1;
                                quote = None;
                                continue;
                            }
                        }
                        i += 1;
                        continue;
                    }
                    match b {
                        b'\'' | b'"' => {
                            let tri = i + 2 < bytes.len() && bytes[i + 1] == b && bytes[i + 2] == b;
                            i += if tri { 3 } else { 1 };
                            quote = Some((b, tri));
                        }
                        b'(' | b'[' => {
                            paren_d += 1;
                            i += 1;
                        }
                        b')' | b']' => {
                            paren_d = paren_d.saturating_sub(1);
                            i += 1;
                        }
                        b'{' => {
                            depth += 1;
                            i += 1;
                        }
                        b'}' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                            i += 1;
                        }
                        b'!' if depth == 1
                            && paren_d == 0
                            && spec_pos.is_none()
                            && i + 1 < bytes.len()
                            && bytes[i + 1] != b'=' =>
                        {
                            conv_pos = Some(i);
                            i += 1;
                        }
                        b':' if depth == 1
                            && paren_d == 0
                            && spec_pos.is_none()
                            && !(i + 1 < bytes.len() && bytes[i + 1] == b'=') =>
                        {
                            spec_pos = Some(i);
                            i += 1;
                        }
                        _ => i += 1,
                    }
                }
                if depth != 0 {
                    self.err_syntax(
                        (body_offset + expr_open)..(body_offset + bytes.len()),
                        "unclosed `{` in f-string",
                        "add matching `}` or double `{{` for a literal brace",
                    );
                    break;
                }
                let expr_close = i;
                i += 1; // consume `}`

                let expr_end = conv_pos.or(spec_pos).unwrap_or(expr_close);
                let mut expr_slice = &content[expr_start..expr_end];
                let mut conversion = None;
                if let Some(cp) = conv_pos {
                    let conv_end = spec_pos.unwrap_or(expr_close);
                    let cstr = content[cp + 1..conv_end].trim();
                    match cstr {
                        "s" => conversion = Some('s'),
                        "r" => conversion = Some('r'),
                        "a" => conversion = Some('a'),
                        _ => {
                            self.err_syntax(
                                (body_offset + cp)..(body_offset + conv_end),
                                format!("invalid f-string conversion `!{cstr}`"),
                                "use `!s`, `!r`, or `!a`",
                            );
                        }
                    }
                }
                // Support debug `f"{x=}"` syntax cleanly
                let mut debug_prefix: Option<String> = None;
                let trimmed_end = expr_slice.trim_end();
                if let Some(stripped) = trimmed_end.strip_suffix('=') {
                    if !stripped.ends_with(['=', '!', '<', '>', ':']) {
                        debug_prefix = Some(expr_slice.to_owned());
                        expr_slice = stripped;
                        if conversion.is_none() && spec_pos.is_none() {
                            conversion = Some('r');
                        }
                    }
                }
                if let Some(pref) = debug_prefix {
                    out.push(FStringPart::Literal(pref));
                }

                let expr = self.parse_sub_expr(expr_slice, body_offset + expr_start);
                let format_spec = if let Some(sp) = spec_pos {
                    let spec_str = &content[sp + 1..expr_close];
                    let mut spec_parts = Vec::new();
                    self.parse_fstring_parts(spec_str, raw, body_offset + sp + 1, &mut spec_parts);
                    Some(spec_parts)
                } else {
                    None
                };
                out.push(FStringPart::FormattedValue {
                    expr,
                    conversion,
                    format_spec,
                });
            } else if bytes[i] == b'}' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'}' {
                    lit_buf.push('}');
                    i += 2;
                    continue;
                }
                self.err_syntax(
                    (body_offset + i)..(body_offset + i + 1),
                    "single `}` is not allowed in f-string",
                    "escape literal braces as `}}`",
                );
                i += 1;
            } else {
                let ch = content[i..].chars().next().unwrap_or('\0');
                lit_buf.push(ch);
                i += ch.len_utf8();
            }
        }
        if !lit_buf.is_empty() {
            let dec = unescape_fstring_chunk(&lit_buf, raw);
            if !dec.is_empty() {
                out.push(FStringPart::Literal(dec));
            }
        }
    }

    fn parse_sub_expr(&mut self, fragment: &str, base_offset: usize) -> Expr {
        if fragment.trim().is_empty() {
            self.err_syntax(
                base_offset..base_offset,
                "empty expression inside f-string `{}`",
                "provide a Python expression inside `{...}`",
            );
            return Expr {
                kind: ExprKind::Constant(Constant::Str(String::new())),
                span: base_offset..base_offset,
            };
        }
        let tokens = lex_fragment(self.file, fragment, base_offset, self.bag);
        let mut sub = Parser {
            file: self.file,
            tokens,
            pos: 0,
            depth: DepthGuard::resumed(self.depth.depth() + 1, MAX_PARSE_DEPTH),
            recovery_steps: self.recovery_steps,
            max_recovery: self.max_recovery,
            bag: self.bag,
        };
        let expr = sub.parse_star_expressions();
        self.recovery_steps = sub.recovery_steps;
        expr
    }

    pub(super) fn parse_paren_expr(&mut self) -> Expr {
        let start = self.advance().span.start; // `(`
        if self.eat(&TokenKind::RParen) {
            let end = self.prev_span().end;
            return Expr {
                kind: ExprKind::Tuple(Vec::new()),
                span: start..end,
            };
        }
        if matches!(self.peek(), TokenKind::Yield) {
            let y = self.parse_yield();
            self.expect(&TokenKind::RParen, "`)`");
            return Expr {
                kind: y.kind,
                span: start..self.prev_span().end,
            };
        }
        let first = self.parse_star_or_named_expr();
        if matches!(self.peek(), TokenKind::For) {
            let generators = self.parse_comprehensions();
            self.expect(&TokenKind::RParen, "`)`");
            let end = self.prev_span().end;
            return Expr {
                kind: ExprKind::GeneratorExp {
                    elt: Box::new(first),
                    generators,
                },
                span: start..end,
            };
        }
        if self.eat(&TokenKind::Comma) {
            let mut elts = vec![first];
            while !self.at_eof() && !matches!(self.peek(), TokenKind::RParen) {
                elts.push(self.parse_star_or_named_expr());
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::RParen, "`)`");
            let end = self.prev_span().end;
            return Expr {
                kind: ExprKind::Tuple(elts),
                span: start..end,
            };
        }
        self.expect(&TokenKind::RParen, "`)`");
        let end = self.prev_span().end;
        Expr {
            kind: first.kind,
            span: start..end,
        }
    }
}

use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_single_pattern_inner(&mut self, start: usize) -> Pattern {
        if self.eat(&TokenKind::DotDot) {
            if let Some(end_lit) = self.try_parse_pattern_lit() {
                let end = self.prev_end(start);
                return Pattern {
                    kind: PatternKind::Range {
                        start: None,
                        end: Some(end_lit),
                        inclusive: false,
                    },
                    span: self.span_from(start, end),
                };
            }
            return Pattern {
                kind: PatternKind::Rest,
                span: self.span_from(start, self.prev_end(start)),
            };
        }
        if self.eat(&TokenKind::DotDotEq) {
            let end_lit = self.try_parse_pattern_lit();
            let end = self.prev_end(start);
            return Pattern {
                kind: PatternKind::Range {
                    start: None,
                    end: end_lit,
                    inclusive: true,
                },
                span: self.span_from(start, end),
            };
        }
        if self.eat(&TokenKind::Amp) {
            let mutable = self.eat_kw("mut");
            let inner = self.parse_single_pattern();
            let end = self.prev_end(start);
            return Pattern {
                kind: PatternKind::Ref {
                    mutable,
                    inner: Box::new(inner),
                },
                span: self.span_from(start, end),
            };
        }
        if self.eat(&TokenKind::LParen) {
            let mut pats = Vec::new();
            while !self.at_eof() && !self.at(&TokenKind::RParen) {
                pats.push(self.parse_pattern());
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::RParen, "`)`");
            let end = self.prev_end(start);
            return Pattern {
                kind: PatternKind::Tuple(pats),
                span: self.span_from(start, end),
            };
        }
        if self.eat(&TokenKind::LBracket) {
            let mut pats = Vec::new();
            while !self.at_eof() && !self.at(&TokenKind::RBracket) {
                pats.push(self.parse_pattern());
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::RBracket, "`]`");
            let end = self.prev_end(start);
            return Pattern {
                kind: PatternKind::Slice(pats),
                span: self.span_from(start, end),
            };
        }
        // Literal or range pattern `a..=b` / `a..b`
        if let Some(lit) = self.try_parse_pattern_lit() {
            if self.eat(&TokenKind::DotDotEq) || self.eat(&TokenKind::DotDotDot) {
                let end_lit = self.try_parse_pattern_lit();
                let end = self.prev_end(start);
                return Pattern {
                    kind: PatternKind::Range {
                        start: Some(lit),
                        end: end_lit,
                        inclusive: true,
                    },
                    span: self.span_from(start, end),
                };
            }
            if self.eat(&TokenKind::DotDot) {
                let end_lit = self.try_parse_pattern_lit();
                let end = self.prev_end(start);
                return Pattern {
                    kind: PatternKind::Range {
                        start: Some(lit),
                        end: end_lit,
                        inclusive: false,
                    },
                    span: self.span_from(start, end),
                };
            }
            let end = self.prev_end(start);
            return Pattern {
                kind: PatternKind::Lit(lit),
                span: self.span_from(start, end),
            };
        }
        if self.at_kw("_") {
            self.advance();
            return Pattern {
                kind: PatternKind::Wildcard,
                span: self.span_from(start, self.prev_end(start)),
            };
        }

        // `[ref] [mut] ident` OR path / tuple-struct / struct pattern
        let by_ref = self.eat_kw("ref");
        let mut_span = if self.at_kw("mut") {
            let ms = self.cur_span();
            self.advance();
            Some(ms)
        } else {
            None
        };
        let mutable = mut_span.is_some();

        let Some((first, _)) = self.expect_ident("pattern") else {
            return Pattern {
                kind: PatternKind::Wildcard,
                span: self.span_from(start, self.prev_end(start)),
            };
        };

        if !by_ref
            && !mutable
            && (self.at(&TokenKind::ColonColon)
                || self.at(&TokenKind::LParen)
                || self.at(&TokenKind::LBrace))
        {
            let mut path = vec![first];
            while self.eat(&TokenKind::ColonColon) {
                if let Some((seg, _)) = self.expect_ident("path segment") {
                    path.push(seg);
                } else {
                    break;
                }
            }
            if self.eat(&TokenKind::LParen) {
                let mut fields = Vec::new();
                while !self.at_eof() && !self.at(&TokenKind::RParen) {
                    fields.push(self.parse_pattern());
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RParen, "`)`");
                let end = self.prev_end(start);
                return Pattern {
                    kind: PatternKind::TupleStruct { path, fields },
                    span: self.span_from(start, end),
                };
            }
            if self.eat(&TokenKind::LBrace) {
                let mut fields = Vec::new();
                let mut has_rest = false;
                while !self.at_eof() && !self.at(&TokenKind::RBrace) {
                    if self.eat(&TokenKind::DotDot) {
                        has_rest = true;
                        let _ = self.eat(&TokenKind::Comma);
                        break;
                    }
                    let fstart = self.cur_span().start;
                    let f_ref = self.eat_kw("ref");
                    let f_mut_span = if self.at_kw("mut") {
                        let ms = self.cur_span();
                        self.advance();
                        Some(ms)
                    } else {
                        None
                    };
                    let Some((fname, fspan)) = self.expect_ident("field pattern") else {
                        break;
                    };
                    let fpat = if !f_ref && f_mut_span.is_none() && self.eat(&TokenKind::Colon) {
                        self.parse_pattern()
                    } else {
                        Pattern {
                            kind: PatternKind::Binding {
                                by_ref: f_ref,
                                mutable: f_mut_span.is_some(),
                                mut_span: f_mut_span,
                                name: fname.clone(),
                                subpat: None,
                            },
                            span: fspan,
                        }
                    };
                    let fend = self.prev_end(fstart);
                    fields.push(FieldPattern {
                        name: fname,
                        pat: fpat,
                        span: self.span_from(fstart, fend),
                    });
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RBrace, "`}`");
                let end = self.prev_end(start);
                return Pattern {
                    kind: PatternKind::Struct {
                        path,
                        fields,
                        has_rest,
                    },
                    span: self.span_from(start, end),
                };
            }
            let end = self.prev_end(start);
            return Pattern {
                kind: PatternKind::Path(path),
                span: self.span_from(start, end),
            };
        }

        let subpat = if self.eat(&TokenKind::At) {
            Some(Box::new(self.parse_single_pattern()))
        } else {
            None
        };
        let end = self.prev_end(start);
        Pattern {
            kind: PatternKind::Binding {
                by_ref,
                mutable,
                mut_span,
                name: first,
                subpat,
            },
            span: self.span_from(start, end),
        }
    }
}

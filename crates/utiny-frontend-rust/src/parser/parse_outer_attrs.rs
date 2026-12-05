use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_outer_attrs(&mut self) -> Vec<Attr> {
        let mut attrs = Vec::new();
        while self.at(&TokenKind::Pound) && self.peek_n(1).kind == TokenKind::LBracket {
            if let Some(a) = self.parse_attr(false) {
                attrs.push(a);
            } else {
                break;
            }
        }
        attrs
    }

    pub(super) fn parse_attr(&mut self, inner: bool) -> Option<Attr> {
        let start = self.cur_span().start;
        self.expect(&TokenKind::Pound, "`#`");
        if inner {
            self.expect(&TokenKind::Bang, "`!`");
        }
        if !self.expect(&TokenKind::LBracket, "`[`") {
            return None;
        }
        let mut raw_tokens = Vec::new();
        let mut depth = 1_usize;
        while !self.at_eof() && depth > 0 {
            let tok = self.advance();
            match tok.kind {
                TokenKind::LBracket => {
                    depth += 1;
                    raw_tokens.push(tok);
                }
                TokenKind::RBracket => {
                    depth -= 1;
                    if depth > 0 {
                        raw_tokens.push(tok);
                    }
                }
                _ => raw_tokens.push(tok),
            }
        }
        let end = self
            .tokens
            .get(self.pos.saturating_sub(1))
            .map_or(start, |t| t.span.end);
        let name = match raw_tokens.first().map(|t| &t.kind) {
            Some(TokenKind::Ident(s)) => s.clone(),
            _ => String::new(),
        };
        let mut args = Vec::new();
        if raw_tokens.len() >= 3 && raw_tokens[1].kind == TokenKind::LParen {
            for t in &raw_tokens[2..] {
                if let TokenKind::Ident(s) = &t.kind {
                    args.push(s.clone());
                }
            }
        }
        Some(Attr {
            name,
            args,
            raw_tokens,
            span: SourceSpan {
                file: self.file.clone(),
                start,
                end,
            },
        })
    }

    pub(super) fn parse_visibility(&mut self) -> Visibility {
        if !self.eat_kw("pub") {
            return Visibility::Private;
        }
        if self.eat(&TokenKind::LParen) {
            let vis = if self.eat_kw("crate") {
                Visibility::PubCrate
            } else if self.eat_kw("super") {
                Visibility::PubSuper
            } else if self.eat_kw("self") {
                Visibility::PubSelf
            } else if self.eat_kw("in") {
                let mut segs = Vec::new();
                if let Some((first, _)) = self.expect_ident("visibility path") {
                    segs.push(first);
                    while self.eat(&TokenKind::ColonColon) {
                        if let Some((seg, _)) = self.expect_ident("visibility path segment") {
                            segs.push(seg);
                        }
                    }
                }
                Visibility::PubIn(segs)
            } else {
                Visibility::Pub
            };
            self.expect(&TokenKind::RParen, "`)`");
            vis
        } else {
            Visibility::Pub
        }
    }

    pub(super) fn parse_item(&mut self) -> Option<Item> {
        if !self.check_depth() {
            self.recover_to_item_boundary();
            return None;
        }
        self.depth += 1;
        let res = self.parse_item_inner();
        self.depth -= 1;
        res
    }

    fn parse_item_inner(&mut self) -> Option<Item> {
        let start = self.cur_span().start;
        let origin = self.cur_origin();
        let attrs = self.parse_outer_attrs();

        // Check custom proc-macro attributes (recognized_unsupported)
        if let Some(pm_attr) = attrs.iter().find(|a| {
            matches!(
                a.name.as_str(),
                "proc_macro" | "proc_macro_derive" | "proc_macro_attribute"
            )
        }) {
            let reason = format!(
                "custom procedural macro `#[{}]` is outside the Safe Rust 2024 specification (recognized_unsupported)",
                pm_attr.name
            );
            let pm_span = pm_attr.span.clone();
            // Still consume the attached item cleanly so parsing recovers
            let _ = self.parse_item_after_attrs(Vec::new(), start, origin.clone());
            return Some(Item {
                attrs,
                vis: Visibility::Private,
                kind: ItemKind::Unsupported { reason },
                span: pm_span,
                origin,
            });
        }

        self.parse_item_after_attrs(attrs, start, origin)
    }
}

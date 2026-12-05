use super::*;

impl<'a> Parser<'a> {
    /// Parses zero or more C++11 `[[attr]]` attribute specifiers, returning `(maybe_unused, fallthrough)`.
    pub(super) fn parse_attributes(&mut self) -> (bool, bool) {
        let mut maybe_unused = false;
        let mut fallthrough = false;
        while self.peek_sym("[")
            && matches!(
                self.peek_at(1),
                Some(Token {
                    kind: TokenKind::Sym("["),
                    ..
                })
            )
        {
            self.pos += 2;
            let mut depth = 2_usize;
            while !self.at_end() && depth > 0 {
                if let Some(Token {
                    kind: TokenKind::Ident(id),
                    ..
                }) = self.peek()
                {
                    if id == "maybe_unused" {
                        maybe_unused = true;
                    } else if id == "fallthrough" {
                        fallthrough = true;
                    }
                }
                if self.peek_sym("[") {
                    depth += 1;
                } else if self.peek_sym("]") {
                    depth -= 1;
                }
                self.pos += 1;
            }
        }
        (maybe_unused, fallthrough)
    }

    pub(super) fn parse_items_until(&mut self, stop_sym: Option<&str>) -> Vec<Item> {
        let mut items = Vec::new();
        while !self.at_end() {
            if let Some(s) = stop_sym {
                if self.peek_sym(s) {
                    break;
                }
            }
            if self.consume_sym(";") {
                continue;
            }
            let prev = self.pos;
            match self.parse_item() {
                Ok(Some(item)) => items.push(item),
                Ok(None) => {
                    if self.pos == prev && !self.at_end() {
                        self.pos += 1;
                    }
                }
                Err(()) => {
                    if !self.sync_to_stmt_or_item(prev) {
                        break;
                    }
                }
            }
        }
        items
    }

    pub(super) fn parse_item(&mut self) -> Result<Option<Item>, ()> {
        self.enter_depth()?;
        let res = self.parse_item_inner();
        self.leave_depth();
        res
    }
}

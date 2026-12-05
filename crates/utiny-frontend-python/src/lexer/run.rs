use super::*;

impl<'a> Lexer<'a> {
    pub(super) fn run(&mut self) {
        // Skip optional UTF-8 BOM
        if self.bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
            self.pos = 3;
        }
        while self.pos < self.bytes.len() {
            if self.at_line_start && self.paren_depth == 0 {
                self.handle_line_start();
                if self.pos >= self.bytes.len() {
                    break;
                }
            }

            let Some(b) = self.peek() else {
                break;
            };

            // Horizontal whitespace
            if b == b' ' || b == b'\t' || b == 0x0C {
                self.pos += 1;
                continue;
            }

            // Comment
            if b == b'#' {
                while let Some(c) = self.peek() {
                    if c == b'\n' || c == b'\r' {
                        break;
                    }
                    self.pos += 1;
                }
                continue;
            }

            // Explicit line continuation `\`
            if b == b'\\' {
                let start = self.pos;
                self.pos += 1;
                // Skip optional spaces before newline? Standard Python requires immediate newline.
                if self.peek() == Some(b'\r') {
                    self.pos += 1;
                }
                if self.peek() == Some(b'\n') {
                    self.pos += 1;
                    continue;
                }
                self.err_lex(
                    start,
                    self.pos,
                    "unexpected character after line continuation character",
                    "remove trailing characters after `\\` or enclose the expression in parentheses",
                );
                continue;
            }

            // Newline
            if b == b'\n' || b == b'\r' {
                let start = self.pos;
                if b == b'\r' && self.peek_at(1) == Some(b'\n') {
                    self.pos += 2;
                } else {
                    self.pos += 1;
                }
                if self.paren_depth == 0 {
                    if self.emitted_on_line {
                        self.tokens.push(Token {
                            kind: TokenKind::Newline,
                            span: self.span(start, self.pos),
                        });
                    }
                    self.at_line_start = true;
                    self.emitted_on_line = false;
                }
                continue;
            }

            // Check string literal with optional prefix (r, b, f, u, rf, fr, rb, br)
            if let Some(tok) = self.try_lex_string_or_prefix() {
                self.tokens.push(tok);
                self.emitted_on_line = true;
                continue;
            }

            // Numbers (digit or `.digit`)
            if b.is_ascii_digit()
                || (b == b'.' && self.peek_at(1).is_some_and(|n| n.is_ascii_digit()))
            {
                let tok = self.lex_number();
                self.tokens.push(tok);
                self.emitted_on_line = true;
                continue;
            }

            // Identifier / Keyword (ASCII or UTF-8)
            if b.is_ascii_alphabetic() || b == b'_' || b >= 0x80 {
                let ch = self.src[self.pos..].chars().next().unwrap_or('\0');
                if ch == '_' || ch.is_alphabetic() {
                    let tok = self.lex_ident();
                    self.tokens.push(tok);
                    self.emitted_on_line = true;
                    continue;
                }
            }

            // Operators and delimiters
            if let Some(tok) = self.lex_punct() {
                self.tokens.push(tok);
                self.emitted_on_line = true;
                continue;
            }

            // Unknown character recovery
            let start = self.pos;
            let ch = self.src[self.pos..].chars().next().unwrap_or('\0');
            self.pos += ch.len_utf8().max(1);
            self.err_lex(
                start,
                self.pos,
                format!("unexpected character `{ch}`"),
                "remove or escape the unexpected character",
            );
        }

        if self.emitted_on_line && self.paren_depth == 0 {
            self.tokens.push(Token {
                kind: TokenKind::Newline,
                span: self.span(self.pos, self.pos),
            });
        }
        while self.indent_stack.len() > 1 {
            self.indent_stack.pop();
            self.indent_spans.pop();
            self.tokens.push(Token {
                kind: TokenKind::Dedent,
                span: self.span(self.pos, self.pos),
            });
        }
        self.tokens.push(Token {
            kind: TokenKind::Eof,
            span: self.span(self.pos, self.pos),
        });
    }

    fn handle_line_start(&mut self) {
        // Process consecutive blank / comment-only lines inside this call so that
        // INDENT/DEDENT tokens are always emitted BEFORE the next significant token.
        let (line_start, spaces, tabs, col) = loop {
            let line_start = self.pos;
            let mut spaces = 0usize;
            let mut tabs = 0usize;
            let mut col = 0usize;

            while let Some(b) = self.peek() {
                match b {
                    b' ' => {
                        spaces += 1;
                        col += 1;
                        self.pos += 1;
                    }
                    b'\t' => {
                        tabs += 1;
                        col += 8 - (col % 8);
                        self.pos += 1;
                    }
                    0x0C => {
                        col = 0;
                        self.pos += 1;
                    }
                    _ => break,
                }
            }

            // Blank line or comment-only line -> ignore indentation
            match self.peek() {
                None => {
                    self.at_line_start = false;
                    return;
                }
                Some(b'\n') => {
                    self.pos += 1;
                    continue;
                }
                Some(b'\r') => {
                    self.pos += if self.peek_at(1) == Some(b'\n') { 2 } else { 1 };
                    continue;
                }
                Some(b'#') => {
                    while let Some(c) = self.peek() {
                        if c == b'\n' || c == b'\r' {
                            break;
                        }
                        self.pos += 1;
                    }
                    if self.peek() == Some(b'\r') {
                        self.pos += 1;
                    }
                    if self.peek() == Some(b'\n') {
                        self.pos += 1;
                    }
                    continue;
                }
                _ => {}
            }
            break (line_start, spaces, tabs, col);
        };

        self.at_line_start = false;
        let indent_end = self.pos;
        let prev_span = self.indent_spans.last().cloned();

        // Check mixed tabs & spaces on the same line or across the file
        if spaces > 0 && tabs > 0 {
            self.err_indent(
                line_start,
                indent_end,
                "inconsistent use of tabs and spaces in indentation",
                prev_span.clone(),
            );
        } else if spaces > 0 {
            if let Some(IndentStyle::Tabs) = self.indent_style {
                self.err_indent(
                    line_start,
                    indent_end,
                    "inconsistent use of tabs and spaces in indentation",
                    prev_span.clone(),
                );
            } else {
                self.indent_style = Some(IndentStyle::Spaces);
            }
        } else if tabs > 0 {
            if let Some(IndentStyle::Spaces) = self.indent_style {
                self.err_indent(
                    line_start,
                    indent_end,
                    "inconsistent use of tabs and spaces in indentation",
                    prev_span.clone(),
                );
            } else {
                self.indent_style = Some(IndentStyle::Tabs);
            }
        }

        let current = *self.indent_stack.last().unwrap_or(&0);
        if col > current {
            self.indent_stack.push(col);
            self.indent_spans.push(self.span(line_start, indent_end));
            self.tokens.push(Token {
                kind: TokenKind::Indent,
                span: self.span(line_start, indent_end),
            });
        } else if col < current {
            while let Some(&top) = self.indent_stack.last() {
                if top <= col {
                    break;
                }
                self.indent_stack.pop();
                self.indent_spans.pop();
                self.tokens.push(Token {
                    kind: TokenKind::Dedent,
                    span: self.span(line_start, indent_end),
                });
            }
            if *self.indent_stack.last().unwrap_or(&0) != col {
                let rel = self.indent_spans.last().cloned();
                self.err_indent(
                    line_start,
                    indent_end,
                    "unindent does not match any outer indentation level",
                    rel,
                );
            }
        }
    }
}

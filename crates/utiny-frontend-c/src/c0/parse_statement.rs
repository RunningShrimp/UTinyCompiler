use super::*;

impl ProjectParser {
    pub(super) fn parse_statement(
        &mut self,
        visible: &Visibility,
        result: ValueType,
    ) -> C0Result<Statement> {
        if self.peek_text("{") {
            return Ok(Statement::Block(self.parse_block(visible, result)?));
        }
        if self.consume_symbol(';') {
            return Ok(Statement::Empty);
        }
        if self.consume_keyword("if") {
            let condition = self.parse_condition(visible)?;
            let then_branch = Box::new(self.parse_statement(visible, result)?);
            let else_branch = if self.consume_keyword("else") {
                Some(Box::new(self.parse_statement(visible, result)?))
            } else {
                None
            };
            return Ok(Statement::If(condition, then_branch, else_branch));
        }
        if self.consume_keyword("while") {
            let condition = self.parse_condition(visible)?;
            return Ok(Statement::Loop {
                init: None,
                condition: Some(condition),
                post: None,
                body: Box::new(self.parse_statement(visible, result)?),
            });
        }
        if self.consume_keyword("for") {
            self.expect_symbol('(')?;
            let init = if self.peek_text(";") {
                None
            } else if self.consume_keyword("int") {
                Some(Box::new(self.parse_local(visible)?))
            } else {
                if self.peek_keyword("void") {
                    self.reject_pointer_declarator(self.index + 1)?;
                }
                Some(Box::new(self.parse_assign(visible)?))
            };
            self.expect_symbol(';')?;
            let condition = if self.peek_text(";") {
                None
            } else {
                Some(self.parse_expr(0, visible)?)
            };
            self.expect_symbol(';')?;
            let post = if self.peek_text(")") {
                None
            } else {
                Some(Box::new(self.parse_assign(visible)?))
            };
            self.expect_symbol(')')?;
            return Ok(Statement::Loop {
                init,
                condition,
                post,
                body: Box::new(self.parse_statement(visible, result)?),
            });
        }
        let span = self.current_span();
        if self.consume_keyword("break") {
            self.expect_symbol(';')?;
            return Ok(Statement::Break(span));
        }
        if self.consume_keyword("continue") {
            self.expect_symbol(';')?;
            return Ok(Statement::Continue(span));
        }
        if self.consume_keyword("return") {
            let expression = if result == ValueType::Unit && self.consume_symbol(';') {
                None
            } else {
                let value = self.parse_expr(0, visible)?;
                if self.peek_text("}") {
                    let mut diagnostic =
                        syntax_error(&self.file, self.current_span(), "expected symbol ;");
                    diagnostic.constraint_id = Some("syntax.return_semicolon".to_owned());
                    diagnostic.explain_id = diagnostic.constraint_id.clone();
                    return Err(diagnostic);
                }
                self.expect_symbol(';')?;
                Some(value)
            };
            return Ok(Statement::Return(expression));
        }
        let statement = if matches!(self.tokens.get(self.index + 1), Some(Token::Symbol { value, .. }) if value == "=")
        {
            self.parse_assign(visible)?
        } else {
            let expression = self.parse_expr(0, visible)?;
            if !matches!(expression, Expr::Call(..)) {
                return Err(syntax_error(
                    &self.file,
                    expression.span(),
                    "only a direct call may be used as an expression statement",
                ));
            }
            Statement::Expression(expression)
        };
        self.expect_symbol(';')?;
        Ok(statement)
    }

    fn parse_condition(&mut self, visible: &Visibility) -> C0Result<Expr> {
        self.expect_symbol('(')?;
        let value = self.parse_expr(0, visible)?;
        self.expect_symbol(')')?;
        Ok(value)
    }

    pub(super) fn parse_local(&mut self, visible: &Visibility) -> C0Result<Statement> {
        self.reject_pointer_declarator(self.index)?;
        let (name, span) = self.expect_ident()?;
        self.expect_symbol('=')?;
        Ok(Statement::Declare(name, span, self.parse_expr(0, visible)?))
    }

    fn parse_assign(&mut self, visible: &Visibility) -> C0Result<Statement> {
        let (name, span) = self.expect_ident()?;
        self.expect_symbol('=')?;
        Ok(Statement::Assign(name, span, self.parse_expr(0, visible)?))
    }

    fn peek_text(&self, symbol: &str) -> bool {
        matches!(self.tokens.get(self.index), Some(Token::Symbol { value, .. }) if *value == symbol)
    }

    pub(super) fn peek_keyword(&self, keyword: &str) -> bool {
        matches!(self.tokens.get(self.index), Some(Token::Keyword { text, .. }) if text == keyword)
    }

    fn parse_expr(&mut self, min_prec: u8, visible: &Visibility) -> C0Result<Expr> {
        let mut left = self.parse_prefix(visible)?;
        while let Some(Token::Symbol { value, span }) = self.tokens.get(self.index) {
            let Some((operator, precedence)) = binary_operator(value) else {
                break;
            };
            if precedence < min_prec {
                break;
            }
            let span = span.clone();
            self.index += 1;
            let right = self.parse_expr(precedence + 1, visible)?;
            left = Expr::Binary(operator, Box::new(left), Box::new(right), span);
        }
        Ok(left)
    }

    fn parse_prefix(&mut self, visible: &Visibility) -> C0Result<Expr> {
        let span = self.current_span();
        if self.consume_symbol('-') {
            return Ok(Expr::Unary(
                I32Op::Neg,
                Box::new(self.parse_expr(7, visible)?),
                span,
            ));
        }
        if self.consume_symbol('+') {
            return Ok(Expr::Positive(Box::new(self.parse_expr(7, visible)?), span));
        }
        if self.consume_symbol('!') {
            return Ok(Expr::Not(Box::new(self.parse_expr(7, visible)?), span));
        }
        if self.consume_symbol('(') {
            let expression = self.parse_expr(0, visible)?;
            let end = self.expect_symbol(')')?.end;
            return Ok(Expr::Group(Box::new(expression), span.start..end));
        }
        match self.tokens.get(self.index) {
            Some(Token::Integer { value, .. }) => {
                let value = *value;
                self.index += 1;
                Ok(Expr::Number(value, span))
            }
            Some(Token::Ident { text, .. }) => {
                let name = text.clone();
                self.index += 1;
                if !self.consume_symbol('(') {
                    return Ok(Expr::Variable(name, span));
                }
                let mut arguments = Vec::new();
                if !self.consume_symbol(')') {
                    loop {
                        arguments.push(self.parse_expr(0, visible)?);
                        if self.consume_symbol(')') {
                            break;
                        }
                        self.expect_symbol(',')?;
                    }
                }
                let declared = visible.contains_key(&name);
                Ok(Expr::Call(name, arguments, span, declared))
            }
            _ => Err(syntax_error(&self.file, span, "expected expression")),
        }
    }

    pub(super) fn error_at(
        &self,
        span: Range<usize>,
        code: &str,
        message: impl Into<String>,
        stage: &str,
    ) -> Box<Diagnostic> {
        let mut diagnostic = syntax_error(&self.file, span, message);
        diagnostic.code = code.to_owned();
        diagnostic.stage = stage.to_owned();
        diagnostic
    }
}

pub(super) fn source_type_error(file: &str, span: Range<usize>, message: &str) -> Box<Diagnostic> {
    let mut d = syntax_error(file, span, message);
    d.code = "E-C0-TYPE".to_owned();
    d.stage = "type_check".to_owned();
    d
}

#[derive(Debug, Clone)]
pub(super) enum Token {
    Keyword { text: String, span: Range<usize> },
    Ident { text: String, span: Range<usize> },
    Integer { value: i32, span: Range<usize> },
    Symbol { value: String, span: Range<usize> },
}

pub(super) fn cached_tokens(
    source: &str,
    file: &CapturedFile,
    cache: &mut dyn LexCache,
) -> C0Result<Vec<Token>> {
    if let Some(tokens) = cache
        .load(file)
        .and_then(|spans| restore_tokens(source, spans))
    {
        return Ok(tokens);
    }
    let tokens = tokenize(source, &file.logical_path)?;
    cache.store(
        file,
        tokens
            .iter()
            .map(|token| {
                let span = token.span();
                (span.start, span.end)
            })
            .collect(),
    );
    Ok(tokens)
}

pub(super) fn restore_tokens(source: &str, spans: TokenSpans) -> Option<Vec<Token>> {
    spans
        .into_iter()
        .map(|(start, end)| {
            let span = start..end;
            let text = source.get(span.clone())?;
            Some(match *text.as_bytes().first()? {
                first if first.is_ascii_digit() => Token::Integer {
                    value: text.parse().ok()?,
                    span,
                },
                first if first.is_ascii_alphabetic() || first == b'_' => {
                    if is_keyword(text) {
                        Token::Keyword {
                            text: text.to_owned(),
                            span,
                        }
                    } else {
                        Token::Ident {
                            text: text.to_owned(),
                            span,
                        }
                    }
                }
                _ => Token::Symbol {
                    value: text.to_owned(),
                    span,
                },
            })
        })
        .collect()
}

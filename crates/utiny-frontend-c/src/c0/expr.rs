use super::*;

impl Expr {
    pub(super) fn span(&self) -> Range<usize> {
        match self {
            Self::Number(_, span)
            | Self::Variable(_, span)
            | Self::Positive(_, span)
            | Self::Unary(_, _, span)
            | Self::Not(_, span)
            | Self::Group(_, span)
            | Self::Binary(_, _, _, span)
            | Self::Call(_, _, span, _) => span.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct Parameter {
    pub(super) name: String,
    pub(super) span: Range<usize>,
}

pub(super) enum Statement {
    Block(Vec<Statement>),
    Declare(String, Range<usize>, Expr),
    Assign(String, Range<usize>, Expr),
    If(Expr, Box<Statement>, Option<Box<Statement>>),
    Loop {
        init: Option<Box<Statement>>,
        condition: Option<Expr>,
        post: Option<Box<Statement>>,
        body: Box<Statement>,
    },
    Break(Range<usize>),
    Continue(Range<usize>),
    Return(Option<Expr>),
    Expression(Expr),
    Empty,
}

pub(super) enum Expr {
    Number(i32, Range<usize>),
    Variable(String, Range<usize>),
    Positive(Box<Expr>, Range<usize>),
    Unary(I32Op, Box<Expr>, Range<usize>),
    Not(Box<Expr>, Range<usize>),
    Group(Box<Expr>, Range<usize>),
    Binary(BinaryOp, Box<Expr>, Box<Expr>, Range<usize>),
    Call(String, Vec<Expr>, Range<usize>, bool),
}

#[derive(Clone, Copy)]
pub(super) enum BinaryOp {
    Arithmetic(I32Op),
    Compare(CompareOp),
    And,
    Or,
}

pub(super) struct ProjectParser {
    pub(super) tokens: Vec<Token>,
    pub(super) index: usize,
    pub(super) file: String,
    source_len: usize,
}

impl ProjectParser {
    pub(super) fn new(tokens: Vec<Token>, file: &str, source_len: usize) -> Self {
        Self {
            tokens,
            index: 0,
            file: file.to_owned(),
            source_len,
        }
    }

    pub(super) fn at_end(&self) -> bool {
        self.index >= self.tokens.len()
    }

    pub(super) fn current_span(&self) -> Range<usize> {
        self.tokens
            .get(self.index)
            .map(Token::span)
            .unwrap_or(self.source_len..self.source_len)
    }

    pub(super) fn consume_symbol(&mut self, symbol: char) -> bool {
        if matches!(self.tokens.get(self.index), Some(Token::Symbol { value, .. }) if value.len() == 1 && value.starts_with(symbol))
        {
            self.index += 1;
            true
        } else {
            false
        }
    }

    pub(super) fn expect_symbol(&mut self, symbol: char) -> Result<Range<usize>, Box<Diagnostic>> {
        if let Some(Token::Symbol { value, span }) = self.tokens.get(self.index) {
            if value.len() == 1 && value.starts_with(symbol) {
                self.index += 1;
                return Ok(span.clone());
            }
        }
        Err(self.error_at(
            self.current_span(),
            "E-C0-SYNTAX",
            format!("expected symbol {symbol}"),
            "parse",
        ))
    }

    pub(super) fn consume_keyword(&mut self, keyword: &str) -> bool {
        if matches!(self.tokens.get(self.index), Some(Token::Keyword { text, .. }) if text == keyword)
        {
            self.index += 1;
            true
        } else {
            false
        }
    }

    pub(super) fn expect_ident(&mut self) -> Result<(String, Range<usize>), Box<Diagnostic>> {
        if let Some(Token::Ident { text, span }) = self.tokens.get(self.index) {
            let result = (text.clone(), span.clone());
            self.index += 1;
            Ok(result)
        } else {
            Err(self.error_at(
                self.current_span(),
                "E-C0-SYNTAX",
                "expected identifier",
                "parse",
            ))
        }
    }

    pub(super) fn reject_pointer_declarator(&self, index: usize) -> C0Result<()> {
        let tokens = &self.tokens[index..];
        let Some(Token::Symbol { value, span }) = tokens.first() else {
            return Ok(());
        };
        if value == "*"
            && matches!(
                tokens.iter().find(|token| match token {
                    Token::Symbol { value, .. } => value != "*",
                    Token::Keyword { text, .. } => {
                        !matches!(text.as_str(), "const" | "volatile" | "restrict" | "_Atomic")
                    }
                    _ => true,
                }),
                Some(Token::Ident { .. })
            )
        {
            return Err(utiny_frontend_spi::unsupported_feature(
                &self.file,
                span.clone(),
                "type.pointer",
                "pointer declarations are outside the C0 profile",
                "use int values and pass them by value",
            ));
        }
        Ok(())
    }

    pub(super) fn parse_declaration(
        &mut self,
        visible: &mut BTreeMap<String, Signature>,
    ) -> Result<FunctionDecl, Box<Diagnostic>> {
        let return_type = if self.consume_keyword("int") {
            ValueType::I32
        } else if self.consume_keyword("void") {
            ValueType::Unit
        } else {
            return Err(self.error_at(
                self.current_span(),
                "E-C0-SYNTAX",
                "expected function result type",
                "parse",
            ));
        };
        self.reject_pointer_declarator(self.index)?;
        let (name, name_span) = self.expect_ident()?;
        self.expect_symbol('(')?;
        let mut params = Vec::new();
        if self.consume_keyword("void") {
            self.reject_pointer_declarator(self.index)?;
            self.expect_symbol(')')?;
        } else {
            loop {
                if !self.consume_keyword("int") {
                    if self.peek_keyword("void") {
                        self.reject_pointer_declarator(self.index + 1)?;
                    }
                    return Err(self.error_at(
                        self.current_span(),
                        "E-C0-SYNTAX",
                        "C0 parameters must have type int",
                        "parse",
                    ));
                }
                self.reject_pointer_declarator(self.index)?;
                let (parameter, parameter_span) = self.expect_ident()?;
                utiny_frontend_spi::local_slot_limit(
                    &self.file,
                    parameter_span.clone(),
                    params.len(),
                )?;
                if params.iter().any(|item: &Parameter| item.name == parameter) {
                    let mut error = self.error_at(
                        parameter_span.clone(),
                        "E-C0-DUPLICATE-PARAMETER",
                        "parameter name is declared more than once",
                        "type_check",
                    );
                    if let Some(previous) = params.iter().find(|item| item.name == parameter) {
                        error.related.push(RelatedSpan::new(
                            self.file.clone(),
                            previous.span.start,
                            previous.span.end,
                            "previous parameter",
                        ));
                    }
                    return Err(error);
                }
                params.push(Parameter {
                    name: parameter,
                    span: parameter_span,
                });
                if self.consume_symbol(')') {
                    break;
                }
                self.expect_symbol(',')?;
            }
        }
        let signature = Signature {
            name: name.clone(),
            params: vec![ValueType::I32; params.len()],
            return_type,
        };
        visible.insert(name, signature.clone());
        if self.consume_symbol(';') {
            return Ok(FunctionDecl {
                signature,
                params,
                body: None,
                body_span: None,
                span: name_span,
                file: self.file.clone(),
            });
        }
        let body_start = self.current_span().start;
        let body = self.parse_block(visible, signature.return_type)?;
        let body_end = self.tokens[self.index - 1].span().end;
        Ok(FunctionDecl {
            signature,
            params,
            body: Some(body),
            body_span: Some(body_start..body_end),
            span: name_span,
            file: self.file.clone(),
        })
    }

    pub(super) fn parse_block(
        &mut self,
        visible: &Visibility,
        result: ValueType,
    ) -> C0Result<Vec<Statement>> {
        self.expect_symbol('{')?;
        let mut statements = Vec::new();
        while !self.consume_symbol('}') {
            if self.consume_keyword("int") {
                statements.push(self.parse_local(visible)?);
                self.expect_symbol(';')?;
            } else {
                if self.peek_keyword("void") {
                    self.reject_pointer_declarator(self.index + 1)?;
                }
                statements.push(self.parse_statement(visible, result)?);
            }
        }
        Ok(statements)
    }
}

use super::*;

pub(super) struct Token<'a> {
    pub(super) text: &'a str,
    pub(super) span: Range<usize>,
    pub(super) ends_line: bool,
}

pub(super) struct FunctionDecl<'a> {
    pub(super) file: &'a str,
    pub(super) name: &'a Token<'a>,
    pub(super) params: Vec<Parameter<'a>>,
    pub(super) return_type: ValueType,
    pub(super) body: &'a [Token<'a>],
}

pub(super) struct Parameter<'a> {
    pub(super) name: &'a Token<'a>,
    pub(super) ty: ValueType,
}

impl<'a> FunctionDecl<'a> {
    pub(super) fn parse(cursor: &mut Cursor<'a>) -> DiagnosticResult<Self> {
        cursor.expect("func")?;
        let name = cursor.expect_identifier()?;
        if name.text == "init" {
            return Err(source_error(
                cursor.file,
                name.span.clone(),
                "E-GO0-BIND",
                "bind",
                "init functions are outside the Go0 profile",
            ));
        }
        cursor.expect("(")?;
        let mut params = Vec::new();
        while !cursor.consume(")") {
            let mut names = vec![cursor.expect_identifier()?];
            while cursor.consume(",") {
                names.push(cursor.expect_identifier()?);
            }
            let ty = cursor.expect_type()?;
            for name in names {
                utiny_frontend_spi::local_slot_limit(cursor.file, name.span.clone(), params.len())?;
                params.push(Parameter { name, ty });
            }
            if cursor.consume(")") {
                break;
            }
            cursor.expect(",")?;
        }
        let return_type = cursor.consume_type().unwrap_or(ValueType::Unit);
        let remaining = cursor.tokens.as_slice();
        cursor.expect("{")?;
        let mut depth = 1;
        while depth != 0 {
            let token = cursor
                .tokens
                .next()
                .ok_or_else(|| cursor.error("expected '}'"))?;
            match token.text {
                "{" => depth += 1,
                "}" => depth -= 1,
                _ => {}
            }
        }
        let body = &remaining[..remaining.len() - cursor.tokens.len()];
        cursor.expect(";")?;
        Ok(Self {
            file: cursor.file,
            name,
            params,
            return_type,
            body,
        })
    }

    pub(super) fn duplicate(&self, previous: &Self) -> Box<Diagnostic> {
        let mut error = source_error(
            self.file,
            self.name.span.clone(),
            "E-GO0-BIND",
            "bind",
            format!("duplicate function {:?}", self.name.text),
        );
        error.constraint_id = Some("decl.function".to_owned());
        error.related.push(related(
            previous.file,
            &previous.name.span,
            "first declared here",
        ));
        error
    }
}

pub(super) struct Cursor<'a> {
    pub(super) tokens: std::slice::Iter<'a, Token<'a>>,
    pub(super) file: &'a str,
    pub(super) source_len: usize,
}

impl<'a> Cursor<'a> {
    pub(super) fn new(tokens: &'a [Token<'a>], file: &'a str, source_len: usize) -> Self {
        Self {
            tokens: tokens.iter(),
            file,
            source_len,
        }
    }

    pub(super) fn peek(&self) -> Option<&'a Token<'a>> {
        self.tokens.as_slice().first()
    }

    pub(super) fn consume(&mut self, text: &str) -> bool {
        if self.peek().is_some_and(|token| token.text == text) {
            self.tokens.next();
            return true;
        }
        false
    }

    pub(super) fn expect(&mut self, text: &str) -> DiagnosticResult<()> {
        if self.consume(text) {
            Ok(())
        } else {
            Err(self.error(format!("expected {text:?}")))
        }
    }

    pub(super) fn expect_identifier(&mut self) -> DiagnosticResult<&'a Token<'a>> {
        match self.peek() {
            Some(token) if is_identifier(token.text) => {
                self.tokens.next();
                Ok(token)
            }
            _ => Err(self.error("expected an identifier")),
        }
    }

    fn consume_type(&mut self) -> Option<ValueType> {
        let ty = match self.peek()?.text {
            "int" => ValueType::I32,
            "bool" => ValueType::Bool,
            _ => return None,
        };
        self.tokens.next();
        Some(ty)
    }

    pub(super) fn expect_type(&mut self) -> DiagnosticResult<ValueType> {
        self.consume_type()
            .ok_or_else(|| self.error("expected int or bool"))
    }

    pub(super) fn error(&self, message: impl Into<String>) -> Box<Diagnostic> {
        let span = self
            .peek()
            .map(|token| token.span.clone())
            .unwrap_or(self.source_len..self.source_len);
        syntax_error(self.file, span, message)
    }
}

pub(super) fn insert_semicolon(tokens: &mut Vec<Token<'_>>, offset: usize) {
    if tokens.last().is_some_and(|token| token.ends_line) {
        tokens.push(Token {
            text: ";",
            span: offset..offset,
            ends_line: false,
        });
    }
}

pub(super) fn cached_tokens<'a>(
    source: &'a str,
    file: &CapturedFile,
    cache: &mut dyn LexCache,
) -> DiagnosticResult<Vec<Token<'a>>> {
    if let Some(spans) = cache.load(file) {
        return Ok(restore_tokens(source, spans));
    }
    let tokens = tokenize(source, &file.logical_path)?;
    cache.store(
        file,
        tokens
            .iter()
            .map(|token| (token.span.start, token.span.end))
            .collect(),
    );
    Ok(tokens)
}

pub(super) fn restore_tokens(source: &str, spans: TokenSpans) -> Vec<Token<'_>> {
    spans
        .into_iter()
        .map(|(start, end)| {
            let span = start..end;
            let text = if span.is_empty() {
                ";"
            } else {
                &source[span.clone()]
            };
            Token {
                text,
                span,
                ends_line: false,
            }
        })
        .collect()
}

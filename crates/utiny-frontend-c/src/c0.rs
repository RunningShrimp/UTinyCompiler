use std::collections::BTreeMap;
use std::ops::Range;

use utiny_core::diagnostic::{Diagnostic, RelatedSpan, SourceSpan};
use utiny_core::source::{CapturedFile, digest_bytes};
use utiny_ir::{CompareOp, I32Op, ProgramIr, ValueType};

use utiny_frontend_spi::facts::{AnalysisFacts, EntityKind};
use utiny_frontend_spi::{BodyCache, CachedBody, LexCache, TokenSpans};

mod body;

type C0Result<T> = Result<T, Box<Diagnostic>>;
type Visibility = BTreeMap<String, Signature>;

pub fn lower_main(
    file: &CapturedFile,
    target: &str,
    snapshot_id: &str,
) -> Result<ProgramIr, Box<Diagnostic>> {
    compile_project(std::slice::from_ref(file), target, snapshot_id, true)
        .map(|program| program.expect("required C0 entry must produce IR"))
}

/// Compiles a C0 target containing one or more translation units. The initial
/// project slice supports integer/void functions, prototypes, direct calls and
/// return statements. `require_entry` controls whether an executable main is
/// required, allowing library-only checks to share the same front end.
pub fn compile_project(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
) -> Result<Option<ProgramIr>, Box<Diagnostic>> {
    compile_with_cache(files, target, snapshot_id, require_entry, None, None, None)
}

pub fn analyze_project(files: &[CapturedFile], facts: &mut AnalysisFacts) -> C0Result<()> {
    compile_with_cache(files, "", "", false, Some(facts), None, None).map(|_| ())
}

pub fn compile_with_cache(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
    mut facts: Option<&mut AnalysisFacts>,
    mut cache: Option<&mut dyn LexCache>,
    mut body_cache: Option<&mut dyn BodyCache>,
) -> C0Result<Option<ProgramIr>> {
    let mut declarations = Vec::new();
    let mut all_signatures = BTreeMap::new();
    let mut declaration_spans: BTreeMap<String, SourceSpan> = BTreeMap::new();
    for file in files {
        let source = std::str::from_utf8(&file.bytes).map_err(|_| {
            Diagnostic::project_config(
                "E-INPUT-UTF8",
                format!("source file is not valid UTF-8: {}", file.logical_path),
                "save the listed source file as UTF-8 and retry",
            )
        })?;
        let tokens = match cache.as_mut() {
            Some(cache) => cached_tokens(source, file, *cache)?,
            None => tokenize(source, &file.logical_path)?,
        };
        let mut parser = ProjectParser::new(tokens, &file.logical_path, source.len());
        let mut visible = BTreeMap::new();
        while !parser.at_end() {
            let declaration = parser.parse_declaration(&mut visible)?;
            if let Some(previous) = all_signatures.get(&declaration.signature.name) {
                if previous != &declaration.signature {
                    let mut diagnostic = parser.error_at(
                        declaration.span.clone(),
                        "E-C0-SIGNATURE",
                        "conflicting C0 function declarations",
                        "type_check",
                    );
                    if let Some(previous_span) = declaration_spans.get(&declaration.signature.name)
                    {
                        diagnostic.related.push(RelatedSpan::new(
                            previous_span.file.clone(),
                            previous_span.start,
                            previous_span.end,
                            "previous declaration",
                        ));
                    }
                    return Err(diagnostic);
                }
            }
            if declaration.body.is_some()
                && declarations.iter().any(|item: &FunctionDecl| {
                    item.signature.name == declaration.signature.name && item.body.is_some()
                })
            {
                return Err(parser.error_at(
                    declaration.span.clone(),
                    "E-C0-DUPLICATE-DEFINITION",
                    "function has more than one definition",
                    "type_check",
                ));
            }
            all_signatures.insert(
                declaration.signature.name.clone(),
                declaration.signature.clone(),
            );
            declaration_spans.insert(
                declaration.signature.name.clone(),
                SourceSpan {
                    file: declaration.file.clone(),
                    start: declaration.span.start,
                    end: declaration.span.end,
                },
            );
            if let Some(facts) = facts.as_deref_mut() {
                facts.declare(
                    &declaration.signature.name,
                    &declaration.file,
                    &declaration.span,
                    EntityKind::Function {
                        params: declaration.signature.params.clone(),
                        result: declaration.signature.return_type,
                        definition_digest: declaration
                            .body_span
                            .as_ref()
                            .map(|range| digest_bytes(&file.bytes[range.clone()])),
                    },
                );
            }
            declarations.push(declaration);
        }
    }
    let mut definitions: Vec<_> = declarations
        .into_iter()
        .filter(|item| item.body.is_some())
        .collect();
    definitions.sort_unstable_by(|left, right| {
        (left.signature.name != "main", left.signature.name.as_str()).cmp(&(
            right.signature.name != "main",
            right.signature.name.as_str(),
        ))
    });
    if require_entry && !definitions.first().is_some_and(FunctionDecl::is_entry) {
        return Err(Diagnostic::project_config(
            "E-C0-ENTRY",
            "executable C0 target requires int main(void)",
            "define int main(void) before building an executable",
        ));
    }
    let mut function_indices = BTreeMap::new();
    for (index, definition) in definitions.iter().enumerate() {
        function_indices.insert(definition.signature.name.clone(), index);
    }
    let symbols = body::Symbols {
        indices: &function_indices,
        signatures: &all_signatures,
        spans: &declaration_spans,
    };
    if let Some(cache) = body_cache.as_deref_mut() {
        cache.prepare(&declaration_environment(&symbols, &definitions));
    }
    let mut functions = Vec::new();
    for definition in &definitions {
        let lowered = match body_cache.as_deref_mut() {
            Some(cache) => lower_cached(
                definition,
                &symbols,
                require_entry,
                facts.as_deref_mut(),
                cache,
            )?,
            None => body::lower(definition, &symbols, require_entry, facts.as_deref_mut())?,
        };
        if let Some(function) = lowered {
            functions.push(function);
        }
    }
    if !require_entry {
        return Ok(None);
    }
    Ok(Some(ProgramIr {
        target: target.to_owned(),
        snapshot_id: snapshot_id.to_owned(),
        functions,
    }))
}

fn lower_cached(
    definition: &FunctionDecl,
    symbols: &body::Symbols<'_>,
    emit_ir: bool,
    facts: Option<&mut AnalysisFacts>,
    cache: &mut dyn BodyCache,
) -> C0Result<Option<utiny_ir::FunctionIr>> {
    let file = &definition.file;
    let name = &definition.signature.name;
    let collect_facts = facts.is_some();
    if let Some(cached) = cache.load_body(file, name, emit_ir, collect_facts) {
        if let Some(facts) = facts {
            facts.entities.extend(cached.facts.entities);
            facts.references.extend(cached.facts.references);
        }
        return Ok(cached.ir);
    }

    let mut body_facts = AnalysisFacts::default();
    let result = body::lower(
        definition,
        symbols,
        emit_ir,
        collect_facts.then_some(&mut body_facts),
    );
    if let Ok(ir) = &result {
        cache.store_body(
            file,
            name,
            emit_ir,
            collect_facts,
            CachedBody {
                ir: ir.clone(),
                facts: body_facts.clone(),
            },
        );
    }
    if let Some(facts) = facts {
        facts.entities.extend(body_facts.entities);
        facts.references.extend(body_facts.references);
    }
    result
}

fn declaration_environment(symbols: &body::Symbols<'_>, definitions: &[FunctionDecl]) -> Vec<u8> {
    let mut encoded = b"utiny.c0.declarations.v1".to_vec();
    for (name, signature) in symbols.signatures {
        encode_name(&mut encoded, name);
        encoded.push(u8::from(signature.return_type == ValueType::I32));
        encoded.extend_from_slice(&(signature.params.len() as u64).to_be_bytes());
        let span = &symbols.spans[name];
        encode_declaration(&mut encoded, &span.file, span.start, span.end);
        if let Some(&index) = symbols.indices.get(name) {
            encoded.push(1);
            encoded.extend_from_slice(&(index as u64).to_be_bytes());
            let definition = &definitions[index];
            encode_declaration(
                &mut encoded,
                &definition.file,
                definition.span.start,
                definition.span.end,
            );
        } else {
            encoded.push(0);
        }
    }
    encoded
}

fn encode_name(encoded: &mut Vec<u8>, name: &str) {
    encoded.extend_from_slice(&(name.len() as u64).to_be_bytes());
    encoded.extend_from_slice(name.as_bytes());
}

fn encode_declaration(encoded: &mut Vec<u8>, file: &str, start: usize, end: usize) {
    encode_name(encoded, file);
    encoded.extend_from_slice(&(start as u64).to_be_bytes());
    encoded.extend_from_slice(&(end as u64).to_be_bytes());
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Signature {
    name: String,
    params: Vec<ValueType>,
    return_type: ValueType,
}

struct FunctionDecl {
    signature: Signature,
    params: Vec<Parameter>,
    body: Option<Vec<Statement>>,
    body_span: Option<Range<usize>>,
    span: Range<usize>,
    file: String,
}

impl FunctionDecl {
    fn is_entry(&self) -> bool {
        self.signature.name == "main"
            && self.signature.return_type == ValueType::I32
            && self.signature.params.is_empty()
    }
}

impl Expr {
    fn span(&self) -> Range<usize> {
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
struct Parameter {
    name: String,
    span: Range<usize>,
}

enum Statement {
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

enum Expr {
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
enum BinaryOp {
    Arithmetic(I32Op),
    Compare(CompareOp),
    And,
    Or,
}

struct ProjectParser {
    tokens: Vec<Token>,
    index: usize,
    file: String,
    source_len: usize,
}

impl ProjectParser {
    fn new(tokens: Vec<Token>, file: &str, source_len: usize) -> Self {
        Self {
            tokens,
            index: 0,
            file: file.to_owned(),
            source_len,
        }
    }
    fn at_end(&self) -> bool {
        self.index >= self.tokens.len()
    }
    fn current_span(&self) -> Range<usize> {
        self.tokens
            .get(self.index)
            .map(Token::span)
            .unwrap_or(self.source_len..self.source_len)
    }
    fn consume_symbol(&mut self, symbol: char) -> bool {
        if matches!(self.tokens.get(self.index), Some(Token::Symbol { value, .. }) if value.len() == 1 && value.starts_with(symbol))
        {
            self.index += 1;
            true
        } else {
            false
        }
    }
    fn expect_symbol(&mut self, symbol: char) -> Result<Range<usize>, Box<Diagnostic>> {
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
    fn consume_keyword(&mut self, keyword: &str) -> bool {
        if matches!(self.tokens.get(self.index), Some(Token::Keyword { text, .. }) if text == keyword)
        {
            self.index += 1;
            true
        } else {
            false
        }
    }
    fn expect_ident(&mut self) -> Result<(String, Range<usize>), Box<Diagnostic>> {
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
    fn reject_pointer_declarator(&self, index: usize) -> C0Result<()> {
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
    fn parse_declaration(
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

    fn parse_block(&mut self, visible: &Visibility, result: ValueType) -> C0Result<Vec<Statement>> {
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

    fn parse_statement(&mut self, visible: &Visibility, result: ValueType) -> C0Result<Statement> {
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

    fn parse_local(&mut self, visible: &Visibility) -> C0Result<Statement> {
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

    fn peek_keyword(&self, keyword: &str) -> bool {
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
    fn error_at(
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

fn source_type_error(file: &str, span: Range<usize>, message: &str) -> Box<Diagnostic> {
    let mut d = syntax_error(file, span, message);
    d.code = "E-C0-TYPE".to_owned();
    d.stage = "type_check".to_owned();
    d
}
#[derive(Debug, Clone)]
enum Token {
    Keyword { text: String, span: Range<usize> },
    Ident { text: String, span: Range<usize> },
    Integer { value: i32, span: Range<usize> },
    Symbol { value: String, span: Range<usize> },
}

fn cached_tokens(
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

fn restore_tokens(source: &str, spans: TokenSpans) -> Option<Vec<Token>> {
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

fn tokenize(source: &str, file: &str) -> Result<Vec<Token>, Box<Diagnostic>> {
    let bytes = source.as_bytes();
    let mut index = 0;
    let mut tokens = Vec::new();
    while index < bytes.len() {
        let byte = bytes[index];
        if byte.is_ascii_whitespace() {
            index += 1;
            continue;
        }
        let rest = &source[index..];
        if let Some(comment) = rest.strip_prefix("//") {
            index += 2 + comment.find('\n').unwrap_or(comment.len());
            continue;
        }
        if let Some(comment) = rest.strip_prefix("/*") {
            let end = comment.find("*/").ok_or_else(|| {
                syntax_error(file, index..source.len(), "unterminated block comment")
            })?;
            index += 4 + end;
            continue;
        }
        if byte.is_ascii_alphabetic() || byte == b'_' {
            let start = index;
            index += 1;
            while index < bytes.len()
                && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_')
            {
                index += 1;
            }
            let word = &source[start..index];
            if is_keyword(word) {
                tokens.push(Token::Keyword {
                    text: word.to_owned(),
                    span: start..index,
                });
            } else {
                tokens.push(Token::Ident {
                    text: word.to_owned(),
                    span: start..index,
                });
            }
            continue;
        }
        if byte.is_ascii_digit() {
            let start = index;
            index += 1;
            while index < bytes.len() && bytes[index].is_ascii_digit() {
                index += 1;
            }
            let digits = &source[start..index];
            if digits.len() > 1 && byte == b'0' {
                return Err(syntax_error(
                    file,
                    start..index,
                    "integer literal cannot have a leading zero",
                ));
            }
            let value = digits.parse::<i32>().map_err(|_| {
                syntax_error(file, start..index, "integer literal is outside i32 range")
            })?;
            tokens.push(Token::Integer {
                value,
                span: start..index,
            });
            continue;
        }
        if matches!(byte, b'+' | b'-') && bytes.get(index + 1) == Some(&byte) {
            return Err(syntax_error(
                file,
                index..index + 2,
                "increment and decrement operators are outside C0",
            ));
        }
        if let Some(operator) = ["&&", "||", "==", "!=", "<=", ">="]
            .into_iter()
            .find(|operator| rest.starts_with(operator))
        {
            tokens.push(Token::Symbol {
                value: operator.to_owned(),
                span: index..index + 2,
            });
            index += 2;
            continue;
        }
        if "(){};,+-*/%=!<>".contains(byte as char) {
            tokens.push(Token::Symbol {
                value: rest[..1].to_owned(),
                span: index..index + 1,
            });
            index += 1;
            continue;
        }
        let character = rest
            .chars()
            .next()
            .expect("source index must point to a character");
        return Err(syntax_error(
            file,
            index..index + character.len_utf8(),
            format!("unexpected character {character:?}"),
        ));
    }
    Ok(tokens)
}

fn is_keyword(word: &str) -> bool {
    matches!(
        word,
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
    )
}

fn binary_operator(symbol: &str) -> Option<(BinaryOp, u8)> {
    use BinaryOp::{And, Arithmetic, Compare, Or};
    Some(match symbol {
        "||" => (Or, 1),
        "&&" => (And, 2),
        "==" => (Compare(CompareOp::Eq), 3),
        "!=" => (Compare(CompareOp::Ne), 3),
        "<" => (Compare(CompareOp::Lt), 4),
        "<=" => (Compare(CompareOp::Le), 4),
        ">" => (Compare(CompareOp::Gt), 4),
        ">=" => (Compare(CompareOp::Ge), 4),
        "+" => (Arithmetic(I32Op::Add), 5),
        "-" => (Arithmetic(I32Op::Sub), 5),
        "*" => (Arithmetic(I32Op::Mul), 6),
        "/" => (Arithmetic(I32Op::Div), 6),
        "%" => (Arithmetic(I32Op::Rem), 6),
        _ => return None,
    })
}

impl Token {
    fn span(&self) -> Range<usize> {
        match self {
            Self::Keyword { span, .. }
            | Self::Ident { span, .. }
            | Self::Integer { span, .. }
            | Self::Symbol { span, .. } => span.clone(),
        }
    }
}

fn syntax_error(file: &str, span: Range<usize>, message: impl Into<String>) -> Box<Diagnostic> {
    let mut diagnostic = Diagnostic::project_config(
        "E-C0-SYNTAX",
        message,
        "write a c0-safe/0.1 main function with an integer return expression",
    );
    diagnostic.category = "user_source".to_owned();
    diagnostic.stage = "parse".to_owned();
    diagnostic.primary = Some(Box::new(SourceSpan {
        file: file.to_owned(),
        start: span.start,
        end: span.end,
    }));
    diagnostic
}

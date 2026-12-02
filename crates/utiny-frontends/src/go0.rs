use std::collections::BTreeMap;
use std::ops::Range;
use std::path::Path;

mod integer;

use crate::facts::{AnalysisFacts, EntityKind};
use crate::{BodyCache, CachedBody, LexCache, TokenSpans};
use integer::Integer;
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult, RelatedSpan, SourceSpan};
use utiny_core::source::{CapturedFile, digest_bytes};
use utiny_ir::{
    BlockIr, CompareOp, FunctionIr, I32Op, Instruction, Overflow, ProgramIr, Terminator, ValueType,
};

pub fn lower_main(
    file: &CapturedFile,
    target: &str,
    snapshot_id: &str,
) -> Result<ProgramIr, Box<Diagnostic>> {
    compile_project(std::slice::from_ref(file), target, snapshot_id, true)
        .map(|program| program.expect("build produces executable IR"))
}

pub fn compile_project(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
) -> DiagnosticResult<Option<ProgramIr>> {
    compile_with_cache(files, target, snapshot_id, require_entry, None, None, None)
}

pub fn analyze_project(files: &[CapturedFile], facts: &mut AnalysisFacts) -> DiagnosticResult<()> {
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
) -> DiagnosticResult<Option<ProgramIr>> {
    let mut files: Vec<_> = files.iter().collect();
    files.sort_unstable_by(|left, right| left.logical_path.cmp(&right.logical_path));
    let inputs = files
        .into_iter()
        .map(|file| read_file(file, cache.as_mut()))
        .collect::<DiagnosticResult<Vec<_>>>()?;

    let mut package = None;
    let mut definitions = BTreeMap::new();
    for input in &inputs {
        let mut cursor = Cursor::new(&input.tokens, input.file, input.len);
        cursor.expect("package")?;
        let name = cursor.expect_identifier()?;
        cursor.expect(";")?;
        if let Some((previous, original_file)) = package {
            check_package(name, input.file, previous, original_file)?;
        } else {
            package = Some((name, input.file));
        }

        while cursor.peek().is_some() {
            let function = FunctionDecl::parse(&mut cursor)?;
            if let Some(previous) = definitions.get(function.name.text) {
                return Err(function.duplicate(previous));
            }
            if let Some(facts) = facts.as_deref_mut() {
                let body_start = function.body[0].span.start;
                let body_end = function.body.last().expect("function body").span.end;
                facts.declare(
                    function.name.text,
                    input.file,
                    &function.name.span,
                    EntityKind::Function {
                        params: function
                            .params
                            .iter()
                            .map(|parameter| parameter.ty)
                            .collect(),
                        result: function.return_type,
                        definition_digest: Some(digest_bytes(&input.bytes[body_start..body_end])),
                    },
                );
            }
            definitions.insert(function.name.text, function);
        }
    }

    let mut functions: Vec<_> = definitions.values().collect();
    if let Some(index) = functions
        .iter()
        .position(|function| function.name.text == "main")
    {
        functions[..=index].rotate_right(1);
    }
    let indices = functions
        .iter()
        .enumerate()
        .map(|(index, function)| (function.name.text, index))
        .collect();
    if let Some(cache) = body_cache.as_deref_mut() {
        let name = package.map_or("", |(name, _)| name.text);
        cache.prepare(&declaration_environment(name, &functions));
    }

    let mut lowered = Vec::new();
    for function in functions {
        if let Some(ir) = lower_function(
            function,
            &definitions,
            &indices,
            require_entry,
            facts.as_deref_mut(),
            body_cache.as_mut(),
        )? {
            lowered.push(ir);
        }
    }
    if !require_entry {
        return Ok(None);
    }
    require_main(package, definitions.get("main"))?;
    Ok(Some(ProgramIr {
        target: target.to_owned(),
        snapshot_id: snapshot_id.to_owned(),
        functions: lowered,
    }))
}

fn declaration_environment(package: &str, functions: &[&FunctionDecl<'_>]) -> Vec<u8> {
    fn write_text(bytes: &mut Vec<u8>, text: &str) {
        bytes.extend_from_slice(&(text.len() as u64).to_le_bytes());
        bytes.extend_from_slice(text.as_bytes());
    }

    fn type_tag(ty: ValueType) -> u8 {
        match ty {
            ValueType::I32 => 0,
            ValueType::Bool => 1,
            ValueType::Unit => 2,
        }
    }

    let mut bytes = Vec::new();
    write_text(&mut bytes, package);
    // Function order determines the numeric call targets emitted by the parser.
    for function in functions {
        write_text(&mut bytes, function.file);
        write_text(&mut bytes, function.name.text);
        bytes.extend_from_slice(&(function.params.len() as u64).to_le_bytes());
        bytes.extend(function.params.iter().map(|param| type_tag(param.ty)));
        bytes.push(type_tag(function.return_type));
    }
    bytes
}

fn lower_function<'a>(
    function: &FunctionDecl<'a>,
    definitions: &BTreeMap<&'a str, FunctionDecl<'a>>,
    indices: &BTreeMap<&'a str, usize>,
    emit_ir: bool,
    facts: Option<&mut AnalysisFacts>,
    cache: Option<&mut &mut dyn BodyCache>,
) -> DiagnosticResult<Option<FunctionIr>> {
    let Some(cache) = cache else {
        return Parser::function(function, definitions, indices, emit_ir, facts);
    };
    let file = function.file;
    let name = function.name.text;
    let collect_facts = facts.is_some();
    if let Some(body) = cache.load_body(file, name, emit_ir, collect_facts) {
        if let Some(facts) = facts {
            facts.entities.extend(body.facts.entities);
            facts.references.extend(body.facts.references);
        }
        return Ok(body.ir);
    }

    let mut local_facts = AnalysisFacts::default();
    let result = Parser::function(
        function,
        definitions,
        indices,
        emit_ir,
        collect_facts.then_some(&mut local_facts),
    );
    if let Ok(ir) = &result {
        cache.store_body(
            file,
            name,
            emit_ir,
            collect_facts,
            CachedBody {
                ir: ir.clone(),
                facts: local_facts.clone(),
            },
        );
    }
    if let Some(facts) = facts {
        facts.entities.extend(local_facts.entities);
        facts.references.extend(local_facts.references);
    }
    result
}

struct ParsedFile<'a> {
    file: &'a str,
    bytes: &'a [u8],
    len: usize,
    tokens: Vec<Token<'a>>,
}

fn read_file<'a>(
    file: &'a CapturedFile,
    cache: Option<&mut &mut dyn LexCache>,
) -> DiagnosticResult<ParsedFile<'a>> {
    let source = std::str::from_utf8(&file.bytes).map_err(|_| {
        Diagnostic::project_config(
            "E-INPUT-UTF8",
            format!("source file is not valid UTF-8: {}", file.logical_path),
            "save the listed source file as UTF-8 and retry",
        )
    })?;
    let tokens = match cache {
        Some(cache) => cached_tokens(source, file, *cache)?,
        None => tokenize(source, &file.logical_path)?,
    };
    Ok(ParsedFile {
        file: &file.logical_path,
        bytes: &file.bytes,
        len: source.len(),
        tokens,
    })
}

fn check_package(
    name: &Token<'_>,
    file: &str,
    previous: &Token<'_>,
    original_file: &str,
) -> DiagnosticResult<()> {
    let same_directory = Path::new(file).parent() == Path::new(original_file).parent();
    if name.text == previous.text && same_directory {
        return Ok(());
    }
    let message = if same_directory {
        format!(
            "expected package {:?}, found {:?}",
            previous.text, name.text
        )
    } else {
        "all Go0 source files must be in the same directory".to_owned()
    };
    let mut error = source_error(file, name.span.clone(), "E-GO0-PACKAGE", "bind", message);
    error.constraint_id = Some("project.file_scope".to_owned());
    error.related.push(related(
        original_file,
        &previous.span,
        "package established here",
    ));
    Err(error)
}

fn require_main(
    package: Option<(&Token<'_>, &str)>,
    function: Option<&FunctionDecl<'_>>,
) -> DiagnosticResult<()> {
    let Some((name, file)) = package else {
        return Err(Diagnostic::project_config(
            "E-GO0-ENTRY",
            "Go0 build has no source package",
            "list a package main containing func main()",
        ));
    };
    let (file, span, message) = match function {
        _ if name.text != "main" => (file, &name.span, "executable package must be named main"),
        None => (file, &name.span, "package main must declare func main()"),
        Some(function) if function.params.is_empty() && function.return_type == ValueType::Unit => {
            return Ok(());
        }
        Some(function) => (
            function.file,
            &function.name.span,
            "main must have no parameters or result",
        ),
    };
    let mut error = source_error(file, span.clone(), "E-GO0-ENTRY", "bind", message);
    error.constraint_id = Some("entry.executable".to_owned());
    Err(error)
}

fn related(file: &str, span: &Range<usize>, label: &str) -> RelatedSpan {
    RelatedSpan {
        file: file.to_owned(),
        start: span.start,
        end: span.end,
        label: label.to_owned(),
    }
}

struct Token<'a> {
    text: &'a str,
    span: Range<usize>,
    ends_line: bool,
}

struct FunctionDecl<'a> {
    file: &'a str,
    name: &'a Token<'a>,
    params: Vec<Parameter<'a>>,
    return_type: ValueType,
    body: &'a [Token<'a>],
}

struct Parameter<'a> {
    name: &'a Token<'a>,
    ty: ValueType,
}

impl<'a> FunctionDecl<'a> {
    fn parse(cursor: &mut Cursor<'a>) -> DiagnosticResult<Self> {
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
                crate::local_slot_limit(cursor.file, name.span.clone(), params.len())?;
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

    fn duplicate(&self, previous: &Self) -> Box<Diagnostic> {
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

struct Cursor<'a> {
    tokens: std::slice::Iter<'a, Token<'a>>,
    file: &'a str,
    source_len: usize,
}

impl<'a> Cursor<'a> {
    fn new(tokens: &'a [Token<'a>], file: &'a str, source_len: usize) -> Self {
        Self {
            tokens: tokens.iter(),
            file,
            source_len,
        }
    }

    fn peek(&self) -> Option<&'a Token<'a>> {
        self.tokens.as_slice().first()
    }

    fn consume(&mut self, text: &str) -> bool {
        if self.peek().is_some_and(|token| token.text == text) {
            self.tokens.next();
            return true;
        }
        false
    }

    fn expect(&mut self, text: &str) -> DiagnosticResult<()> {
        if self.consume(text) {
            Ok(())
        } else {
            Err(self.error(format!("expected {text:?}")))
        }
    }

    fn expect_identifier(&mut self) -> DiagnosticResult<&'a Token<'a>> {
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

    fn expect_type(&mut self) -> DiagnosticResult<ValueType> {
        self.consume_type()
            .ok_or_else(|| self.error("expected int or bool"))
    }

    fn error(&self, message: impl Into<String>) -> Box<Diagnostic> {
        let span = self
            .peek()
            .map(|token| token.span.clone())
            .unwrap_or(self.source_len..self.source_len);
        syntax_error(self.file, span, message)
    }
}

fn insert_semicolon(tokens: &mut Vec<Token<'_>>, offset: usize) {
    if tokens.last().is_some_and(|token| token.ends_line) {
        tokens.push(Token {
            text: ";",
            span: offset..offset,
            ends_line: false,
        });
    }
}

fn cached_tokens<'a>(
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

fn restore_tokens(source: &str, spans: TokenSpans) -> Vec<Token<'_>> {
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

fn tokenize<'a>(source: &'a str, file: &str) -> Result<Vec<Token<'a>>, Box<Diagnostic>> {
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < source.len() {
        let start = index;
        let rest = &source[start..];
        let byte = rest.as_bytes()[0];
        if matches!(byte, b' ' | b'\t' | b'\r' | b'\n') {
            if byte == b'\n' {
                insert_semicolon(&mut tokens, start);
            }
            index += 1;
            continue;
        }
        if rest.starts_with("//") {
            index += rest.find('\n').unwrap_or(rest.len());
            continue;
        }
        if let Some(comment) = rest.strip_prefix("/*") {
            let Some(end) = comment.find("*/") else {
                return Err(syntax_error(
                    file,
                    start..source.len(),
                    "unterminated block comment",
                ));
            };
            if let Some(offset) = comment[..end].find('\n') {
                insert_semicolon(&mut tokens, start + 2 + offset);
            }
            index += end + 4;
            continue;
        }

        let ends_line = if starts_identifier(byte) {
            index += 1;
            while source
                .as_bytes()
                .get(index)
                .is_some_and(|next| next.is_ascii_alphanumeric() || *next == b'_')
            {
                index += 1;
            }
            let word = &source[start..index];
            !is_keyword(word) || matches!(word, "break" | "continue" | "fallthrough" | "return")
        } else if byte.is_ascii_digit() {
            index += 1;
            while source.as_bytes().get(index).is_some_and(u8::is_ascii_digit) {
                index += 1;
            }
            if byte == b'0' && index > start + 1 {
                return Err(syntax_error(
                    file,
                    start..index,
                    "decimal literal has a leading zero",
                ));
            }
            true
        } else if let Some(operator) = [":=", "<=", ">=", "==", "!=", "&&", "||", "++", "--"]
            .into_iter()
            .find(|operator| rest.starts_with(operator))
        {
            index += operator.len();
            matches!(operator, "++" | "--")
        } else if b"(){}[];=+-*/%!<>,".contains(&byte) {
            index += 1;
            matches!(byte, b')' | b']' | b'}')
        } else {
            let character = rest.chars().next().expect("source remainder is non-empty");
            return Err(syntax_error(
                file,
                start..start + character.len_utf8(),
                format!("unexpected character {character:?}"),
            ));
        };
        tokens.push(Token {
            text: &source[start..index],
            span: start..index,
            ends_line,
        });
    }
    insert_semicolon(&mut tokens, source.len());
    Ok(tokens)
}

fn starts_identifier(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

fn is_keyword(word: &str) -> bool {
    matches!(
        word,
        "break"
            | "case"
            | "chan"
            | "const"
            | "continue"
            | "default"
            | "defer"
            | "else"
            | "fallthrough"
            | "for"
            | "func"
            | "go"
            | "goto"
            | "if"
            | "import"
            | "interface"
            | "map"
            | "package"
            | "range"
            | "return"
            | "select"
            | "struct"
            | "switch"
            | "type"
            | "var"
    )
}

fn is_identifier(word: &str) -> bool {
    word.as_bytes()
        .first()
        .copied()
        .is_some_and(starts_identifier)
        && !is_keyword(word)
        && !matches!(word, "_" | "int" | "bool" | "true" | "false")
}

struct Parser<'a, 'project, 'facts> {
    cursor: Cursor<'a>,
    definitions: &'project BTreeMap<&'a str, FunctionDecl<'a>>,
    indices: &'project BTreeMap<&'a str, usize>,
    return_type: ValueType,
    function: &'a str,
    facts: Option<&'facts mut AnalysisFacts>,
    emit_ir: bool,
    scopes: Vec<BTreeMap<&'a str, Local<'a>>>,
    loops: Vec<LoopContext>,
    blocks: Vec<BlockIr>,
    current_block: Option<usize>,
    next_slot: usize,
}

struct LoopContext {
    continue_block: Option<usize>,
    break_blocks: Vec<usize>,
    has_break: bool,
}

#[derive(Clone, Copy)]
struct Local<'a> {
    slot: usize,
    ty: ValueType,
    declaration: &'a Token<'a>,
}

struct Expression {
    span: Range<usize>,
    ty: ValueType,
    kind: ExpressionKind,
}

enum ExpressionKind {
    Integer(Integer),
    Boolean(bool),
    Load(usize),
    Call {
        function: usize,
        arguments: Vec<Expression>,
    },
    Unary(Instruction, Box<Expression>),
    Binary {
        operator: BinaryOp,
        operator_span: Range<usize>,
        left: Box<Expression>,
        right: Box<Expression>,
    },
}

impl Expression {
    fn integer(span: Range<usize>, value: Integer) -> Self {
        Self {
            span,
            ty: ValueType::I32,
            kind: ExpressionKind::Integer(value),
        }
    }

    fn boolean(span: Range<usize>, value: bool) -> Self {
        Self {
            span,
            ty: ValueType::Bool,
            kind: ExpressionKind::Boolean(value),
        }
    }

    fn can_branch(&self) -> bool {
        match &self.kind {
            ExpressionKind::Unary(_, value) => value.can_branch(),
            ExpressionKind::Binary {
                operator: BinaryOp::And | BinaryOp::Or,
                ..
            } => true,
            ExpressionKind::Binary { left, right, .. } => left.can_branch() || right.can_branch(),
            ExpressionKind::Call { arguments, .. } => arguments.iter().any(Expression::can_branch),
            _ => false,
        }
    }
}

#[derive(Clone, Copy)]
enum BinaryOp {
    Arithmetic(I32Op),
    Compare(CompareOp),
    And,
    Or,
}

fn binary_operator(token: &str) -> Option<(BinaryOp, u8)> {
    use BinaryOp::{And, Arithmetic, Compare, Or};
    Some(match token {
        "||" => (Or, 1),
        "&&" => (And, 2),
        "==" => (Compare(CompareOp::Eq), 3),
        "!=" => (Compare(CompareOp::Ne), 3),
        "<" => (Compare(CompareOp::Lt), 3),
        "<=" => (Compare(CompareOp::Le), 3),
        ">" => (Compare(CompareOp::Gt), 3),
        ">=" => (Compare(CompareOp::Ge), 3),
        "+" => (Arithmetic(I32Op::Add), 4),
        "-" => (Arithmetic(I32Op::Sub), 4),
        "*" => (Arithmetic(I32Op::Mul), 5),
        "/" => (Arithmetic(I32Op::Div), 5),
        "%" => (Arithmetic(I32Op::Rem), 5),
        _ => return None,
    })
}

impl<'a, 'project, 'facts> Parser<'a, 'project, 'facts> {
    fn function(
        declaration: &FunctionDecl<'a>,
        definitions: &'project BTreeMap<&'a str, FunctionDecl<'a>>,
        indices: &'project BTreeMap<&'a str, usize>,
        emit_ir: bool,
        facts: Option<&'facts mut AnalysisFacts>,
    ) -> DiagnosticResult<Option<FunctionIr>> {
        let mut parser = Self {
            cursor: Cursor::new(
                declaration.body,
                declaration.file,
                declaration
                    .body
                    .last()
                    .expect("function body contains braces")
                    .span
                    .end,
            ),
            definitions,
            indices,
            return_type: declaration.return_type,
            function: declaration.name.text,
            facts,
            emit_ir,
            scopes: vec![BTreeMap::new()],
            loops: Vec::new(),
            blocks: Vec::new(),
            current_block: None,
            next_slot: declaration.params.len(),
        };
        for (slot, parameter) in declaration.params.iter().enumerate() {
            let local = Local {
                slot,
                ty: parameter.ty,
                declaration: parameter.name,
            };
            if let Some(previous) = parser.scopes[0].insert(parameter.name.text, local) {
                return Err(parser.duplicate_binding_error(
                    parameter.name,
                    previous.declaration,
                    format!("duplicate parameter {:?}", parameter.name.text),
                    "decl.parameter",
                ));
            }
            if let Some(facts) = parser.facts.as_deref_mut() {
                facts.declare(
                    parameter.name.text,
                    declaration.file,
                    &parameter.name.span,
                    EntityKind::Parameter(parameter.ty),
                );
            }
        }
        parser.current_block = Some(parser.new_block());
        let terminates = parser.parse_block_contents()?;
        if !terminates && declaration.return_type != ValueType::Unit {
            let mut error = source_error(
                declaration.file,
                declaration
                    .body
                    .last()
                    .expect("function body contains braces")
                    .span
                    .clone(),
                "E-GO0-RETURN",
                "type_check",
                format!(
                    "function {:?} can end without returning a value",
                    declaration.name.text
                ),
            );
            error.constraint_id = Some("return.paths".to_owned());
            return Err(error);
        }
        Ok(emit_ir.then(|| FunctionIr {
            name: declaration.name.text.to_owned(),
            params: declaration
                .params
                .iter()
                .map(|parameter| parameter.ty)
                .collect(),
            return_type: declaration.return_type,
            entry: 0,
            blocks: parser.blocks,
        }))
    }

    fn parse_block(&mut self) -> DiagnosticResult<bool> {
        self.scopes.push(BTreeMap::new());
        let terminates = self.parse_block_contents()?;
        self.scopes.pop();
        Ok(terminates)
    }

    fn parse_block_contents(&mut self) -> DiagnosticResult<bool> {
        self.cursor.expect("{")?;
        let mut terminates = false;
        while !self.cursor.consume("}") {
            if self.cursor.consume(";") {
                continue;
            }
            terminates = self.parse_statement()?;
            if self.cursor.consume("}") {
                break;
            }
            self.cursor.expect(";")?;
        }
        Ok(terminates)
    }

    fn parse_statement(&mut self) -> DiagnosticResult<bool> {
        match self.cursor.peek().map(|token| token.text) {
            Some("{") => self.parse_block(),
            Some("if") => self.parse_if(),
            Some("for") => self.parse_for(),
            Some("break" | "continue") => self.parse_loop_control().map(|()| false),
            Some("var") => self.parse_var().map(|()| false),
            Some("return") => self.parse_return().map(|()| true),
            Some(name) if is_identifier(name) => self.parse_named_statement().map(|()| false),
            _ => Err(self.cursor.error("expected Go0 statement")),
        }
    }

    fn parse_return(&mut self) -> DiagnosticResult<()> {
        let keyword = self.cursor.peek().expect("return token");
        self.cursor.expect("return")?;
        let empty = self
            .cursor
            .peek()
            .is_none_or(|token| matches!(token.text, "}" | ";"));
        if empty && self.return_type != ValueType::Unit {
            return Err(self.type_error(
                keyword.span.clone(),
                &self.return_type,
                &ValueType::Unit,
                "return.paths",
            ));
        }
        if !empty {
            let value = self.parse_expression(1)?;
            self.require_type(&value, &self.return_type, "return.paths")?;
            self.require_i32_range(&value)?;
            self.emit_expression(&value)?;
        }
        self.end_block(Terminator::Return);
        Ok(())
    }

    fn parse_if(&mut self) -> DiagnosticResult<bool> {
        self.cursor.expect("if")?;
        let condition = self.parse_condition()?;
        let (then_block, else_block) = self.branch_on(&condition)?;
        self.current_block = then_block;
        let then_terminates = self.parse_block()?;
        let then_end = self.current_block;

        self.current_block = else_block;
        let else_terminates = if self.cursor.consume("else") {
            if self.cursor.peek().is_some_and(|token| token.text == "if") {
                self.parse_if()?
            } else {
                self.parse_block()?
            }
        } else {
            false
        };
        if let (Some(then_end), Some(else_end)) = (then_end, self.current_block) {
            let join = self.new_block();
            self.blocks[then_end].terminator = Terminator::Jump { target: join };
            self.blocks[else_end].terminator = Terminator::Jump { target: join };
            self.current_block = Some(join);
        } else {
            self.current_block = self.current_block.or(then_end);
        }
        Ok(then_terminates && else_terminates)
    }

    fn parse_for(&mut self) -> DiagnosticResult<bool> {
        self.cursor.expect("for")?;
        self.reject_range_clause()?;
        self.scopes.push(BTreeMap::new());
        let has_clause = self.parse_for_init()?;
        let head = self.current_block.map(|_| self.new_block());
        self.jump_to(head);
        self.current_block = head;

        let condition = if self
            .cursor
            .peek()
            .is_some_and(|token| token.text == "{" || (has_clause && token.text == ";"))
        {
            None
        } else {
            Some(self.parse_condition()?)
        };
        if has_clause {
            self.cursor.expect(";")?;
        }
        let (body, mut exit) = match &condition {
            Some(condition) => self.branch_on(condition)?,
            None => (head, None),
        };

        let continue_block = if has_clause && self.cursor.peek().is_some_and(|t| t.text != "{") {
            let post = head.map(|_| self.new_block());
            self.current_block = post;
            let name = self.cursor.expect_identifier()?;
            self.parse_assignment(name, false)?;
            self.jump_to(head);
            post
        } else {
            head
        };
        self.loops.push(LoopContext {
            continue_block,
            break_blocks: Vec::new(),
            has_break: false,
        });
        self.current_block = body;
        self.parse_block()?;
        self.jump_to(continue_block);

        let context = self.loops.pop().expect("loop context was pushed");
        if !context.break_blocks.is_empty() {
            let target = *exit.get_or_insert_with(|| self.new_block());
            for block in context.break_blocks {
                self.blocks[block].terminator = Terminator::Jump { target };
            }
        }
        self.current_block = exit;
        self.scopes.pop();
        Ok(condition.is_none() && !context.has_break)
    }

    fn reject_range_clause(&self) -> DiagnosticResult<()> {
        let tokens = self.cursor.tokens.as_slice();
        let (range, operand) = match tokens {
            [range, operand, ..] if range.text == "range" => (range, operand),
            [name, assignment, range, operand, ..]
                if (is_identifier(name.text) || name.text == "_")
                    && matches!(assignment.text, "=" | ":=")
                    && range.text == "range" =>
            {
                (range, operand)
            }
            [first, comma, second, assignment, range, operand, ..]
                if (is_identifier(first.text) || first.text == "_")
                    && comma.text == ","
                    && (is_identifier(second.text) || second.text == "_")
                    && matches!(assignment.text, "=" | ":=")
                    && range.text == "range" =>
            {
                (range, operand)
            }
            _ => return Ok(()),
        };
        if matches!(operand.text, "{" | "}" | ";") {
            return Ok(());
        }
        Err(crate::unsupported_feature(
            self.cursor.file,
            range.span.clone(),
            "stmt.range",
            "range clauses are outside the Go0 profile",
            "use a conditional or three-clause for loop",
        ))
    }

    fn parse_for_init(&mut self) -> DiagnosticResult<bool> {
        if self.cursor.consume(";") {
            return Ok(true);
        }
        let tokens = self.cursor.tokens.as_slice();
        if matches!(tokens, [name, operator, ..] if is_identifier(name.text) && matches!(operator.text, "=" | ":="))
        {
            let name = self.cursor.expect_identifier()?;
            self.parse_assignment(name, true)?;
            self.cursor.expect(";")?;
            return Ok(true);
        }
        Ok(false)
    }

    fn parse_loop_control(&mut self) -> DiagnosticResult<()> {
        let token = self.cursor.tokens.next().expect("loop control token");
        let Some(context) = self.loops.last_mut() else {
            let mut error = source_error(
                self.cursor.file,
                token.span.clone(),
                "E-GO0-LOOP-CONTROL",
                "bind",
                format!("{} requires an enclosing loop", token.text),
            );
            error.constraint_id = Some("stmt.loop_control".to_owned());
            return Err(error);
        };
        if token.text == "break" {
            context.has_break = true;
            context.break_blocks.extend(self.current_block.take());
        } else {
            let target = context.continue_block;
            self.jump_to(target);
        }
        Ok(())
    }

    fn parse_condition(&mut self) -> DiagnosticResult<Expression> {
        let condition = self.parse_expression(1)?;
        self.require_type(&condition, &ValueType::Bool, "operator.conditions")?;
        Ok(condition)
    }

    fn branch_on(
        &mut self,
        condition: &Expression,
    ) -> DiagnosticResult<(Option<usize>, Option<usize>)> {
        if self.current_block.is_none() {
            return Ok((None, None));
        }
        self.emit_expression(condition)?;
        let if_true = self.new_block();
        let if_false = self.new_block();
        self.end_block(Terminator::Branch { if_true, if_false });
        Ok((Some(if_true), Some(if_false)))
    }

    fn jump_to(&mut self, target: Option<usize>) {
        if let Some(target) = target {
            self.end_block(Terminator::Jump { target });
        }
    }

    fn parse_var(&mut self) -> Result<(), Box<Diagnostic>> {
        self.cursor.expect("var")?;
        let name = self.cursor.expect_identifier()?;
        let ty = self.cursor.expect_type()?;
        let value = if self.cursor.consume("=") {
            self.parse_expression(1)?
        } else {
            let kind = match ty {
                ValueType::I32 => ExpressionKind::Integer(Integer::default()),
                ValueType::Bool => ExpressionKind::Boolean(false),
                ValueType::Unit => unreachable!("Go0 locals are int or bool"),
            };
            Expression {
                span: name.span.clone(),
                ty,
                kind,
            }
        };
        self.declare(name, ty, &value)
    }

    fn parse_named_statement(&mut self) -> DiagnosticResult<()> {
        let name = self.cursor.expect_identifier()?;
        if self.cursor.consume("(") {
            let call = self.parse_call(name)?;
            self.emit_expression(&call)?;
            if call.ty != ValueType::Unit {
                self.emit(Instruction::Drop);
            }
            return Ok(());
        }
        self.parse_assignment(name, true)
    }

    fn parse_assignment(
        &mut self,
        name: &'a Token<'a>,
        allow_short_decl: bool,
    ) -> DiagnosticResult<()> {
        if allow_short_decl && self.cursor.consume(":=") {
            let value = self.parse_expression(1)?;
            return self.declare(name, value.ty, &value);
        }
        self.cursor.expect("=")?;
        let local = *self.lookup(name)?;
        if let Some(facts) = self.facts.as_deref_mut() {
            facts.local(self.cursor.file, &name.span, &local.declaration.span);
        }
        let value = self.parse_expression(1)?;
        self.store(&local, &value)
    }

    fn declare(
        &mut self,
        name: &'a Token<'a>,
        ty: ValueType,
        value: &Expression,
    ) -> Result<(), Box<Diagnostic>> {
        if let Some(previous) = self.scopes.last().and_then(|scope| scope.get(name.text)) {
            return Err(self.duplicate_binding_error(
                name,
                previous.declaration,
                format!("duplicate local {:?}", name.text),
                "scope.lexical",
            ));
        }
        let local = Local {
            slot: self.new_local(ty, name.span.clone())?,
            ty,
            declaration: name,
        };
        self.store(&local, value)?;
        if let Some(facts) = self.facts.as_deref_mut() {
            facts.declare(
                name.text,
                self.cursor.file,
                &name.span,
                EntityKind::Local(ty),
            );
        }
        self.scopes
            .last_mut()
            .expect("inside a block")
            .insert(name.text, local);
        Ok(())
    }

    fn store(&mut self, local: &Local<'_>, value: &Expression) -> Result<(), Box<Diagnostic>> {
        self.require_type(value, &local.ty, "type.assignment")?;
        self.require_i32_range(value)?;
        self.emit_expression(value)?;
        self.emit(Instruction::StoreLocal(local.slot));
        Ok(())
    }

    fn parse_expression(&mut self, min_precedence: u8) -> Result<Expression, Box<Diagnostic>> {
        let mut left = self.parse_operand()?;
        while let Some((op, precedence)) = self
            .cursor
            .peek()
            .and_then(|token| binary_operator(token.text))
        {
            if precedence < min_precedence {
                break;
            }
            let operator = self
                .cursor
                .tokens
                .next()
                .expect("operator was just inspected");
            let right = self.parse_expression(precedence + 1)?;
            left = self.check_binary(op, operator.span.clone(), left, right)?;
        }
        Ok(left)
    }

    fn parse_operand(&mut self) -> Result<Expression, Box<Diagnostic>> {
        let token = self
            .cursor
            .tokens
            .next()
            .ok_or_else(|| self.cursor.error("expected expression"))?;
        let span = token.span.clone();
        match token.text {
            "+" | "-" | "!" => self.parse_unary(token),
            "(" => {
                let mut value = self.parse_expression(1)?;
                let end = self
                    .cursor
                    .peek()
                    .map_or(self.cursor.source_len, |closing| closing.span.end);
                self.cursor.expect(")")?;
                value.span = span.start..end;
                Ok(value)
            }
            "true" => Ok(Expression::boolean(span, true)),
            "false" => Ok(Expression::boolean(span, false)),
            number if number.as_bytes()[0].is_ascii_digit() => {
                Ok(Expression::integer(span, Integer::from_decimal(number)))
            }
            name if is_identifier(name) => {
                if self.cursor.consume("(") {
                    let call = self.parse_call(token)?;
                    if call.ty == ValueType::Unit {
                        let mut error = source_error(
                            self.cursor.file,
                            call.span,
                            "E-GO0-TYPE",
                            "type_check",
                            "a call without a result can only be used as a statement",
                        );
                        error.constraint_id = Some("type.call".to_owned());
                        return Err(error);
                    }
                    return Ok(call);
                }
                let local = *self.lookup(token)?;
                if let Some(facts) = self.facts.as_deref_mut() {
                    facts.local(self.cursor.file, &token.span, &local.declaration.span);
                }
                Ok(Expression {
                    span,
                    ty: local.ty,
                    kind: ExpressionKind::Load(local.slot),
                })
            }
            _ => Err(syntax_error(self.cursor.file, span, "expected expression")),
        }
    }

    fn parse_call(&mut self, name: &Token<'a>) -> DiagnosticResult<Expression> {
        if self.local(name).is_some() {
            let mut error = source_error(
                self.cursor.file,
                name.span.clone(),
                "E-GO0-TYPE",
                "type_check",
                format!("cannot call local {:?}", name.text),
            );
            error.constraint_id = Some("type.call".to_owned());
            return Err(error);
        }
        let callee = self
            .definitions
            .get(name.text)
            .ok_or_else(|| self.binding_error(name, format!("unknown function {:?}", name.text)))?;
        let mut arguments = Vec::new();
        let closing = loop {
            if let Some(token) = self.cursor.peek().filter(|token| token.text == ")") {
                self.cursor.tokens.next();
                break token;
            }
            arguments.push(self.parse_expression(1)?);
            if self.cursor.peek().is_none_or(|token| token.text != ")") {
                self.cursor.expect(",")?;
            }
        };
        let span = name.span.start..closing.span.end;
        if arguments.len() != callee.params.len() {
            let mut error = source_error(
                self.cursor.file,
                span,
                "E-GO0-CALL-ARITY",
                "type_check",
                format!(
                    "function {:?} expects {} arguments, found {}",
                    name.text,
                    callee.params.len(),
                    arguments.len()
                ),
            );
            error.expected = Some(Box::new(callee.params.len().into()));
            error.actual = Some(Box::new(arguments.len().into()));
            error.constraint_id = Some("type.call".to_owned());
            error.related.push(related(
                callee.file,
                &callee.name.span,
                "function declared here",
            ));
            return Err(error);
        }
        for (argument, parameter) in arguments.iter().zip(&callee.params) {
            self.require_type(argument, &parameter.ty, "type.call")
                .map_err(|mut error| {
                    error.related.push(related(
                        callee.file,
                        &parameter.name.span,
                        "parameter declared here",
                    ));
                    error
                })?;
            self.require_i32_range(argument)?;
        }
        if let Some(facts) = self.facts.as_deref_mut() {
            facts.call(self.cursor.file, &name.span, self.function, name.text);
        }
        Ok(Expression {
            span,
            ty: callee.return_type,
            kind: ExpressionKind::Call {
                function: self.indices[name.text],
                arguments,
            },
        })
    }

    fn parse_unary(&mut self, token: &Token<'_>) -> Result<Expression, Box<Diagnostic>> {
        let mut value = self.parse_operand()?;
        let span = token.span.start..value.span.end;
        match token.text {
            "+" => {
                self.require_type(&value, &ValueType::I32, "expr.operators")?;
                value.span = span;
                Ok(value)
            }
            "-" => {
                self.require_type(&value, &ValueType::I32, "expr.operators")?;
                if let ExpressionKind::Integer(integer) = value.kind {
                    return Ok(Expression::integer(span, integer.negated()));
                }
                Ok(Expression {
                    span,
                    ty: ValueType::I32,
                    kind: ExpressionKind::Unary(
                        self.wrapping(I32Op::Neg, &token.span),
                        Box::new(value),
                    ),
                })
            }
            _ => {
                self.require_type(&value, &ValueType::Bool, "operator.conditions")?;
                if let ExpressionKind::Boolean(boolean) = value.kind {
                    return Ok(Expression::boolean(span, !boolean));
                }
                Ok(Expression {
                    span,
                    ty: ValueType::Bool,
                    kind: ExpressionKind::Unary(Instruction::Not, Box::new(value)),
                })
            }
        }
    }

    fn check_binary(
        &self,
        op: BinaryOp,
        operator_span: Range<usize>,
        left: Expression,
        right: Expression,
    ) -> Result<Expression, Box<Diagnostic>> {
        let span = left.span.start..right.span.end;
        let operand_ty = match op {
            BinaryOp::And | BinaryOp::Or => ValueType::Bool,
            BinaryOp::Compare(CompareOp::Eq | CompareOp::Ne) => left.ty,
            _ => ValueType::I32,
        };
        self.require_type(&left, &operand_ty, "expr.operators")?;
        self.require_type(&right, &operand_ty, "expr.operators")?;

        if matches!(op, BinaryOp::Arithmetic(I32Op::Div | I32Op::Rem))
            && matches!(&right.kind, ExpressionKind::Integer(integer) if integer.is_zero())
        {
            let mut diagnostic = source_error(
                self.cursor.file,
                right.span,
                "E-GO0-DIV-ZERO",
                "type_check",
                "constant zero divisor",
            );
            diagnostic.constraint_id = Some("arith.divide".to_owned());
            return Err(diagnostic);
        }
        if let (ExpressionKind::Integer(lhs), ExpressionKind::Integer(rhs)) =
            (&left.kind, &right.kind)
        {
            return Ok(fold_integer(op, lhs, rhs, span));
        }
        if let (ExpressionKind::Boolean(lhs), ExpressionKind::Boolean(rhs)) =
            (&left.kind, &right.kind)
        {
            let result = match op {
                BinaryOp::And => *lhs && *rhs,
                BinaryOp::Or => *lhs || *rhs,
                BinaryOp::Compare(CompareOp::Eq) => lhs == rhs,
                BinaryOp::Compare(CompareOp::Ne) => lhs != rhs,
                _ => unreachable!("operator types were checked"),
            };
            return Ok(Expression::boolean(span, result));
        }
        self.require_i32_range(&left)?;
        self.require_i32_range(&right)?;
        let ty = if matches!(op, BinaryOp::Arithmetic(_)) {
            ValueType::I32
        } else {
            ValueType::Bool
        };
        Ok(Expression {
            span,
            ty,
            kind: ExpressionKind::Binary {
                operator: op,
                operator_span,
                left: Box::new(left),
                right: Box::new(right),
            },
        })
    }

    fn require_type(
        &self,
        value: &Expression,
        expected: &ValueType,
        constraint: &str,
    ) -> Result<(), Box<Diagnostic>> {
        if value.ty == *expected {
            return Ok(());
        }
        Err(self.type_error(value.span.clone(), expected, &value.ty, constraint))
    }

    fn type_error(
        &self,
        span: Range<usize>,
        expected: &ValueType,
        actual: &ValueType,
        constraint: &str,
    ) -> Box<Diagnostic> {
        let expected = type_name(expected);
        let actual = type_name(actual);
        let mut error = source_error(
            self.cursor.file,
            span,
            "E-GO0-TYPE",
            "type_check",
            format!("expected {expected} expression, found {actual}"),
        );
        error.expected = Some(Box::new(expected.into()));
        error.actual = Some(Box::new(actual.into()));
        error.constraint_id = Some(constraint.to_owned());
        error
    }

    fn require_i32_range(&self, value: &Expression) -> Result<(), Box<Diagnostic>> {
        if matches!(&value.kind, ExpressionKind::Integer(integer) if integer.as_i32().is_none()) {
            return Err(self.constant_range(value.span.clone()));
        }
        Ok(())
    }

    fn constant_range(&self, span: Range<usize>) -> Box<Diagnostic> {
        let mut diagnostic = source_error(
            self.cursor.file,
            span,
            "E-GO0-CONST-RANGE",
            "type_check",
            "integer constant is outside the supported range",
        );
        diagnostic.constraint_id = Some("type.materialize".to_owned());
        diagnostic
    }

    fn emit_expression(&mut self, value: &Expression) -> DiagnosticResult<()> {
        if !self.emit_ir || self.current_block.is_none() {
            return Ok(());
        }
        match &value.kind {
            ExpressionKind::Integer(value) => self.emit(Instruction::ConstI32(
                value.as_i32().expect("checked Go0 integer materialization"),
            )),
            ExpressionKind::Boolean(value) => self.emit(Instruction::ConstBool(*value)),
            ExpressionKind::Load(slot) => self.emit(Instruction::LoadLocal(*slot)),
            ExpressionKind::Call {
                function,
                arguments,
            } => {
                self.emit_call(*function, arguments)?;
            }
            ExpressionKind::Unary(op, operand) => {
                self.emit_expression(operand)?;
                self.emit(op.clone());
            }
            ExpressionKind::Binary {
                operator: BinaryOp::And,
                left,
                right,
                ..
            } => self.emit_logical(left, right, false)?,
            ExpressionKind::Binary {
                operator: BinaryOp::Or,
                left,
                right,
                ..
            } => self.emit_logical(left, right, true)?,
            ExpressionKind::Binary {
                operator,
                operator_span,
                left,
                right,
            } => {
                self.emit_expression(left)?;
                if right.can_branch() {
                    // Branch edges require an empty stack. Spill the already evaluated left operand.
                    let left_slot = self.new_local(left.ty, left.span.clone())?;
                    self.emit(Instruction::StoreLocal(left_slot));
                    self.emit_expression(right)?;
                    let right_slot = self.new_local(right.ty, right.span.clone())?;
                    self.emit(Instruction::StoreLocal(right_slot));
                    self.emit(Instruction::LoadLocal(left_slot));
                    self.emit(Instruction::LoadLocal(right_slot));
                } else {
                    self.emit_expression(right)?;
                }
                let instruction = match operator {
                    BinaryOp::Arithmetic(op) => self.wrapping(*op, operator_span),
                    BinaryOp::Compare(op) => Instruction::Compare(*op),
                    _ => unreachable!("logical operators have dedicated lowering"),
                };
                self.emit(instruction);
            }
        }
        Ok(())
    }

    fn emit_call(&mut self, function: usize, arguments: &[Expression]) -> DiagnosticResult<()> {
        if arguments.iter().skip(1).any(Expression::can_branch) {
            // Branch edges require an empty stack. Keep evaluated arguments in temporaries.
            let mut slots = Vec::with_capacity(arguments.len());
            for argument in arguments {
                self.emit_expression(argument)?;
                let slot = self.new_local(argument.ty, argument.span.clone())?;
                self.emit(Instruction::StoreLocal(slot));
                slots.push(slot);
            }
            for slot in slots {
                self.emit(Instruction::LoadLocal(slot));
            }
        } else {
            for argument in arguments {
                self.emit_expression(argument)?;
            }
        }
        self.emit(Instruction::Call { function });
        Ok(())
    }

    fn wrapping(&self, op: I32Op, span: &Range<usize>) -> Instruction {
        Instruction::I32OpAt {
            op,
            overflow: Overflow::Wrapping,
            source: SourceSpan {
                file: self.cursor.file.to_owned(),
                start: span.start,
                end: span.end,
            },
        }
    }

    fn emit_logical(
        &mut self,
        left: &Expression,
        right: &Expression,
        short_value: bool,
    ) -> DiagnosticResult<()> {
        let output = self.new_local(ValueType::Bool, left.span.start..right.span.end)?;
        self.emit_expression(left)?;
        let short = self.new_block();
        let evaluate = self.new_block();
        let join = self.new_block();
        let (if_true, if_false) = if short_value {
            (short, evaluate)
        } else {
            (evaluate, short)
        };
        self.end_block(Terminator::Branch { if_true, if_false });

        self.current_block = Some(short);
        self.emit(Instruction::ConstBool(short_value));
        self.emit(Instruction::StoreLocal(output));
        self.end_block(Terminator::Jump { target: join });

        self.current_block = Some(evaluate);
        self.emit_expression(right)?;
        self.emit(Instruction::StoreLocal(output));
        self.end_block(Terminator::Jump { target: join });

        self.current_block = Some(join);
        self.emit(Instruction::LoadLocal(output));
        Ok(())
    }

    fn lookup(&self, name: &Token<'_>) -> Result<&Local<'a>, Box<Diagnostic>> {
        self.local(name)
            .ok_or_else(|| self.binding_error(name, format!("unknown local {:?}", name.text)))
    }

    fn local(&self, name: &Token<'_>) -> Option<&Local<'a>> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name.text))
    }

    fn binding_error(&self, name: &Token<'_>, message: String) -> Box<Diagnostic> {
        source_error(
            self.cursor.file,
            name.span.clone(),
            "E-GO0-BIND",
            "bind",
            message,
        )
    }

    fn duplicate_binding_error(
        &self,
        name: &Token<'_>,
        previous: &Token<'_>,
        message: String,
        constraint: &str,
    ) -> Box<Diagnostic> {
        let mut error = self.binding_error(name, message);
        error.constraint_id = Some(constraint.to_owned());
        error.related.push(related(
            self.cursor.file,
            &previous.span,
            "first declared here",
        ));
        error
    }

    fn new_block(&mut self) -> usize {
        let index = self.blocks.len();
        self.blocks.push(BlockIr {
            instructions: Vec::new(),
            terminator: Terminator::Return,
        });
        index
    }

    fn end_block(&mut self, terminator: Terminator) {
        if let Some(index) = self.current_block.take() {
            self.blocks[index].terminator = terminator;
        }
    }

    fn new_local(&mut self, ty: ValueType, span: Range<usize>) -> DiagnosticResult<usize> {
        let slot = self.next_slot;
        crate::local_slot_limit(self.cursor.file, span, slot)?;
        self.next_slot += 1;
        self.emit(Instruction::Local(slot, ty));
        Ok(slot)
    }

    fn emit(&mut self, instruction: Instruction) {
        if self.emit_ir {
            if let Some(index) = self.current_block {
                self.blocks[index].instructions.push(instruction);
            }
        }
    }
}

fn fold_integer(op: BinaryOp, left: &Integer, right: &Integer, span: Range<usize>) -> Expression {
    match op {
        BinaryOp::Arithmetic(op) => {
            let result = match op {
                I32Op::Add => left.add(right),
                I32Op::Sub => left.sub(right),
                I32Op::Mul => left.mul(right),
                I32Op::Div => left.div_rem(right).0,
                I32Op::Rem => left.div_rem(right).1,
                I32Op::Neg => unreachable!("binary operator cannot negate"),
            };
            Expression::integer(span, result)
        }
        BinaryOp::Compare(op) => {
            let result = match op {
                CompareOp::Eq => left == right,
                CompareOp::Ne => left != right,
                CompareOp::Lt => left < right,
                CompareOp::Le => left <= right,
                CompareOp::Gt => left > right,
                CompareOp::Ge => left >= right,
            };
            Expression::boolean(span, result)
        }
        _ => unreachable!("operator types were checked"),
    }
}

fn type_name(ty: &ValueType) -> &'static str {
    match ty {
        ValueType::I32 => "int",
        ValueType::Bool => "bool",
        ValueType::Unit => "unit",
    }
}

fn syntax_error(file: &str, span: Range<usize>, message: impl Into<String>) -> Box<Diagnostic> {
    source_error(file, span, "E-GO0-SYNTAX", "parse", message)
}

fn source_error(
    file: &str,
    span: Range<usize>,
    code: &str,
    stage: &str,
    message: impl Into<String>,
) -> Box<Diagnostic> {
    let mut diagnostic = Diagnostic::project_config(
        code,
        message,
        "write a go0/0.1 package main with a func main() entry",
    );
    diagnostic.stage = stage.to_owned();
    diagnostic.category = "user_source".to_owned();
    diagnostic.primary = Some(Box::new(SourceSpan {
        file: file.to_owned(),
        start: span.start,
        end: span.end,
    }));
    diagnostic
}

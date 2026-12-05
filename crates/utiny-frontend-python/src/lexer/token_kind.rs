use super::*;

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    // Structural
    Newline,
    Indent,
    Dedent,
    Eof,

    // Identifiers & Literals
    Ident(String),
    Int(String), // canonical decimal string (arbitrary precision)
    Float(f64),
    Imag(f64),
    Str(String),
    Bytes(Vec<u8>),
    /// Raw f-string body (excluding outer quotes) with byte offset of body start.
    FString {
        raw: bool,
        content: String,
        body_offset: usize,
    },

    // Keywords
    False,
    None,
    True,
    And,
    As,
    Assert,
    Async,
    Await,
    Break,
    Class,
    Continue,
    Def,
    Del,
    Elif,
    Else,
    Except,
    Finally,
    For,
    From,
    Global,
    If,
    Import,
    In,
    Is,
    Lambda,
    Nonlocal,
    Not,
    Or,
    Pass,
    Raise,
    Return,
    Try,
    While,
    With,
    Yield,

    // Operators & Delimiters
    Plus,
    Minus,
    Star,
    DoubleStar,
    Slash,
    DoubleSlash,
    Percent,
    At,
    LShift,
    RShift,
    Amp,
    Pipe,
    Caret,
    Tilde,
    ColonEqual,
    Lt,
    Gt,
    LtEq,
    GtEq,
    EqEq,
    NotEq,
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Comma,
    Colon,
    Dot,
    Ellipsis,
    Semi,
    Assign,
    Arrow,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    DoubleSlashEq,
    PercentEq,
    AtEq,
    AmpEq,
    PipeEq,
    CaretEq,
    RShiftEq,
    LShiftEq,
    DoubleStarEq,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum IndentStyle {
    Spaces,
    Tabs,
}

// The indent-span stack is seeded with one dummy span; `vec![range]` trips
// clippy's single-range heuristic even though the range is not collected.
#[allow(clippy::single_range_in_vec_init)]
pub fn lex(file: &str, src: &str, bag: &mut DiagnosticBag) -> Vec<Token> {
    let mut lexer = Lexer {
        file,
        src,
        bytes: src.as_bytes(),
        pos: 0,
        paren_depth: 0,
        indent_stack: vec![0],
        indent_spans: vec![0..0],
        indent_style: None,
        at_line_start: true,
        emitted_on_line: false,
        tokens: Vec::new(),
        bag,
        base_offset: 0,
    };
    lexer.run();
    lexer.tokens
}

/// Lexes an expression fragment inside an f-string `{...}` with exact source byte offsets.
#[allow(clippy::single_range_in_vec_init)]
pub fn lex_fragment(
    file: &str,
    src: &str,
    base_offset: usize,
    bag: &mut DiagnosticBag,
) -> Vec<Token> {
    let mut lexer = Lexer {
        file,
        src,
        bytes: src.as_bytes(),
        pos: 0,
        paren_depth: 1, // suppress indentation/newlines inside f-string expr
        indent_stack: vec![0],
        indent_spans: vec![base_offset..base_offset],
        indent_style: None,
        at_line_start: false,
        emitted_on_line: true,
        tokens: Vec::new(),
        bag,
        base_offset,
    };
    lexer.run();
    lexer.tokens
}

pub(super) struct Lexer<'a> {
    file: &'a str,
    pub(super) src: &'a str,
    pub(super) bytes: &'a [u8],
    pub(super) pos: usize,
    pub(super) paren_depth: usize,
    pub(super) indent_stack: Vec<usize>,
    pub(super) indent_spans: Vec<Span>,
    pub(super) indent_style: Option<IndentStyle>,
    pub(super) at_line_start: bool,
    pub(super) emitted_on_line: bool,
    pub(super) tokens: Vec<Token>,
    bag: &'a mut DiagnosticBag,
    pub(super) base_offset: usize,
}

impl<'a> Lexer<'a> {
    pub(super) fn span(&self, start: usize, end: usize) -> Span {
        (self.base_offset + start)..(self.base_offset + end)
    }

    pub(super) fn err_lex(&mut self, start: usize, end: usize, msg: impl Into<String>, help: &str) {
        let sp = self.span(start, end.max(start));
        let diag = Diagnostic::user_source_with_span(
            "E-PY-LEX",
            "lex",
            msg,
            SourceSpan {
                file: self.file.to_owned(),
                start: sp.start,
                end: sp.end,
            },
            help,
        );
        self.bag.push_boxed(diag);
    }

    pub(super) fn err_indent(
        &mut self,
        start: usize,
        end: usize,
        msg: impl Into<String>,
        related_span: Option<Span>,
    ) {
        let sp = self.span(start, end.max(start));
        let mut diag = Diagnostic::user_source_with_span(
            "E-PY-INDENT",
            "lex",
            msg,
            SourceSpan {
                file: self.file.to_owned(),
                start: sp.start,
                end: sp.end,
            },
            "use consistent spaces (not mixed tabs and spaces) matching an enclosing block indentation",
        );
        if let Some(rel) = related_span {
            if rel.end > rel.start {
                diag.related.push(RelatedSpan::new(
                    self.file.to_owned(),
                    rel.start,
                    rel.end,
                    "enclosing indentation level started here",
                ));
            }
        }
        self.bag.push_boxed(diag);
    }

    pub(super) fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    pub(super) fn peek_at(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.pos + offset).copied()
    }
}

use super::*;

/// Provenance recorded when a token is produced by expanding a `macro_rules!` invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacroOrigin {
    pub macro_name: String,
    pub call_span: SourceSpan,
    pub def_span: SourceSpan,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenKind {
    // Identifiers & keywords
    Ident(String),
    Lifetime(String), // e.g. `'a` stores `"a"` (without leading `'`)
    // Literals
    IntLit {
        raw: String,
        value: u128,
        suffix: Option<String>,
    },
    FloatLit {
        raw: String,
        value_bits: u64,
        suffix: Option<String>,
    },
    CharLit(char),
    ByteLit(u8),
    StrLit(String),
    ByteStrLit(Vec<u8>),
    // Delimiters
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    // Punctuation & operators
    ColonColon, // ::
    Arrow,      // ->
    FatArrow,   // =>
    DotDotEq,   // ..=
    DotDotDot,  // ...
    DotDot,     // ..
    EqEq,       // ==
    NotEq,      // !=
    Le,         // <=
    Ge,         // >=
    AndAnd,     // &&
    OrOr,       // ||
    ShlEq,      // <<=
    ShrEq,      // >>=
    Shl,        // <<
    Shr,        // >>
    PlusEq,     // +=
    MinusEq,    // -=
    StarEq,     // *=
    SlashEq,    // /=
    PercentEq,  // %=
    AmpEq,      // &=
    PipeEq,     // |=
    CaretEq,    // ^=
    Plus,       // +
    Minus,      // -
    Star,       // *
    Slash,      // /
    Percent,    // %
    Bang,       // !
    Amp,        // &
    Pipe,       // |
    Caret,      // ^
    Eq,         // =
    Lt,         // <
    Gt,         // >
    Dot,        // .
    Comma,      // ,
    Semi,       // ;
    Colon,      // :
    At,         // @
    Pound,      // #
    Dollar,     // $
    Question,   // ?
    Tilde,      // ~
    Eof,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: SourceSpan,
    pub origin: Option<Arc<MacroOrigin>>,
}

impl Token {
    pub fn is_kw(&self, kw: &str) -> bool {
        matches!(&self.kind, TokenKind::Ident(s) if s == kw)
    }

    pub fn display_text(&self) -> String {
        match &self.kind {
            TokenKind::Ident(s) => s.clone(),
            TokenKind::Lifetime(s) => format!("'{s}"),
            TokenKind::IntLit { raw, .. } | TokenKind::FloatLit { raw, .. } => raw.clone(),
            TokenKind::CharLit(c) => format!("{c:?}"),
            TokenKind::ByteLit(b) => format!("b'{}'", *b as char),
            TokenKind::StrLit(s) => format!("{s:?}"),
            TokenKind::ByteStrLit(b) => format!("b{:?}", String::from_utf8_lossy(b)),
            TokenKind::LParen => "(".to_owned(),
            TokenKind::RParen => ")".to_owned(),
            TokenKind::LBracket => "[".to_owned(),
            TokenKind::RBracket => "]".to_owned(),
            TokenKind::LBrace => "{".to_owned(),
            TokenKind::RBrace => "}".to_owned(),
            TokenKind::ColonColon => "::".to_owned(),
            TokenKind::Arrow => "->".to_owned(),
            TokenKind::FatArrow => "=>".to_owned(),
            TokenKind::DotDotEq => "..=".to_owned(),
            TokenKind::DotDotDot => "...".to_owned(),
            TokenKind::DotDot => "..".to_owned(),
            TokenKind::EqEq => "==".to_owned(),
            TokenKind::NotEq => "!=".to_owned(),
            TokenKind::Le => "<=".to_owned(),
            TokenKind::Ge => ">=".to_owned(),
            TokenKind::AndAnd => "&&".to_owned(),
            TokenKind::OrOr => "||".to_owned(),
            TokenKind::ShlEq => "<<=".to_owned(),
            TokenKind::ShrEq => ">>=".to_owned(),
            TokenKind::Shl => "<<".to_owned(),
            TokenKind::Shr => ">>".to_owned(),
            TokenKind::PlusEq => "+=".to_owned(),
            TokenKind::MinusEq => "-=".to_owned(),
            TokenKind::StarEq => "*=".to_owned(),
            TokenKind::SlashEq => "/=".to_owned(),
            TokenKind::PercentEq => "%=".to_owned(),
            TokenKind::AmpEq => "&=".to_owned(),
            TokenKind::PipeEq => "|=".to_owned(),
            TokenKind::CaretEq => "^=".to_owned(),
            TokenKind::Plus => "+".to_owned(),
            TokenKind::Minus => "-".to_owned(),
            TokenKind::Star => "*".to_owned(),
            TokenKind::Slash => "/".to_owned(),
            TokenKind::Percent => "%".to_owned(),
            TokenKind::Bang => "!".to_owned(),
            TokenKind::Amp => "&".to_owned(),
            TokenKind::Pipe => "|".to_owned(),
            TokenKind::Caret => "^".to_owned(),
            TokenKind::Eq => "=".to_owned(),
            TokenKind::Lt => "<".to_owned(),
            TokenKind::Gt => ">".to_owned(),
            TokenKind::Dot => ".".to_owned(),
            TokenKind::Comma => ",".to_owned(),
            TokenKind::Semi => ";".to_owned(),
            TokenKind::Colon => ":".to_owned(),
            TokenKind::At => "@".to_owned(),
            TokenKind::Pound => "#".to_owned(),
            TokenKind::Dollar => "$".to_owned(),
            TokenKind::Question => "?".to_owned(),
            TokenKind::Tilde => "~".to_owned(),
            TokenKind::Eof => "<eof>".to_owned(),
        }
    }
}

pub fn is_rust_keyword(s: &str) -> bool {
    matches!(
        s,
        "as" | "async"
            | "await"
            | "break"
            | "const"
            | "continue"
            | "crate"
            | "dyn"
            | "else"
            | "enum"
            | "extern"
            | "false"
            | "fn"
            | "for"
            | "gen"
            | "if"
            | "impl"
            | "in"
            | "let"
            | "loop"
            | "match"
            | "mod"
            | "move"
            | "mut"
            | "pub"
            | "ref"
            | "return"
            | "self"
            | "Self"
            | "static"
            | "struct"
            | "super"
            | "trait"
            | "true"
            | "type"
            | "union"
            | "unsafe"
            | "use"
            | "where"
            | "while"
    )
}

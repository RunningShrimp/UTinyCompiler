use super::*;

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    // Keywords
    Module,
    Import,
    Pub,
    Struct,
    Fn,
    Let,
    If,
    Else,
    While,
    Return,
    True,
    False,
    // Literals & identifiers
    Ident(String),
    IntLit(u128),
    FloatLit(f64),
    // Punctuation
    Semi,
    Comma,
    Colon,
    ColonColon,
    Dot,
    Arrow,
    LParen,
    RParen,
    LBrace,
    RBrace,
    // Operators
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    EqEq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    AndAnd,
    OrOr,
    Eq,
    Bang,
    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Range<usize>,
}

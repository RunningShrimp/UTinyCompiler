use super::*;

pub const MAX_MACRO_DEPTH: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delim {
    Paren,
    Bracket,
    Brace,
}

#[derive(Debug, Clone)]
pub enum TokenTree {
    Leaf(Token),
    Group {
        delim: Delim,
        open: Token,
        inner: Vec<TokenTree>,
        close: Token,
    },
}

impl TokenTree {
    pub fn span(&self) -> SourceSpan {
        match self {
            Self::Leaf(t) => t.span.clone(),
            Self::Group { open, close, .. } => SourceSpan {
                file: open.span.file.clone(),
                start: open.span.start,
                end: close.span.end.max(open.span.end),
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FragKind {
    Expr,
    Ident,
    Ty,
    Pat,
    Stmt,
    Block,
    Item,
    Literal,
    Tt,
    Meta,
    Path,
    Vis,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RepOp {
    Star,
    Plus,
    Opt,
}

#[derive(Debug, Clone)]
pub(super) enum PatItem {
    Literal(TokenKind),
    Group(Delim, Vec<PatItem>),
    MetaVar {
        name: String,
        frag: FragKind,
    },
    Repeat {
        items: Vec<PatItem>,
        sep: Option<TokenKind>,
        op: RepOp,
    },
}

#[derive(Debug, Clone)]
pub(super) enum TmplItem {
    Token(Token),
    Group {
        delim: Delim,
        open: Token,
        inner: Vec<TmplItem>,
        close: Token,
    },
    Var(String),
    Repeat {
        items: Vec<TmplItem>,
        sep: Option<Token>,
    },
}

#[derive(Debug, Clone)]
pub(super) struct MacroArm {
    pub(super) pattern: Vec<PatItem>,
    pub(super) template: Vec<TmplItem>,
}

#[derive(Debug, Clone)]
pub struct MacroDef {
    pub name: String,
    pub def_span: SourceSpan,
    pub(super) arms: Vec<MacroArm>,
}

#[derive(Debug, Clone)]
pub(super) enum Capture {
    Single(Vec<TokenTree>),
    Repeated(Vec<BTreeMap<String, Capture>>),
}

pub fn is_builtin_macro(name: &str) -> bool {
    matches!(
        name,
        "println"
            | "print"
            | "eprintln"
            | "eprint"
            | "format"
            | "vec"
            | "assert"
            | "assert_eq"
            | "assert_ne"
            | "panic"
            | "matches"
            | "unreachable"
            | "todo"
            | "unimplemented"
            | "dbg"
            | "write"
            | "writeln"
            | "cfg"
            | "stringify"
            | "concat"
    )
}

/// Expands all `macro_rules!` definitions and invocations in a token stream, returning flat tokens.
pub fn expand_macros(
    tokens: Vec<Token>,
    shared_macros: &mut BTreeMap<String, MacroDef>,
    bag: &mut DiagnosticBag,
) -> Vec<Token> {
    let eof = tokens.last().cloned().unwrap_or_else(|| Token {
        kind: TokenKind::Eof,
        span: SourceSpan {
            file: String::new(),
            start: 0,
            end: 0,
        },
        origin: None,
    });
    let body = if matches!(tokens.last().map(|t| &t.kind), Some(TokenKind::Eof)) {
        &tokens[..tokens.len() - 1]
    } else {
        &tokens[..]
    };
    let trees = tokens_to_trees(body);
    let expanded = expand_trees(&trees, shared_macros, 0, bag);
    let mut flat = Vec::new();
    flatten_trees(&expanded, &mut flat);
    flat.push(eof);
    flat
}

pub(super) fn tokens_to_trees(tokens: &[Token]) -> Vec<TokenTree> {
    let mut i = 0;
    parse_tree_seq(tokens, &mut i, None)
}

pub(super) fn parse_tree_seq(
    tokens: &[Token],
    i: &mut usize,
    stop: Option<Delim>,
) -> Vec<TokenTree> {
    let mut out = Vec::new();
    while *i < tokens.len() {
        let tok = &tokens[*i];
        match tok.kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => {
                let delim = match tok.kind {
                    TokenKind::LParen => Delim::Paren,
                    TokenKind::LBracket => Delim::Bracket,
                    TokenKind::LBrace => Delim::Brace,
                    _ => unreachable!(),
                };
                let open = tok.clone();
                *i += 1;
                let inner = parse_tree_seq(tokens, i, Some(delim));
                let close = if *i < tokens.len() && matches_close(&tokens[*i].kind, delim) {
                    let c = tokens[*i].clone();
                    *i += 1;
                    c
                } else {
                    // Synthesize dummy close token to preserve safety on malformed input;
                    // the parser will report E-RUST-SYNTAX if delimiters remain unbalanced.
                    Token {
                        kind: close_kind(delim),
                        span: open.span.clone(),
                        origin: open.origin.clone(),
                    }
                };
                out.push(TokenTree::Group {
                    delim,
                    open,
                    inner,
                    close,
                });
            }
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                if let Some(d) = stop {
                    if matches_close(&tok.kind, d) {
                        break;
                    }
                }
                out.push(TokenTree::Leaf(tok.clone()));
                *i += 1;
            }
            _ => {
                out.push(TokenTree::Leaf(tok.clone()));
                *i += 1;
            }
        }
    }
    out
}

pub(super) fn matches_close(kind: &TokenKind, delim: Delim) -> bool {
    matches!(
        (delim, kind),
        (Delim::Paren, TokenKind::RParen)
            | (Delim::Bracket, TokenKind::RBracket)
            | (Delim::Brace, TokenKind::RBrace)
    )
}

pub(super) fn close_kind(delim: Delim) -> TokenKind {
    match delim {
        Delim::Paren => TokenKind::RParen,
        Delim::Bracket => TokenKind::RBracket,
        Delim::Brace => TokenKind::RBrace,
    }
}

pub(super) fn flatten_trees(trees: &[TokenTree], out: &mut Vec<Token>) {
    for tt in trees {
        match tt {
            TokenTree::Leaf(t) => out.push(t.clone()),
            TokenTree::Group {
                open, inner, close, ..
            } => {
                out.push(open.clone());
                flatten_trees(inner, out);
                out.push(close.clone());
            }
        }
    }
}

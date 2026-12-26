//! Declarative `macro_rules!` expander with bounded recursion (<= 64) and source span provenance.

use super::lexer::{MacroOrigin, Token, TokenKind, is_rust_keyword};
use std::collections::BTreeMap;
use std::sync::Arc;
use utiny_base::diagnostic::{Diagnostic, RelatedSpan, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;

// --- expand_template_fn ---
fn expand_template(
    tmpl: &[TmplItem],
    env: &BTreeMap<String, Capture>,
    call_span: &SourceSpan,
    origin: &Arc<MacroOrigin>,
    out: &mut Vec<TokenTree>,
) {
    for item in tmpl {
        match item {
            TmplItem::Token(tok) => {
                let mut t = tok.clone();
                t.span = call_span.clone();
                t.origin = Some(Arc::clone(origin));
                out.push(TokenTree::Leaf(t));
            }
            TmplItem::Group {
                delim,
                open,
                inner,
                close,
            } => {
                let mut new_inner = Vec::new();
                expand_template(inner, env, call_span, origin, &mut new_inner);
                let mut o = open.clone();
                o.span = call_span.clone();
                o.origin = Some(Arc::clone(origin));
                let mut c = close.clone();
                c.span = call_span.clone();
                c.origin = Some(Arc::clone(origin));
                out.push(TokenTree::Group {
                    delim: *delim,
                    open: o,
                    inner: new_inner,
                    close: c,
                });
            }
            TmplItem::Var(name) => {
                if let Some(Capture::Single(captured)) = env.get(name) {
                    for tt in captured {
                        out.push(stamp_origin(tt, origin));
                    }
                }
            }
            TmplItem::Repeat { items, sep } => {
                let mut vars = Vec::new();
                collect_tmpl_vars(items, &mut vars);
                let count = vars
                    .iter()
                    .find_map(|v| match env.get(v) {
                        Some(Capture::Repeated(r)) => Some(r.len()),
                        _ => None,
                    })
                    .unwrap_or(0);
                for idx in 0..count {
                    if idx > 0 {
                        if let Some(sep_tok) = sep {
                            let mut st = sep_tok.clone();
                            st.span = call_span.clone();
                            st.origin = Some(Arc::clone(origin));
                            out.push(TokenTree::Leaf(st));
                        }
                    }
                    let mut iter_env = env.clone();
                    for v in &vars {
                        if let Some(Capture::Repeated(r)) = env.get(v) {
                            if let Some(frame) = r.get(idx) {
                                for (k, val) in frame {
                                    iter_env.insert(k.clone(), val.clone());
                                }
                            }
                        }
                    }
                    expand_template(items, &iter_env, call_span, origin, out);
                }
            }
        }
    }
}

fn collect_tmpl_vars(items: &[TmplItem], out: &mut Vec<String>) {
    for item in items {
        match item {
            TmplItem::Var(n) => out.push(n.clone()),
            TmplItem::Group { inner, .. } | TmplItem::Repeat { items: inner, .. } => {
                collect_tmpl_vars(inner, out);
            }
            TmplItem::Token(_) => {}
        }
    }
}

fn stamp_origin(tt: &TokenTree, origin: &Arc<MacroOrigin>) -> TokenTree {
    match tt {
        TokenTree::Leaf(t) => {
            let mut copy = t.clone();
            if copy.origin.is_none() {
                copy.origin = Some(Arc::clone(origin));
            }
            TokenTree::Leaf(copy)
        }
        TokenTree::Group {
            delim,
            open,
            inner,
            close,
        } => {
            let mut o = open.clone();
            if o.origin.is_none() {
                o.origin = Some(Arc::clone(origin));
            }
            let mut c = close.clone();
            if c.origin.is_none() {
                c.origin = Some(Arc::clone(origin));
            }
            TokenTree::Group {
                delim: *delim,
                open: o,
                inner: inner.iter().map(|ch| stamp_origin(ch, origin)).collect(),
                close: c,
            }
        }
    }
}

// --- expand_trees_fn ---
fn expand_trees(
    trees: &[TokenTree],
    macros: &mut BTreeMap<String, MacroDef>,
    depth: usize,
    bag: &mut DiagnosticBag,
) -> Vec<TokenTree> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < trees.len() {
        // Check `macro_rules ! name { ... }`
        if is_macro_rules_def(trees, i) {
            if let Some((def, next_i)) = parse_macro_rules_def(trees, i, bag) {
                macros.insert(def.name.clone(), def);
                i = next_i;
                continue;
            }
        }

        // Check `#[cfg(test)] macro_rules! ...` — skip definition inside `#[cfg(test)]`
        // (attributes preceding `macro_rules!` like `#[macro_export]` are simply skipped cleanly)
        if i + 2 < trees.len() {
            if let (
                TokenTree::Leaf(name_tok),
                TokenTree::Leaf(bang_tok),
                TokenTree::Group {
                    delim,
                    inner: arg_trees,
                    close,
                    ..
                },
            ) = (&trees[i], &trees[i + 1], &trees[i + 2])
            {
                if bang_tok.kind == TokenKind::Bang {
                    if let TokenKind::Ident(ref name) = name_tok.kind {
                        if let Some(mdef) = macros.get(name).cloned() {
                            let call_span = SourceSpan {
                                file: name_tok.span.file.clone(),
                                start: name_tok.span.start,
                                end: close.span.end.max(name_tok.span.end),
                            };
                            if depth >= MAX_MACRO_DEPTH {
                                let mut d = Diagnostic::user_source_with_span(
                                    "E-RUST-MACRO-DEPTH",
                                    "preprocess",
                                    format!(
                                        "recursion limit reached while expanding macro `{name}!` (max depth {MAX_MACRO_DEPTH})"
                                    ),
                                    call_span,
                                    "add a base case or reduce recursive macro expansion depth below 64",
                                );
                                d.related.push(
                                    RelatedSpan::new(
                                        mdef.def_span.file.clone(),
                                        mdef.def_span.start,
                                        mdef.def_span.end,
                                        format!("macro `{name}!` defined here"),
                                    )
                                    .with_kind("macro_expansion"),
                                );
                                bag.push_boxed(d);
                                i += 3;
                                continue;
                            }

                            if let Some(mut substituted) =
                                try_expand_macro_def(&mdef, arg_trees, &call_span)
                            {
                                let expanded_more =
                                    expand_trees(&substituted, macros, depth + 1, bag);
                                let item_like = looks_like_item_expansion(&expanded_more);
                                substituted = expanded_more;
                                out.extend(substituted);
                                i += 3;
                                // Consume trailing `;` for item-level `mac!(...);` invocations
                                if item_like
                                    && *delim != Delim::Brace
                                    && matches!(
                                        trees.get(i),
                                        Some(TokenTree::Leaf(Token {
                                            kind: TokenKind::Semi,
                                            ..
                                        }))
                                    )
                                {
                                    i += 1;
                                }
                                continue;
                            } else {
                                let mut d = Diagnostic::user_source_with_span(
                                    "E-RUST-MACRO-EXPAND",
                                    "preprocess",
                                    format!(
                                        "no rules expected the tokens passed to macro `{name}!`"
                                    ),
                                    call_span,
                                    "check the macro invocation arguments against its `macro_rules!` arms",
                                );
                                d.related.push(
                                    RelatedSpan::new(
                                        mdef.def_span.file.clone(),
                                        mdef.def_span.start,
                                        mdef.def_span.end,
                                        format!("in expansion of macro `{name}!` defined here"),
                                    )
                                    .with_kind("macro_expansion"),
                                );
                                bag.push_boxed(d);
                                i += 3;
                                continue;
                            }
                        } else if name == "stringify" {
                            let mut text = String::new();
                            let mut flat = Vec::new();
                            flatten_trees(arg_trees, &mut flat);
                            for (idx, t) in flat.iter().enumerate() {
                                if idx > 0 {
                                    text.push(' ');
                                }
                                text.push_str(&t.display_text());
                            }
                            out.push(TokenTree::Leaf(Token {
                                kind: TokenKind::StrLit(text),
                                span: SourceSpan {
                                    file: name_tok.span.file.clone(),
                                    start: name_tok.span.start,
                                    end: close.span.end,
                                },
                                origin: name_tok.origin.clone(),
                            }));
                            i += 3;
                            continue;
                        } else if name == "concat" {
                            let mut combined = String::new();
                            for tt in arg_trees {
                                if let TokenTree::Leaf(tok) = tt {
                                    match &tok.kind {
                                        TokenKind::StrLit(s) => combined.push_str(s),
                                        TokenKind::IntLit { raw, .. }
                                        | TokenKind::FloatLit { raw, .. } => combined.push_str(raw),
                                        TokenKind::CharLit(c) => combined.push(*c),
                                        TokenKind::Ident(s) if s == "true" || s == "false" => {
                                            combined.push_str(s);
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            out.push(TokenTree::Leaf(Token {
                                kind: TokenKind::StrLit(combined),
                                span: SourceSpan {
                                    file: name_tok.span.file.clone(),
                                    start: name_tok.span.start,
                                    end: close.span.end,
                                },
                                origin: name_tok.origin.clone(),
                            }));
                            i += 3;
                            continue;
                        }
                    }
                }
            }
        }

        // Recurse into groups so macros inside functions, `impl` blocks, and inline `mod`s expand!
        match &trees[i] {
            TokenTree::Group {
                delim,
                open,
                inner,
                close,
            } => {
                // Save macro table around blocks so inner `macro_rules!` don't leak unexpectedly,
                // except keep `macro_rules!` visible in subsequent items at the same level.
                let mut child_macros = macros.clone();
                let new_inner = expand_trees(inner, &mut child_macros, depth, bag);
                out.push(TokenTree::Group {
                    delim: *delim,
                    open: open.clone(),
                    inner: new_inner,
                    close: close.clone(),
                });
            }
            leaf => out.push(leaf.clone()),
        }
        i += 1;
    }
    out
}

fn looks_like_item_expansion(trees: &[TokenTree]) -> bool {
    let mut i = 0;
    // Skip leading outer attributes `#[...]`
    while i + 1 < trees.len() {
        if matches!(
            (&trees[i], &trees[i + 1]),
            (
                TokenTree::Leaf(Token {
                    kind: TokenKind::Pound,
                    ..
                }),
                TokenTree::Group {
                    delim: Delim::Bracket,
                    ..
                }
            )
        ) {
            i += 2;
        } else {
            break;
        }
    }
    let Some(TokenTree::Leaf(tok)) = trees.get(i) else {
        return false;
    };
    matches!(
        &tok.kind,
        TokenKind::Ident(s)
            if matches!(
                s.as_str(),
                "pub"
                    | "fn"
                    | "struct"
                    | "enum"
                    | "trait"
                    | "impl"
                    | "type"
                    | "const"
                    | "static"
                    | "mod"
                    | "use"
                    | "extern"
            )
    )
}

fn is_macro_rules_def(trees: &[TokenTree], i: usize) -> bool {
    if i + 3 >= trees.len() {
        return false;
    }
    matches!(
        (&trees[i], &trees[i + 1], &trees[i + 2], &trees[i + 3]),
        (
            TokenTree::Leaf(t0),
            TokenTree::Leaf(Token {
                kind: TokenKind::Bang,
                ..
            }),
            TokenTree::Leaf(Token {
                kind: TokenKind::Ident(_),
                ..
            }),
            TokenTree::Group { .. }
        ) if t0.is_kw("macro_rules")
    )
}

// --- match_fragment_fn ---
fn match_fragment(
    frag: FragKind,
    input: &[TokenTree],
    start: usize,
    follow: Option<&TokenKind>,
) -> Option<usize> {
    if start >= input.len() {
        return match frag {
            FragKind::Vis => Some(start),
            _ => None,
        };
    }
    match frag {
        FragKind::Tt => Some(start + 1),
        FragKind::Ident => match &input[start] {
            TokenTree::Leaf(Token {
                kind: TokenKind::Ident(_),
                ..
            }) => Some(start + 1),
            _ => None,
        },
        FragKind::Block => match &input[start] {
            TokenTree::Group {
                delim: Delim::Brace,
                ..
            } => Some(start + 1),
            _ => None,
        },
        FragKind::Literal => {
            let mut pos = start;
            if matches!(
                input.get(pos),
                Some(TokenTree::Leaf(Token {
                    kind: TokenKind::Minus,
                    ..
                }))
            ) {
                pos += 1;
            }
            match input.get(pos) {
                Some(TokenTree::Leaf(Token {
                    kind:
                        TokenKind::IntLit { .. }
                        | TokenKind::FloatLit { .. }
                        | TokenKind::StrLit(_)
                        | TokenKind::ByteStrLit(_)
                        | TokenKind::CharLit(_)
                        | TokenKind::ByteLit(_),
                    ..
                })) => Some(pos + 1),
                Some(TokenTree::Leaf(t)) if t.is_kw("true") || t.is_kw("false") => Some(pos + 1),
                _ => None,
            }
        }
        FragKind::Vis => {
            if let TokenTree::Leaf(t) = &input[start] {
                if t.is_kw("pub") {
                    if matches!(
                        input.get(start + 1),
                        Some(TokenTree::Group {
                            delim: Delim::Paren,
                            ..
                        })
                    ) {
                        return Some(start + 2);
                    }
                    return Some(start + 1);
                }
            }
            Some(start)
        }
        FragKind::Meta => {
            let mut pos = start;
            while pos < input.len() {
                if let Some(f) = follow {
                    if matches!(&input[pos], TokenTree::Leaf(t) if &t.kind == f) {
                        break;
                    }
                }
                pos += 1;
            }
            (pos > start).then_some(pos)
        }
        FragKind::Ty => scan_type_fragment(input, start, follow),
        FragKind::Path => scan_path_fragment(input, start),
        FragKind::Pat => scan_until_follow(
            input,
            start,
            follow,
            &[
                TokenKind::FatArrow,
                TokenKind::Comma,
                TokenKind::Semi,
                TokenKind::Eq,
            ],
        ),
        FragKind::Expr => scan_until_follow(
            input,
            start,
            follow,
            &[TokenKind::Comma, TokenKind::Semi, TokenKind::FatArrow],
        ),
        FragKind::Stmt => scan_stmt_fragment(input, start, follow),
        FragKind::Item => scan_item_fragment(input, start),
    }
}

fn scan_type_fragment(
    input: &[TokenTree],
    start: usize,
    follow: Option<&TokenKind>,
) -> Option<usize> {
    let mut pos = start;
    let mut angle_depth = 0_usize;
    while pos < input.len() {
        if angle_depth == 0 {
            if let Some(f) = follow {
                if matches!(&input[pos], TokenTree::Leaf(t) if &t.kind == f) {
                    break;
                }
            }
            if matches!(
                &input[pos],
                TokenTree::Leaf(Token {
                    kind: TokenKind::Comma | TokenKind::Semi | TokenKind::Eq | TokenKind::FatArrow,
                    ..
                })
            ) {
                break;
            }
        }
        if let TokenTree::Leaf(tok) = &input[pos] {
            match tok.kind {
                TokenKind::Lt => angle_depth += 1,
                TokenKind::Gt => angle_depth = angle_depth.saturating_sub(1),
                TokenKind::Shr => angle_depth = angle_depth.saturating_sub(2),
                _ => {}
            }
        }
        pos += 1;
    }
    (pos > start).then_some(pos)
}

fn scan_path_fragment(input: &[TokenTree], start: usize) -> Option<usize> {
    let mut pos = start;
    if matches!(
        input.get(pos),
        Some(TokenTree::Leaf(Token {
            kind: TokenKind::ColonColon,
            ..
        }))
    ) {
        pos += 1;
    }
    let mut matched = false;
    while pos < input.len() {
        if matches!(
            input.get(pos),
            Some(TokenTree::Leaf(Token {
                kind: TokenKind::Ident(_),
                ..
            }))
        ) {
            matched = true;
            pos += 1;
            if matches!(
                input.get(pos),
                Some(TokenTree::Leaf(Token {
                    kind: TokenKind::ColonColon,
                    ..
                }))
            ) {
                pos += 1;
                continue;
            }
        }
        break;
    }
    matched.then_some(pos)
}

fn scan_until_follow(
    input: &[TokenTree],
    start: usize,
    follow: Option<&TokenKind>,
    default_stops: &[TokenKind],
) -> Option<usize> {
    let mut pos = start;
    while pos < input.len() {
        if let TokenTree::Leaf(tok) = &input[pos] {
            if let Some(f) = follow {
                if &tok.kind == f {
                    break;
                }
            } else if default_stops.contains(&tok.kind) {
                break;
            }
        }
        pos += 1;
    }
    (pos > start).then_some(pos)
}

fn scan_stmt_fragment(
    input: &[TokenTree],
    start: usize,
    follow: Option<&TokenKind>,
) -> Option<usize> {
    let mut pos = start;
    while pos < input.len() {
        if let TokenTree::Leaf(tok) = &input[pos] {
            if let Some(f) = follow {
                if &tok.kind == f {
                    break;
                }
            }
            if tok.kind == TokenKind::Semi {
                break;
            }
        }
        pos += 1;
    }
    (pos > start).then_some(pos)
}

fn scan_item_fragment(input: &[TokenTree], start: usize) -> Option<usize> {
    let mut pos = start;
    while pos < input.len() {
        match &input[pos] {
            TokenTree::Group {
                delim: Delim::Brace,
                ..
            } => return Some(pos + 1),
            TokenTree::Leaf(Token {
                kind: TokenKind::Semi,
                ..
            }) => return Some(pos + 1),
            TokenTree::Leaf(tok) if pos > start && is_item_lead_kw(tok) => {
                // Only stop if we didn't just see visibility or attributes
                pos += 1;
            }
            _ => pos += 1,
        }
    }
    (pos > start).then_some(pos)
}

fn is_item_lead_kw(tok: &Token) -> bool {
    matches!(&tok.kind, TokenKind::Ident(s) if is_rust_keyword(s))
}

// --- max_macro_depth ---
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
enum FragKind {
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
enum RepOp {
    Star,
    Plus,
    Opt,
}

#[derive(Debug, Clone)]
enum PatItem {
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
enum TmplItem {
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
struct MacroArm {
    pattern: Vec<PatItem>,
    template: Vec<TmplItem>,
}

#[derive(Debug, Clone)]
pub struct MacroDef {
    pub name: String,
    pub def_span: SourceSpan,
    arms: Vec<MacroArm>,
}

#[derive(Debug, Clone)]
enum Capture {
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

fn tokens_to_trees(tokens: &[Token]) -> Vec<TokenTree> {
    let mut i = 0;
    parse_tree_seq(tokens, &mut i, None)
}

fn parse_tree_seq(tokens: &[Token], i: &mut usize, stop: Option<Delim>) -> Vec<TokenTree> {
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

fn matches_close(kind: &TokenKind, delim: Delim) -> bool {
    matches!(
        (delim, kind),
        (Delim::Paren, TokenKind::RParen)
            | (Delim::Bracket, TokenKind::RBracket)
            | (Delim::Brace, TokenKind::RBrace)
    )
}

fn close_kind(delim: Delim) -> TokenKind {
    match delim {
        Delim::Paren => TokenKind::RParen,
        Delim::Bracket => TokenKind::RBracket,
        Delim::Brace => TokenKind::RBrace,
    }
}

fn flatten_trees(trees: &[TokenTree], out: &mut Vec<Token>) {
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

// --- parse_macro_rules_def_fn ---
fn parse_macro_rules_def(
    trees: &[TokenTree],
    start: usize,
    bag: &mut DiagnosticBag,
) -> Option<(MacroDef, usize)> {
    let kw_span = trees[start].span();
    let TokenTree::Leaf(Token {
        kind: TokenKind::Ident(name),
        ..
    }) = &trees[start + 2]
    else {
        return None;
    };
    let TokenTree::Group {
        delim,
        inner,
        close,
        ..
    } = &trees[start + 3]
    else {
        return None;
    };
    let def_span = SourceSpan {
        file: kw_span.file.clone(),
        start: kw_span.start,
        end: close.span.end.max(kw_span.end),
    };

    let mut arms = Vec::new();
    let mut k = 0;
    while k < inner.len() {
        let TokenTree::Group {
            inner: pat_trees, ..
        } = &inner[k]
        else {
            bag.push_boxed(Diagnostic::user_source_with_span(
                "E-RUST-MACRO-EXPAND",
                "preprocess",
                format!("invalid rule matcher in `macro_rules! {name}`"),
                inner[k].span(),
                "each `macro_rules!` arm must start with a delimited matcher `( ... ) => { ... };`",
            ));
            break;
        };
        k += 1;
        if !matches!(
            inner.get(k),
            Some(TokenTree::Leaf(Token {
                kind: TokenKind::FatArrow,
                ..
            }))
        ) {
            bag.push_boxed(Diagnostic::user_source_with_span(
                "E-RUST-MACRO-EXPAND",
                "preprocess",
                format!("expected `=>` in `macro_rules! {name}` arm"),
                inner
                    .get(k)
                    .map_or_else(|| def_span.clone(), TokenTree::span),
                "separate macro matcher and expansion template with `=>`",
            ));
            break;
        }
        k += 1;
        let Some(TokenTree::Group {
            inner: tmpl_trees, ..
        }) = inner.get(k)
        else {
            bag.push_boxed(Diagnostic::user_source_with_span(
                "E-RUST-MACRO-EXPAND",
                "preprocess",
                format!("expected delimited expansion body in `macro_rules! {name}` arm"),
                def_span.clone(),
                "wrap the macro expansion template in `{ ... }`, `( ... )`, or `[ ... ]`",
            ));
            break;
        };
        k += 1;
        if matches!(
            inner.get(k),
            Some(TokenTree::Leaf(Token {
                kind: TokenKind::Semi,
                ..
            }))
        ) {
            k += 1;
        }
        let pattern = parse_pattern_items(pat_trees, bag);
        let template = parse_template_items(tmpl_trees);
        arms.push(MacroArm { pattern, template });
    }

    let mut next = start + 4;
    if *delim != Delim::Brace
        && matches!(
            trees.get(next),
            Some(TokenTree::Leaf(Token {
                kind: TokenKind::Semi,
                ..
            }))
        )
    {
        next += 1;
    }

    Some((
        MacroDef {
            name: name.clone(),
            def_span,
            arms,
        },
        next,
    ))
}

fn parse_pattern_items(trees: &[TokenTree], bag: &mut DiagnosticBag) -> Vec<PatItem> {
    let mut items = Vec::new();
    let mut i = 0;
    while i < trees.len() {
        match &trees[i] {
            TokenTree::Leaf(Token {
                kind: TokenKind::Dollar,
                span,
                ..
            }) => {
                // Repetition `$( ... ) sep? (* | + | ?)`
                if let Some(TokenTree::Group {
                    delim: Delim::Paren,
                    inner,
                    ..
                }) = trees.get(i + 1)
                {
                    let sub = parse_pattern_items(inner, bag);
                    i += 2;
                    let mut sep = None;
                    let op = if let Some(op_kind) = trees.get(i).and_then(as_rep_op) {
                        i += 1;
                        op_kind
                    } else if let Some(TokenTree::Leaf(sep_tok)) = trees.get(i) {
                        sep = Some(sep_tok.kind.clone());
                        i += 1;
                        if let Some(op_kind) = trees.get(i).and_then(as_rep_op) {
                            i += 1;
                            op_kind
                        } else {
                            bag.push_boxed(Diagnostic::user_source_with_span(
                                "E-RUST-MACRO-EXPAND",
                                "preprocess",
                                "expected repetition operator `*`, `+`, or `?` in `macro_rules!` pattern",
                                span.clone(),
                                "terminate `$(...)` repetition with `*`, `+`, or `?`",
                            ));
                            RepOp::Star
                        }
                    } else {
                        RepOp::Star
                    };
                    items.push(PatItem::Repeat {
                        items: sub,
                        sep,
                        op,
                    });
                    continue;
                }
                // Metavariable `$name:frag`
                if let (
                    Some(TokenTree::Leaf(Token {
                        kind: TokenKind::Ident(vname),
                        ..
                    })),
                    Some(TokenTree::Leaf(Token {
                        kind: TokenKind::Colon,
                        ..
                    })),
                    Some(TokenTree::Leaf(Token {
                        kind: TokenKind::Ident(frag_str),
                        span: fspan,
                        ..
                    })),
                ) = (trees.get(i + 1), trees.get(i + 2), trees.get(i + 3))
                {
                    let frag = match frag_str.as_str() {
                        "expr" => FragKind::Expr,
                        "ident" => FragKind::Ident,
                        "ty" => FragKind::Ty,
                        "pat" | "pat_param" => FragKind::Pat,
                        "stmt" => FragKind::Stmt,
                        "block" => FragKind::Block,
                        "item" => FragKind::Item,
                        "literal" => FragKind::Literal,
                        "tt" => FragKind::Tt,
                        "meta" => FragKind::Meta,
                        "path" => FragKind::Path,
                        "vis" => FragKind::Vis,
                        other => {
                            bag.push_boxed(Diagnostic::user_source_with_span(
                                "E-RUST-MACRO-EXPAND",
                                "preprocess",
                                format!("unknown macro fragment specifier `{other}`"),
                                fspan.clone(),
                                "use a standard fragment specifier: expr, ident, ty, pat, stmt, block, item, literal, tt, meta, path, or vis",
                            ));
                            FragKind::Tt
                        }
                    };
                    items.push(PatItem::MetaVar {
                        name: vname.clone(),
                        frag,
                    });
                    i += 4;
                    continue;
                }
                items.push(PatItem::Literal(TokenKind::Dollar));
                i += 1;
            }
            TokenTree::Group { delim, inner, .. } => {
                items.push(PatItem::Group(*delim, parse_pattern_items(inner, bag)));
                i += 1;
            }
            TokenTree::Leaf(tok) => {
                items.push(PatItem::Literal(tok.kind.clone()));
                i += 1;
            }
        }
    }
    items
}

fn as_rep_op(tt: &TokenTree) -> Option<RepOp> {
    let TokenTree::Leaf(tok) = tt else {
        return None;
    };
    match tok.kind {
        TokenKind::Star => Some(RepOp::Star),
        TokenKind::Plus => Some(RepOp::Plus),
        TokenKind::Question => Some(RepOp::Opt),
        _ => None,
    }
}

// --- parse_template_items_fn ---
fn parse_template_items(trees: &[TokenTree]) -> Vec<TmplItem> {
    let mut items = Vec::new();
    let mut i = 0;
    while i < trees.len() {
        match &trees[i] {
            TokenTree::Leaf(Token {
                kind: TokenKind::Dollar,
                ..
            }) => {
                if let Some(TokenTree::Group {
                    delim: Delim::Paren,
                    inner,
                    ..
                }) = trees.get(i + 1)
                {
                    let sub = parse_template_items(inner);
                    i += 2;
                    let mut sep = None;
                    if trees.get(i).and_then(as_rep_op).is_some() {
                        i += 1;
                    } else if let Some(TokenTree::Leaf(sep_tok)) = trees.get(i) {
                        sep = Some(sep_tok.clone());
                        i += 1;
                        if trees.get(i).and_then(as_rep_op).is_some() {
                            i += 1;
                        }
                    }
                    items.push(TmplItem::Repeat { items: sub, sep });
                    continue;
                }
                if let Some(TokenTree::Leaf(Token {
                    kind: TokenKind::Ident(vname),
                    ..
                })) = trees.get(i + 1)
                {
                    items.push(TmplItem::Var(vname.clone()));
                    i += 2;
                    continue;
                }
                if let TokenTree::Leaf(tok) = &trees[i] {
                    items.push(TmplItem::Token(tok.clone()));
                }
                i += 1;
            }
            TokenTree::Group {
                delim,
                open,
                inner,
                close,
            } => {
                items.push(TmplItem::Group {
                    delim: *delim,
                    open: open.clone(),
                    inner: parse_template_items(inner),
                    close: close.clone(),
                });
                i += 1;
            }
            TokenTree::Leaf(tok) => {
                items.push(TmplItem::Token(tok.clone()));
                i += 1;
            }
        }
    }
    items
}

fn try_expand_macro_def(
    def: &MacroDef,
    input: &[TokenTree],
    call_span: &SourceSpan,
) -> Option<Vec<TokenTree>> {
    for arm in &def.arms {
        let mut env = BTreeMap::new();
        if let Some(consumed) = match_pattern(&arm.pattern, input, 0, &mut env) {
            if consumed == input.len() {
                let origin = Arc::new(MacroOrigin {
                    macro_name: def.name.clone(),
                    call_span: call_span.clone(),
                    def_span: def.def_span.clone(),
                });
                let mut out = Vec::new();
                expand_template(&arm.template, &env, call_span, &origin, &mut out);
                return Some(out);
            }
        }
    }
    None
}

fn match_pattern(
    pat: &[PatItem],
    input: &[TokenTree],
    start: usize,
    env: &mut BTreeMap<String, Capture>,
) -> Option<usize> {
    match_pat_rec(pat, 0, input, start, env)
}

fn match_pat_rec(
    pat: &[PatItem],
    pi: usize,
    input: &[TokenTree],
    ii: usize,
    env: &mut BTreeMap<String, Capture>,
) -> Option<usize> {
    if pi >= pat.len() {
        return Some(ii);
    }
    match &pat[pi] {
        PatItem::Literal(expected) => {
            let TokenTree::Leaf(tok) = input.get(ii)? else {
                return None;
            };
            if &tok.kind == expected {
                match_pat_rec(pat, pi + 1, input, ii + 1, env)
            } else {
                None
            }
        }
        PatItem::Group(expected_delim, subpat) => {
            let TokenTree::Group { delim, inner, .. } = input.get(ii)? else {
                return None;
            };
            if delim != expected_delim {
                return None;
            }
            let mut sub_env = env.clone();
            let consumed = match_pattern(subpat, inner, 0, &mut sub_env)?;
            if consumed != inner.len() {
                return None;
            }
            *env = sub_env;
            match_pat_rec(pat, pi + 1, input, ii + 1, env)
        }
        PatItem::MetaVar { name, frag } => {
            let follow = next_literal_follow(pat, pi + 1);
            let end = match_fragment(*frag, input, ii, follow.as_ref())?;
            let mut next_env = env.clone();
            next_env.insert(name.clone(), Capture::Single(input[ii..end].to_vec()));
            if let Some(final_pos) = match_pat_rec(pat, pi + 1, input, end, &mut next_env) {
                *env = next_env;
                Some(final_pos)
            } else {
                None
            }
        }
        PatItem::Repeat { items, sep, op } => {
            let mut reps: Vec<BTreeMap<String, Capture>> = Vec::new();
            let mut cur = ii;
            let mut checkpoints: Vec<(usize, Vec<BTreeMap<String, Capture>>)> = Vec::new();
            if *op != RepOp::Plus {
                checkpoints.push((cur, reps.clone()));
            }
            let max_reps = match op {
                RepOp::Opt => 1,
                RepOp::Star | RepOp::Plus => 4096,
            };
            for rep_idx in 0..max_reps {
                let mut iter_pos = cur;
                if rep_idx > 0 {
                    if let Some(sep_kind) = sep {
                        if matches!(
                            input.get(iter_pos),
                            Some(TokenTree::Leaf(tok)) if &tok.kind == sep_kind
                        ) {
                            iter_pos += 1;
                        } else {
                            break;
                        }
                    }
                }
                let mut iter_env = BTreeMap::new();
                if let Some(next_pos) = match_pattern(items, input, iter_pos, &mut iter_env) {
                    if next_pos == iter_pos && rep_idx > 0 {
                        break;
                    }
                    cur = next_pos;
                    reps.push(iter_env);
                    checkpoints.push((cur, reps.clone()));
                } else {
                    break;
                }
            }

            // Try greedy (longest repetition match first), backtracking if trailing pattern fails
            for (cand_pos, cand_reps) in checkpoints.into_iter().rev() {
                if *op == RepOp::Plus && cand_reps.is_empty() {
                    continue;
                }
                let mut next_env = env.clone();
                let mut var_names = Vec::new();
                collect_pat_var_names(items, &mut var_names);
                for vn in var_names {
                    next_env.insert(vn, Capture::Repeated(cand_reps.clone()));
                }
                if let Some(final_pos) = match_pat_rec(pat, pi + 1, input, cand_pos, &mut next_env)
                {
                    *env = next_env;
                    return Some(final_pos);
                }
            }
            None
        }
    }
}

fn collect_pat_var_names(pat: &[PatItem], out: &mut Vec<String>) {
    for p in pat {
        match p {
            PatItem::MetaVar { name, .. } => out.push(name.clone()),
            PatItem::Group(_, inner) | PatItem::Repeat { items: inner, .. } => {
                collect_pat_var_names(inner, out);
            }
            PatItem::Literal(_) => {}
        }
    }
}

fn next_literal_follow(pat: &[PatItem], pi: usize) -> Option<TokenKind> {
    match pat.get(pi) {
        Some(PatItem::Literal(k)) => Some(k.clone()),
        Some(PatItem::Repeat {
            sep: Some(k),
            items,
            ..
        }) => {
            if let Some(PatItem::Literal(first)) = items.first() {
                Some(first.clone())
            } else {
                Some(k.clone())
            }
        }
        Some(PatItem::Repeat { items, .. }) => {
            if let Some(PatItem::Literal(first)) = items.first() {
                Some(first.clone())
            } else {
                None
            }
        }
        _ => None,
    }
}

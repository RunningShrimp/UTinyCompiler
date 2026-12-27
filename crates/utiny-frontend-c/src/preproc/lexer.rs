//! C11/C23/GNU11 PP-token lexer (Translation Phases 1–3).
//!
//! Tracks physical byte spans for diagnostics alongside true logical 1-based
//! line/column numbers across CRLF normalization and backslash-newline splicing.

use std::sync::Arc;

use utiny_base::diagnostic::SourceSpan;
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_frontend_kit::diag::syntax_error;

/// Maximum depth of macro expansion provenance links to prevent unbounded memory chains.
const MAX_PROVENANCE_DEPTH: usize = 8;

/// Preprocessing token classification per ISO C11 §6.4.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PpTokenKind {
    Ident,
    Number,
    StringLit,
    CharLit,
    Punct,
    HeaderName,
    Other,
}

/// Source location and macro-expansion provenance attached to every [`PpToken`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PpLocation {
    pub file: Arc<str>,
    pub line: usize,
    pub col: usize,
    pub byte_start: usize,
    pub byte_end: usize,
    pub expansion_from: Option<Box<PpLocation>>,
}

impl PpLocation {
    pub fn to_source_span(&self) -> SourceSpan {
        SourceSpan {
            file: self.file.as_ref().to_owned(),
            start: self.byte_start,
            end: self.byte_end,
        }
    }
}

/// Stamps macro callsite/definition provenance onto `loc` without creating unbounded chains.
pub fn set_expansion_from(loc: &mut PpLocation, origin: &PpLocation) {
    let mut depth = 0usize;
    let mut cur = origin.expansion_from.as_deref();
    while let Some(next) = cur {
        depth += 1;
        if depth >= MAX_PROVENANCE_DEPTH {
            let mut capped = origin.clone();
            capped.expansion_from = None;
            loc.expansion_from = Some(Box::new(capped));
            return;
        }
        cur = next.expansion_from.as_deref();
    }
    if loc.expansion_from.is_none() {
        loc.expansion_from = Some(Box::new(origin.clone()));
    } else {
        // Keep the innermost origin link while attaching the enclosing callsite.
        let mut outer = origin.clone();
        outer.expansion_from = None;
        let mut tail = loc.expansion_from.as_deref_mut();
        let mut walked = 0usize;
        while let Some(node) = tail {
            walked += 1;
            if walked >= MAX_PROVENANCE_DEPTH {
                return;
            }
            if node.expansion_from.is_none() {
                node.expansion_from = Some(Box::new(outer));
                return;
            }
            tail = node.expansion_from.as_deref_mut();
        }
    }
}

/// Single preprocessing token with Prosser hide-set state.
#[derive(Debug, Clone)]
pub struct PpToken {
    pub kind: PpTokenKind,
    pub text: String,
    pub loc: PpLocation,
    pub leading_space: bool,
    pub at_bol: bool,
    pub hide_set: Vec<Arc<str>>,
    pub placemarker: bool,
}

impl PpToken {
    pub fn is_ident(&self, s: &str) -> bool {
        self.kind == PpTokenKind::Ident && self.text == s
    }

    pub fn is_punct(&self, s: &str) -> bool {
        self.kind == PpTokenKind::Punct && self.text == s
    }

    pub fn has_hide(&self, name: &str) -> bool {
        self.hide_set.iter().any(|h| h.as_ref() == name)
    }

    pub fn add_hide(&mut self, name: Arc<str>) {
        if !self.has_hide(name.as_ref()) {
            self.hide_set.push(name);
        }
    }

    pub fn union_hide(&mut self, other: &[Arc<str>]) {
        for h in other {
            if !self.has_hide(h.as_ref()) {
                self.hide_set.push(Arc::clone(h));
            }
        }
    }

    pub fn new_placemarker(loc: PpLocation) -> Self {
        Self {
            kind: PpTokenKind::Other,
            text: String::new(),
            loc,
            leading_space: false,
            at_bol: false,
            hide_set: Vec::new(),
            placemarker: true,
        }
    }
}

/// Pre-lexed header cached by [`crate::preproc::CachedHeaderProvider`].
#[derive(Debug, Clone)]
pub struct LexedHeader {
    pub file: Arc<str>,
    pub tokens: Vec<PpToken>,
    pub has_pragma_once: bool,
    pub include_guard: Option<String>,
}

#[derive(Clone, Copy)]
struct LogicalChar {
    ch: char,
    line: usize,
    col: usize,
    byte_start: usize,
    byte_end: usize,
}

struct CharCursor<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    line: usize,
    col: usize,
    peeked: Option<LogicalChar>,
}

impl<'a> CharCursor<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
            line: 1,
            col: 1,
            peeked: None,
        }
    }

    fn read_raw(&mut self) -> Option<LogicalChar> {
        loop {
            if self.pos >= self.bytes.len() {
                return None;
            }
            // Skip physical backslash-newline splicing (Phase 2).
            if self.bytes[self.pos] == b'\\' {
                if self.pos + 1 < self.bytes.len() && self.bytes[self.pos + 1] == b'\n' {
                    self.pos += 2;
                    self.line += 1;
                    self.col = 1;
                    continue;
                }
                if self.pos + 2 < self.bytes.len()
                    && self.bytes[self.pos + 1] == b'\r'
                    && self.bytes[self.pos + 2] == b'\n'
                {
                    self.pos += 3;
                    self.line += 1;
                    self.col = 1;
                    continue;
                }
                if self.pos + 1 < self.bytes.len() && self.bytes[self.pos + 1] == b'\r' {
                    self.pos += 2;
                    self.line += 1;
                    self.col = 1;
                    continue;
                }
            }
            let start = self.pos;
            let line = self.line;
            let col = self.col;
            let b = self.bytes[self.pos];
            if b == b'\r' {
                if self.pos + 1 < self.bytes.len() && self.bytes[self.pos + 1] == b'\n' {
                    self.pos += 2;
                } else {
                    self.pos += 1;
                }
                self.line += 1;
                self.col = 1;
                return Some(LogicalChar {
                    ch: '\n',
                    line,
                    col,
                    byte_start: start,
                    byte_end: self.pos,
                });
            }
            let ch = if b < 0x80 {
                self.pos += 1;
                b as char
            } else {
                let s = &self.src[self.pos..];
                let c = s.chars().next()?;
                self.pos += c.len_utf8();
                c
            };
            if ch == '\n' {
                self.line += 1;
                self.col = 1;
            } else {
                self.col += 1;
            }
            return Some(LogicalChar {
                ch,
                line,
                col,
                byte_start: start,
                byte_end: self.pos,
            });
        }
    }

    fn peek(&mut self) -> Option<LogicalChar> {
        if self.peeked.is_none() {
            self.peeked = self.read_raw();
        }
        self.peeked
    }

    fn peek2(&mut self) -> Option<LogicalChar> {
        let saved_pos = self.pos;
        let saved_line = self.line;
        let saved_col = self.col;
        let first = self.peek()?;
        let second = self.read_raw();
        self.pos = saved_pos;
        self.line = saved_line;
        self.col = saved_col;
        self.peeked = Some(first);
        second
    }

    fn bump(&mut self) -> Option<LogicalChar> {
        if let Some(c) = self.peeked.take() {
            Some(c)
        } else {
            self.read_raw()
        }
    }
}

fn is_ident_start(c: char) -> bool {
    c == '_' || c == '$' || c.is_ascii_alphabetic() || (!c.is_ascii() && c.is_alphabetic())
}

fn is_ident_continue(c: char) -> bool {
    is_ident_start(c) || c.is_ascii_digit() || (!c.is_ascii() && c.is_numeric())
}

/// Runs Translation Phases 1–3 on `src`, producing a flat stream of [`PpToken`]s.
pub fn lex_pp_tokens(file: &Arc<str>, src: &str, diagnostics: &mut DiagnosticBag) -> Vec<PpToken> {
    let mut cur = CharCursor::new(src);
    let mut tokens = Vec::new();
    let mut leading_space = false;
    let mut at_bol = true;
    let mut in_include_header = false;
    let mut directive_head = false;

    while let Some(c) = cur.peek() {
        // Horizontal whitespace
        if matches!(c.ch, ' ' | '\t' | '\x0b' | '\x0c') {
            let _ = cur.bump();
            leading_space = true;
            continue;
        }
        // Newline resets BOL state
        if c.ch == '\n' {
            let _ = cur.bump();
            at_bol = true;
            leading_space = false;
            in_include_header = false;
            directive_head = false;
            continue;
        }
        // Comments collapse to a single space (Phase 3)
        if c.ch == '/' {
            if let Some(n) = cur.peek2() {
                if n.ch == '/' {
                    let _ = cur.bump();
                    let _ = cur.bump();
                    while let Some(k) = cur.peek() {
                        if k.ch == '\n' {
                            break;
                        }
                        let _ = cur.bump();
                    }
                    leading_space = true;
                    continue;
                }
                if n.ch == '*' {
                    let start_loc = SourceSpan {
                        file: file.as_ref().to_owned(),
                        start: c.byte_start,
                        end: n.byte_end,
                    };
                    let _ = cur.bump();
                    let _ = cur.bump();
                    let mut closed = false;
                    while let Some(k) = cur.bump() {
                        if k.ch == '*' && cur.peek().is_some_and(|x| x.ch == '/') {
                            let _ = cur.bump();
                            closed = true;
                            break;
                        }
                    }
                    if !closed {
                        diagnostics.push_boxed(syntax_error(
                            "E-C-PREPROC",
                            "unterminated block comment",
                            start_loc,
                            "close the `/* ... */` comment before end of file",
                        ));
                    }
                    leading_space = true;
                    continue;
                }
            }
        }

        // Angle-bracket header names immediately after `#include` / `#include_next`
        if in_include_header && c.ch == '<' {
            let start = cur.bump().expect("peeked '<'");
            let mut text = String::from("<");
            let mut end_byte = start.byte_end;
            let mut closed = false;
            while let Some(k) = cur.peek() {
                if k.ch == '\n' {
                    break;
                }
                let ch = cur.bump().expect("peeked");
                text.push(ch.ch);
                end_byte = ch.byte_end;
                if ch.ch == '>' {
                    closed = true;
                    break;
                }
            }
            if !closed {
                diagnostics.push_boxed(syntax_error(
                    "E-C-PREPROC",
                    "missing terminating `>` in #include header name",
                    SourceSpan {
                        file: file.as_ref().to_owned(),
                        start: start.byte_start,
                        end: end_byte,
                    },
                    "add the closing `>`",
                ));
            }
            tokens.push(PpToken {
                kind: PpTokenKind::HeaderName,
                text,
                loc: PpLocation {
                    file: Arc::clone(file),
                    line: start.line,
                    col: start.col,
                    byte_start: start.byte_start,
                    byte_end: end_byte,
                    expansion_from: None,
                },
                leading_space,
                at_bol,
                hide_set: Vec::new(),
                placemarker: false,
            });
            in_include_header = false;
            leading_space = false;
            at_bol = false;
            continue;
        }

        // String / char prefix (`u8`, `u`, `U`, `L`)
        if matches!(c.ch, 'u' | 'U' | 'L') {
            if let Some(n) = cur.peek2() {
                if n.ch == '"' || n.ch == '\'' {
                    let prefix_ch = cur.bump().expect("peeked");
                    let tok = lex_quoted(
                        &mut cur,
                        file,
                        &prefix_ch.ch.to_string(),
                        prefix_ch,
                        leading_space,
                        at_bol,
                        diagnostics,
                    );
                    tokens.push(tok);
                    leading_space = false;
                    at_bol = false;
                    in_include_header = false;
                    continue;
                }
                if c.ch == 'u' && n.ch == '8' {
                    let saved_pos = cur.pos;
                    let saved_line = cur.line;
                    let saved_col = cur.col;
                    let saved_peek = cur.peeked;
                    let p1 = cur.bump().expect("u");
                    let _p2 = cur.bump().expect("8");
                    if cur.peek().is_some_and(|q| q.ch == '"' || q.ch == '\'') {
                        let tok = lex_quoted(
                            &mut cur,
                            file,
                            "u8",
                            p1,
                            leading_space,
                            at_bol,
                            diagnostics,
                        );
                        tokens.push(tok);
                        leading_space = false;
                        at_bol = false;
                        in_include_header = false;
                        continue;
                    }
                    cur.pos = saved_pos;
                    cur.line = saved_line;
                    cur.col = saved_col;
                    cur.peeked = saved_peek;
                }
            }
        }

        // Plain string or char literal
        if c.ch == '"' || c.ch == '\'' {
            let tok = lex_quoted(&mut cur, file, "", c, leading_space, at_bol, diagnostics);
            tokens.push(tok);
            leading_space = false;
            at_bol = false;
            in_include_header = false;
            continue;
        }

        // Preprocessing number: digit or `.` followed by digit
        if c.ch.is_ascii_digit()
            || (c.ch == '.' && cur.peek2().is_some_and(|n| n.ch.is_ascii_digit()))
        {
            let start = cur.bump().expect("peeked");
            let mut text = String::new();
            text.push(start.ch);
            let mut end_byte = start.byte_end;
            let mut prev_ch = start.ch;
            while let Some(k) = cur.peek() {
                let take = if is_ident_continue(k.ch)
                    || k.ch == '.'
                    || ((k.ch == '+' || k.ch == '-') && matches!(prev_ch, 'e' | 'E' | 'p' | 'P'))
                {
                    true
                } else if k.ch == '\'' {
                    // C23 digit separator `'`: only consume when followed by ident/digit char.
                    cur.peek2().is_some_and(|n| is_ident_continue(n.ch))
                } else {
                    false
                };
                if !take {
                    break;
                }
                let ch = cur.bump().expect("peeked");
                text.push(ch.ch);
                end_byte = ch.byte_end;
                prev_ch = ch.ch;
            }
            tokens.push(PpToken {
                kind: PpTokenKind::Number,
                text,
                loc: PpLocation {
                    file: Arc::clone(file),
                    line: start.line,
                    col: start.col,
                    byte_start: start.byte_start,
                    byte_end: end_byte,
                    expansion_from: None,
                },
                leading_space,
                at_bol,
                hide_set: Vec::new(),
                placemarker: false,
            });
            leading_space = false;
            at_bol = false;
            in_include_header = false;
            continue;
        }

        // Identifier
        if is_ident_start(c.ch) {
            let start = cur.bump().expect("peeked");
            let mut text = String::new();
            text.push(start.ch);
            let mut end_byte = start.byte_end;
            while let Some(k) = cur.peek() {
                if !is_ident_continue(k.ch) {
                    break;
                }
                let ch = cur.bump().expect("peeked");
                text.push(ch.ch);
                end_byte = ch.byte_end;
            }
            if directive_head {
                if text == "include" || text == "include_next" {
                    in_include_header = true;
                }
                directive_head = false;
            }
            tokens.push(PpToken {
                kind: PpTokenKind::Ident,
                text,
                loc: PpLocation {
                    file: Arc::clone(file),
                    line: start.line,
                    col: start.col,
                    byte_start: start.byte_start,
                    byte_end: end_byte,
                    expansion_from: None,
                },
                leading_space,
                at_bol,
                hide_set: Vec::new(),
                placemarker: false,
            });
            leading_space = false;
            at_bol = false;
            continue;
        }

        // Punctuators (including multi-char C23 / GNU tokens & digraphs)
        let start = cur.bump().expect("peeked");
        let (text, end_byte) = lex_punct(&mut cur, start);
        let is_bol_hash = at_bol && (text == "#" || text == "%:");
        if is_bol_hash {
            directive_head = true;
        } else {
            directive_head = false;
            in_include_header = false;
        }
        let kind = if is_punct_char(start.ch) {
            PpTokenKind::Punct
        } else {
            PpTokenKind::Other
        };
        tokens.push(PpToken {
            kind,
            text,
            loc: PpLocation {
                file: Arc::clone(file),
                line: start.line,
                col: start.col,
                byte_start: start.byte_start,
                byte_end: end_byte,
                expansion_from: None,
            },
            leading_space,
            at_bol,
            hide_set: Vec::new(),
            placemarker: false,
        });
        leading_space = false;
        at_bol = false;
    }

    tokens
}

fn lex_quoted(
    cur: &mut CharCursor<'_>,
    file: &Arc<str>,
    prefix: &str,
    start: LogicalChar,
    leading_space: bool,
    at_bol: bool,
    diagnostics: &mut DiagnosticBag,
) -> PpToken {
    let quote_lc = cur.bump().expect("peeked quote");
    let quote = quote_lc.ch;
    let mut text = String::from(prefix);
    text.push(quote);
    let mut end_byte = quote_lc.byte_end;
    let mut closed = false;
    while let Some(k) = cur.peek() {
        if k.ch == '\n' {
            break;
        }
        let ch = cur.bump().expect("peeked");
        text.push(ch.ch);
        end_byte = ch.byte_end;
        if ch.ch == '\\' {
            if let Some(esc) = cur.peek() {
                if esc.ch != '\n' {
                    let e = cur.bump().expect("esc");
                    text.push(e.ch);
                    end_byte = e.byte_end;
                }
            }
            continue;
        }
        if ch.ch == quote {
            closed = true;
            break;
        }
    }
    if !closed {
        let kind_name = if quote == '"' { "string" } else { "character" };
        diagnostics.push_boxed(syntax_error(
            "E-C-PREPROC",
            format!("missing terminating `{quote}` in {kind_name} literal"),
            SourceSpan {
                file: file.as_ref().to_owned(),
                start: start.byte_start,
                end: end_byte,
            },
            format!("add the closing `{quote}`"),
        ));
    }
    PpToken {
        kind: if quote == '"' {
            PpTokenKind::StringLit
        } else {
            PpTokenKind::CharLit
        },
        text,
        loc: PpLocation {
            file: Arc::clone(file),
            line: start.line,
            col: start.col,
            byte_start: start.byte_start,
            byte_end: end_byte,
            expansion_from: None,
        },
        leading_space,
        at_bol,
        hide_set: Vec::new(),
        placemarker: false,
    }
}

fn is_punct_char(c: char) -> bool {
    matches!(
        c,
        '[' | ']'
            | '('
            | ')'
            | '{'
            | '}'
            | '.'
            | '-'
            | '+'
            | '&'
            | '*'
            | '~'
            | '!'
            | '/'
            | '%'
            | '<'
            | '>'
            | '^'
            | '|'
            | '?'
            | ':'
            | ';'
            | '='
            | ','
            | '#'
    )
}

fn lex_punct(cur: &mut CharCursor<'_>, start: LogicalChar) -> (String, usize) {
    let mut s = String::new();
    s.push(start.ch);
    let mut end_byte = start.byte_end;
    let next = cur.peek().map(|c| c.ch);
    let next2 = cur.peek2().map(|c| c.ch);

    let take1 = |cur: &mut CharCursor<'_>, s: &mut String, end: &mut usize| {
        if let Some(c) = cur.bump() {
            s.push(c.ch);
            *end = c.byte_end;
        }
    };

    match (start.ch, next, next2) {
        ('.', Some('.'), Some('.')) | ('<', Some('<'), Some('=')) | ('>', Some('>'), Some('=')) => {
            take1(cur, &mut s, &mut end_byte);
            take1(cur, &mut s, &mut end_byte);
        }
        ('#', Some('#'), _)
        | ('+', Some('+'), _)
        | ('+', Some('='), _)
        | ('-', Some('-'), _)
        | ('-', Some('='), _)
        | ('-', Some('>'), _)
        | ('*', Some('='), _)
        | ('/', Some('='), _)
        | ('%', Some('='), _)
        | ('&', Some('&'), _)
        | ('&', Some('='), _)
        | ('|', Some('|'), _)
        | ('|', Some('='), _)
        | ('^', Some('='), _)
        | ('=', Some('='), _)
        | ('!', Some('='), _)
        | ('<', Some('<'), _)
        | ('<', Some('='), _)
        | ('>', Some('>'), _)
        | ('>', Some('='), _)
        | (':', Some(':'), _) => {
            take1(cur, &mut s, &mut end_byte);
        }
        // Digraphs (ISO C11 §6.4.6p3)
        ('<', Some(':'), _) => {
            let _ = cur.bump();
            return ("[".to_owned(), cur.pos);
        }
        (':', Some('>'), _) => {
            let _ = cur.bump();
            return ("]".to_owned(), cur.pos);
        }
        ('<', Some('%'), _) => {
            let _ = cur.bump();
            return ("{".to_owned(), cur.pos);
        }
        ('%', Some('>'), _) => {
            let _ = cur.bump();
            return ("}".to_owned(), cur.pos);
        }
        ('%', Some(':'), _) => {
            let c1 = cur.bump().expect(":");
            end_byte = c1.byte_end;
            if cur.peek().is_some_and(|c| c.ch == '%') && cur.peek2().is_some_and(|c| c.ch == ':') {
                let _ = cur.bump();
                let c3 = cur.bump().expect(":");
                return ("##".to_owned(), c3.byte_end);
            }
            return ("#".to_owned(), end_byte);
        }
        _ => {}
    }

    (s, end_byte)
}

/// Scans a pre-lexed token stream for `#pragma once` or a classic `#ifndef G / #define G ... #endif` guard.
pub fn detect_header_guards(tokens: &[PpToken]) -> (bool, Option<String>) {
    let mut has_pragma_once = false;
    let mut i = 0usize;
    while i < tokens.len() {
        if tokens[i].at_bol
            && tokens[i].is_punct("#")
            && i + 2 < tokens.len()
            && !tokens[i + 1].at_bol
            && tokens[i + 1].is_ident("pragma")
            && !tokens[i + 2].at_bol
            && tokens[i + 2].is_ident("once")
        {
            has_pragma_once = true;
        }
        i += 1;
    }

    // Classic guard: first tokens `#ifndef GUARD` (BOL), immediately followed on next line by `#define GUARD`,
    // and matching `#endif` is the last directive with depth never hitting 0 in between.
    let mut guard: Option<String> = None;
    if tokens.len() >= 4
        && tokens[0].at_bol
        && tokens[0].is_punct("#")
        && !tokens[1].at_bol
        && tokens[1].is_ident("ifndef")
        && !tokens[2].at_bol
        && tokens[2].kind == PpTokenKind::Ident
    {
        let gname = tokens[2].text.clone();
        // Ensure nothing else is on the #ifndef line.
        if tokens[3].at_bol
            && tokens[3].is_punct("#")
            && tokens
                .get(4)
                .is_some_and(|t| !t.at_bol && t.is_ident("define"))
            && tokens
                .get(5)
                .is_some_and(|t| !t.at_bol && t.is_ident(&gname))
        {
            // Verify `#define GUARD` is an object-like macro (no `(` immediately attached without space).
            let attached_paren = tokens
                .get(6)
                .is_some_and(|t| !t.at_bol && !t.leading_space && t.is_punct("("));
            if !attached_paren {
                let mut depth = 1i32;
                let mut pos = 3usize;
                let mut closing_idx = None;
                while pos < tokens.len() {
                    if tokens[pos].at_bol && tokens[pos].is_punct("#") {
                        if let Some(kw) = tokens.get(pos + 1).filter(|t| !t.at_bol) {
                            match kw.text.as_str() {
                                "if" | "ifdef" | "ifndef" => depth += 1,
                                "else" | "elif" | "elifdef" | "elifndef" if depth == 1 => {
                                    depth = -1;
                                    break;
                                }
                                "endif" => {
                                    depth -= 1;
                                    if depth == 0 {
                                        closing_idx = Some(pos + 1);
                                        break;
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    pos += 1;
                }
                if depth == 0 {
                    if let Some(end_kw) = closing_idx {
                        let only_trailing_same_line = tokens
                            .get(end_kw + 1..)
                            .is_none_or(|rest| rest.iter().all(|t| !t.at_bol));
                        if only_trailing_same_line {
                            guard = Some(gname);
                        }
                    }
                }
            }
        }
    }

    (has_pragma_once, guard)
}

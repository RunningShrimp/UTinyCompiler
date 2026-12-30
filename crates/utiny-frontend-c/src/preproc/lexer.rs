//! C11/C23/GNU11 PP-token lexer (Translation Phases 1–3).
//!
//! Tracks physical byte spans for diagnostics alongside true logical 1-based
//! line/column numbers across CRLF normalization and backslash-newline splicing.

use std::collections::HashSet;
use std::sync::{Arc, OnceLock};

use utiny_base::diagnostic::{Diagnostic, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::hash::FxBuildHasher;
use utiny_frontend_kit::diag::syntax_error;

/// Lookup-only preprocessing token text interner (`HashSet<Arc<str>>`, never iterated).
///
/// Pre-seeded common C punctuators, keywords, and directives are served from a
/// process-global `OnceLock` table with zero heap allocation and deterministic
/// `Arc::ptr_eq` sharing across lex calls.
#[derive(Debug, Default)]
pub struct PpStrInterner {
    local: HashSet<Arc<str>, FxBuildHasher>,
}

struct CommonPpStrs {
    empty: Arc<str>,
    zero: Arc<str>,
    one: Arc<str>,
    two: Arc<str>,
    four: Arc<str>,
    eight: Arc<str>,
    // Direct ASCII lookup for single-byte punctuators and digits (zero hashing).
    ascii: [Option<Arc<str>>; 128],
    // Lookup-only set for common multi-byte punctuators, keywords, and directives.
    words: HashSet<Arc<str>, FxBuildHasher>,
}

fn common_strs() -> &'static CommonPpStrs {
    static TABLE: OnceLock<CommonPpStrs> = OnceLock::new();
    TABLE.get_or_init(|| {
        const EMPTY: Option<Arc<str>> = None;
        let mut ascii = [EMPTY; 128];
        for ch in *b"[](){}.-+&*~!/%<>^|?:;=,#0123456789" {
            let s = std::str::from_utf8(std::slice::from_ref(&ch)).expect("ascii");
            ascii[ch as usize] = Some(Arc::from(s));
        }
        let mut words = HashSet::with_hasher(FxBuildHasher);
        for w in [
            "...",
            "<<=",
            ">>=",
            "##",
            "++",
            "+=",
            "--",
            "-=",
            "->",
            "*=",
            "/=",
            "%=",
            "&&",
            "&=",
            "||",
            "|=",
            "^=",
            "==",
            "!=",
            "<<",
            "<=",
            ">>",
            ">=",
            "::",
            "auto",
            "break",
            "case",
            "char",
            "const",
            "continue",
            "default",
            "do",
            "double",
            "else",
            "enum",
            "extern",
            "float",
            "for",
            "goto",
            "if",
            "inline",
            "int",
            "long",
            "register",
            "restrict",
            "return",
            "short",
            "signed",
            "sizeof",
            "static",
            "struct",
            "switch",
            "typedef",
            "union",
            "unsigned",
            "void",
            "volatile",
            "while",
            "_Alignas",
            "_Alignof",
            "_Atomic",
            "_Bool",
            "_Complex",
            "_Generic",
            "_Imaginary",
            "_Noreturn",
            "_Static_assert",
            "_Thread_local",
            "_BitInt",
            "bool",
            "true",
            "false",
            "nullptr",
            "constexpr",
            "alignas",
            "alignof",
            "static_assert",
            "thread_local",
            "typeof",
            "typeof_unqual",
            "asm",
            "__asm",
            "__asm__",
            "__const",
            "__const__",
            "__inline",
            "__inline__",
            "__restrict",
            "__restrict__",
            "__signed",
            "__signed__",
            "__volatile",
            "__volatile__",
            "__typeof",
            "__typeof__",
            "__typeof_unqual__",
            "__attribute",
            "__attribute__",
            "__extension__",
            "__auto_type",
            "__int128",
            "__int128__",
            "__alignof",
            "__alignof__",
            "__thread",
            "__builtin_expect",
            "__builtin_types_compatible_p",
            "__builtin_constant_p",
            "__builtin_offsetof",
            "__builtin_va_list",
            "__builtin_va_arg",
            "__builtin_choose_expr",
            "__builtin_unreachable",
            "__VA_ARGS__",
            "__VA_OPT__",
            "defined",
            "_Pragma",
            "include",
            "include_next",
            "define",
            "undef",
            "ifdef",
            "ifndef",
            "elif",
            "elifdef",
            "elifndef",
            "endif",
            "pragma",
            "once",
            "line",
            "error",
            "warning",
            "NULL",
            "u8",
            "u16",
            "u32",
            "u64",
            "s8",
            "s16",
            "s32",
            "s64",
            "size_t",
            "ssize_t",
            "ptrdiff_t",
            "uintptr_t",
            "intptr_t",
            "uint8_t",
            "uint16_t",
            "uint32_t",
            "uint64_t",
            "int8_t",
            "int16_t",
            "int32_t",
            "int64_t",
        ] {
            words.insert(Arc::from(w));
        }
        let empty = Arc::from("");
        let zero = Arc::clone(ascii[b'0' as usize].as_ref().expect("0"));
        let one = Arc::clone(ascii[b'1' as usize].as_ref().expect("1"));
        let two = Arc::clone(ascii[b'2' as usize].as_ref().expect("2"));
        let four = Arc::clone(ascii[b'4' as usize].as_ref().expect("4"));
        let eight = Arc::clone(ascii[b'8' as usize].as_ref().expect("8"));
        CommonPpStrs {
            empty,
            zero,
            one,
            two,
            four,
            eight,
            ascii,
            words,
        }
    })
}

pub(crate) fn intern_common(s: &str) -> Option<Arc<str>> {
    let table = common_strs();
    match s.len() {
        0 => Some(Arc::clone(&table.empty)),
        1 => {
            let b = s.as_bytes()[0];
            if b < 128 {
                table.ascii[b as usize].as_ref().map(Arc::clone)
            } else {
                None
            }
        }
        _ => table.words.get(s).map(Arc::clone),
    }
}

pub(crate) fn intern_static_or_alloc(s: &str) -> Arc<str> {
    intern_common(s).unwrap_or_else(|| Arc::from(s))
}

pub(crate) fn intern_small_num(val: u64) -> Arc<str> {
    let t = common_strs();
    match val {
        0 => Arc::clone(&t.zero),
        1 => Arc::clone(&t.one),
        2 => Arc::clone(&t.two),
        4 => Arc::clone(&t.four),
        8 => Arc::clone(&t.eight),
        _ => Arc::from(val.to_string()),
    }
}

impl PpStrInterner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn intern(&mut self, s: &str) -> Arc<str> {
        if let Some(common) = intern_common(s) {
            return common;
        }
        if let Some(hit) = self.local.get(s) {
            return Arc::clone(hit);
        }
        let arc: Arc<str> = Arc::from(s);
        self.local.insert(Arc::clone(&arc));
        arc
    }
}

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
    pub line: u32,
    pub col: u32,
    pub byte_start: u32,
    pub byte_end: u32,
    pub expansion_from: Option<Arc<PpLocation>>,
}

#[inline]
pub(super) fn sat_u32(v: usize) -> u32 {
    u32::try_from(v).unwrap_or(u32::MAX)
}

impl PpLocation {
    pub fn to_source_span(&self) -> SourceSpan {
        SourceSpan {
            file: self.file.as_ref().to_owned(),
            start: self.byte_start as usize,
            end: self.byte_end as usize,
        }
    }
}

const PROV_CACHE_CAP: usize = 16;

#[inline]
pub(super) fn provenance_depth_capped(origin: &PpLocation) -> bool {
    let mut depth = 0usize;
    let mut cur = origin.expansion_from.as_deref();
    while let Some(next) = cur {
        depth += 1;
        if depth >= MAX_PROVENANCE_DEPTH {
            return true;
        }
        cur = next.expansion_from.as_deref();
    }
    false
}

#[inline]
fn chain_len_capped(head: &PpLocation) -> bool {
    let mut walked = 1usize;
    let mut cur = head.expansion_from.as_deref();
    while let Some(next) = cur {
        if walked >= MAX_PROVENANCE_DEPTH {
            return true;
        }
        walked += 1;
        cur = next.expansion_from.as_deref();
    }
    walked >= MAX_PROVENANCE_DEPTH
}

#[inline]
fn strip_expansion_from(origin: &PpLocation) -> Arc<PpLocation> {
    Arc::new(PpLocation {
        file: Arc::clone(&origin.file),
        line: origin.line,
        col: origin.col,
        byte_start: origin.byte_start,
        byte_end: origin.byte_end,
        expansion_from: None,
    })
}

fn clone_spine_append(head: &PpLocation, outer: &Arc<PpLocation>) -> Arc<PpLocation> {
    // Callers guarantee `head` has strictly fewer than MAX_PROVENANCE_DEPTH nodes.
    let mut nodes: [&PpLocation; MAX_PROVENANCE_DEPTH] = [head; MAX_PROVENANCE_DEPTH];
    let mut len = 1usize;
    let mut cur = head.expansion_from.as_deref();
    while let Some(next) = cur {
        if len >= MAX_PROVENANCE_DEPTH {
            break;
        }
        nodes[len] = next;
        len += 1;
        cur = next.expansion_from.as_deref();
    }
    let mut acc = Arc::clone(outer);
    for node in nodes[..len].iter().rev() {
        acc = Arc::new(PpLocation {
            file: Arc::clone(&node.file),
            line: node.line,
            col: node.col,
            byte_start: node.byte_start,
            byte_end: node.byte_end,
            expansion_from: Some(acc),
        });
    }
    acc
}

/// Zero-allocation fast path when attaching a pre-wrapped `Arc<PpLocation>` provenance node.
pub(super) fn set_expansion_from_arc(loc: &mut PpLocation, origin: &Arc<PpLocation>) {
    if loc.expansion_from.is_none() && !provenance_depth_capped(origin.as_ref()) {
        loc.expansion_from = Some(Arc::clone(origin));
        return;
    }
    set_expansion_from(loc, origin.as_ref());
}

/// Cached variant of [`set_expansion_from_arc`] sharing `outer_arc` and identical
/// immutable provenance spines across all tokens expanded from one macro invocation.
pub(super) fn set_expansion_from_cached(
    loc: &mut PpLocation,
    origin: &Arc<PpLocation>,
    origin_capped: bool,
    outer_arc: &mut Option<Arc<PpLocation>>,
    chain_cache: &mut Vec<(Arc<PpLocation>, Arc<PpLocation>)>,
) {
    if origin_capped {
        let outer = outer_arc.get_or_insert_with(|| strip_expansion_from(origin.as_ref()));
        loc.expansion_from = Some(Arc::clone(outer));
        return;
    }
    let Some(ref head) = loc.expansion_from else {
        loc.expansion_from = Some(Arc::clone(origin));
        return;
    };
    if let Some((_, cached)) = chain_cache.iter().find(|(k, _)| Arc::ptr_eq(k, head)) {
        if !Arc::ptr_eq(head, cached) {
            loc.expansion_from = Some(Arc::clone(cached));
        }
        return;
    }
    if chain_len_capped(head.as_ref()) {
        if chain_cache.len() < PROV_CACHE_CAP {
            chain_cache.push((Arc::clone(head), Arc::clone(head)));
        }
        return;
    }
    let outer = outer_arc.get_or_insert_with(|| strip_expansion_from(origin.as_ref()));
    let updated = clone_spine_append(head.as_ref(), outer);
    if chain_cache.len() < PROV_CACHE_CAP {
        chain_cache.push((Arc::clone(head), Arc::clone(&updated)));
    }
    loc.expansion_from = Some(updated);
}

/// Stamps macro callsite/definition provenance onto `loc` without creating unbounded chains.
pub fn set_expansion_from(loc: &mut PpLocation, origin: &PpLocation) {
    if provenance_depth_capped(origin) {
        loc.expansion_from = Some(strip_expansion_from(origin));
        return;
    }
    let Some(head) = loc.expansion_from.as_mut() else {
        loc.expansion_from = Some(Arc::new(origin.clone()));
        return;
    };
    // Check chain depth before allocating `outer_arc` or cloning spine nodes via `Arc::make_mut`.
    if chain_len_capped(head.as_ref()) {
        return;
    }
    let outer_arc = strip_expansion_from(origin);
    let mut tail = Some(Arc::make_mut(head));
    let mut walked = 0usize;
    while let Some(node) = tail {
        walked += 1;
        if walked >= MAX_PROVENANCE_DEPTH {
            return;
        }
        if node.expansion_from.is_none() {
            node.expansion_from = Some(outer_arc);
            return;
        }
        tail = node.expansion_from.as_mut().map(Arc::make_mut);
    }
}

/// Single preprocessing token with copy-on-write Prosser hide-set state.
#[derive(Debug, Clone)]
pub struct PpToken {
    pub kind: PpTokenKind,
    pub text: Arc<str>,
    pub loc: PpLocation,
    pub leading_space: bool,
    pub at_bol: bool,
    pub hide_set: Option<Arc<Vec<Arc<str>>>>,
    pub placemarker: bool,
}

impl PpToken {
    pub fn is_ident(&self, s: &str) -> bool {
        self.kind == PpTokenKind::Ident && self.text.as_ref() == s
    }

    pub fn is_punct(&self, s: &str) -> bool {
        self.kind == PpTokenKind::Punct && self.text.as_ref() == s
    }

    pub fn hide_slice(&self) -> &[Arc<str>] {
        self.hide_set.as_deref().map_or(&[], Vec::as_slice)
    }

    pub fn has_hide(&self, name: &str) -> bool {
        self.hide_set
            .as_deref()
            .is_some_and(|hs| hs.iter().any(|h| h.as_ref() == name))
    }

    pub fn add_hide(&mut self, name: Arc<str>) {
        if self.has_hide(name.as_ref()) {
            return;
        }
        let hs = self
            .hide_set
            .get_or_insert_with(|| Arc::new(Vec::with_capacity(1)));
        Arc::make_mut(hs).push(name);
    }

    pub fn union_hide(&mut self, other: &[Arc<str>]) {
        if other.is_empty() {
            return;
        }
        if let Some(existing) = self.hide_set.as_ref() {
            if other
                .iter()
                .all(|h| existing.iter().any(|e| e.as_ref() == h.as_ref()))
            {
                return;
            }
        }
        let hs = self
            .hide_set
            .get_or_insert_with(|| Arc::new(Vec::with_capacity(other.len())));
        let vec = Arc::make_mut(hs);
        for h in other {
            if !vec.iter().any(|e| e.as_ref() == h.as_ref()) {
                vec.push(Arc::clone(h));
            }
        }
    }

    pub(crate) fn union_hide_arc(&mut self, other: &Arc<Vec<Arc<str>>>) {
        if other.is_empty() {
            return;
        }
        match self.hide_set.as_ref() {
            None => {
                self.hide_set = Some(Arc::clone(other));
            }
            Some(existing) if Arc::ptr_eq(existing, other) => {}
            Some(_) => self.union_hide(other.as_slice()),
        }
    }

    pub fn new_placemarker(loc: PpLocation) -> Self {
        Self {
            kind: PpTokenKind::Other,
            text: Arc::clone(&common_strs().empty),
            loc,
            leading_space: false,
            at_bol: false,
            hide_set: None,
            placemarker: true,
        }
    }
}

/// Pre-lexed header cached by [`crate::preproc::CachedHeaderProvider`].
#[derive(Debug, Clone)]
pub struct LexedHeader {
    pub file: Arc<str>,
    pub tokens: Vec<PpToken>,
    pub diagnostics: Vec<Diagnostic>,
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
    let mut interner = PpStrInterner::new();
    let mut cur = CharCursor::new(src);
    let mut tokens = Vec::new();
    let mut scratch = String::new();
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
            let mut end_byte = start.byte_end;
            let mut prev_end = start.byte_end;
            let mut spliced = false;
            let mut closed = false;
            scratch.clear();
            scratch.push('<');
            while let Some(k) = cur.peek() {
                if k.ch == '\n' {
                    break;
                }
                let ch = cur.bump().expect("peeked");
                if ch.byte_start != prev_end {
                    spliced = true;
                }
                prev_end = ch.byte_end;
                scratch.push(ch.ch);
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
            let slice = if spliced {
                scratch.as_str()
            } else {
                &src[start.byte_start..end_byte]
            };
            tokens.push(PpToken {
                kind: PpTokenKind::HeaderName,
                text: interner.intern(slice),
                loc: PpLocation {
                    file: Arc::clone(file),
                    line: sat_u32(start.line),
                    col: sat_u32(start.col),
                    byte_start: sat_u32(start.byte_start),
                    byte_end: sat_u32(end_byte),
                    expansion_from: None,
                },
                leading_space,
                at_bol,
                hide_set: None,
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
                    let pfx = match prefix_ch.ch {
                        'u' => "u",
                        'U' => "U",
                        _ => "L",
                    };
                    let tok = lex_quoted(
                        &mut cur,
                        src,
                        &mut interner,
                        &mut scratch,
                        file,
                        pfx,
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
                            src,
                            &mut interner,
                            &mut scratch,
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
            let tok = lex_quoted(
                &mut cur,
                src,
                &mut interner,
                &mut scratch,
                file,
                "",
                c,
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

        // Preprocessing number: digit or `.` followed by digit
        if c.ch.is_ascii_digit()
            || (c.ch == '.' && cur.peek2().is_some_and(|n| n.ch.is_ascii_digit()))
        {
            let start = cur.bump().expect("peeked");
            let mut end_byte = start.byte_end;
            let mut prev_end = start.byte_end;
            let mut spliced = false;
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
                if ch.byte_start != prev_end {
                    if !spliced {
                        scratch.clear();
                        scratch.push_str(&src[start.byte_start..prev_end]);
                        spliced = true;
                    }
                    scratch.push(ch.ch);
                } else if spliced {
                    scratch.push(ch.ch);
                }
                prev_end = ch.byte_end;
                end_byte = ch.byte_end;
                prev_ch = ch.ch;
            }
            let slice = if spliced {
                scratch.as_str()
            } else {
                &src[start.byte_start..end_byte]
            };
            tokens.push(PpToken {
                kind: PpTokenKind::Number,
                text: interner.intern(slice),
                loc: PpLocation {
                    file: Arc::clone(file),
                    line: sat_u32(start.line),
                    col: sat_u32(start.col),
                    byte_start: sat_u32(start.byte_start),
                    byte_end: sat_u32(end_byte),
                    expansion_from: None,
                },
                leading_space,
                at_bol,
                hide_set: None,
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
            let mut end_byte = start.byte_end;
            let mut prev_end = start.byte_end;
            let mut spliced = false;
            while let Some(k) = cur.peek() {
                if !is_ident_continue(k.ch) {
                    break;
                }
                let ch = cur.bump().expect("peeked");
                if ch.byte_start != prev_end {
                    if !spliced {
                        scratch.clear();
                        scratch.push_str(&src[start.byte_start..prev_end]);
                        spliced = true;
                    }
                    scratch.push(ch.ch);
                } else if spliced {
                    scratch.push(ch.ch);
                }
                prev_end = ch.byte_end;
                end_byte = ch.byte_end;
            }
            let slice = if spliced {
                scratch.as_str()
            } else {
                &src[start.byte_start..end_byte]
            };
            if directive_head {
                if slice == "include" || slice == "include_next" {
                    in_include_header = true;
                }
                directive_head = false;
            }
            tokens.push(PpToken {
                kind: PpTokenKind::Ident,
                text: interner.intern(slice),
                loc: PpLocation {
                    file: Arc::clone(file),
                    line: sat_u32(start.line),
                    col: sat_u32(start.col),
                    byte_start: sat_u32(start.byte_start),
                    byte_end: sat_u32(end_byte),
                    expansion_from: None,
                },
                leading_space,
                at_bol,
                hide_set: None,
                placemarker: false,
            });
            leading_space = false;
            at_bol = false;
            continue;
        }

        // Punctuators (including multi-char C23 / GNU tokens & digraphs)
        let start = cur.bump().expect("peeked");
        let (text, end_byte) = lex_punct(&mut cur, start, &mut interner, &mut scratch);
        let is_bol_hash = at_bol && (text.as_ref() == "#" || text.as_ref() == "%:");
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
                line: sat_u32(start.line),
                col: sat_u32(start.col),
                byte_start: sat_u32(start.byte_start),
                byte_end: sat_u32(end_byte),
                expansion_from: None,
            },
            leading_space,
            at_bol,
            hide_set: None,
            placemarker: false,
        });
        leading_space = false;
        at_bol = false;
    }

    tokens
}

#[allow(clippy::too_many_arguments)]
fn lex_quoted(
    cur: &mut CharCursor<'_>,
    src: &str,
    interner: &mut PpStrInterner,
    scratch: &mut String,
    file: &Arc<str>,
    prefix: &str,
    start: LogicalChar,
    leading_space: bool,
    at_bol: bool,
    diagnostics: &mut DiagnosticBag,
) -> PpToken {
    let quote_lc = cur.bump().expect("peeked quote");
    let quote = quote_lc.ch;
    let mut prev_end = quote_lc.byte_end;
    let mut end_byte = quote_lc.byte_end;
    let mut spliced =
        !prefix.is_empty() && (quote_lc.byte_start - start.byte_start) != prefix.len();
    if spliced {
        scratch.clear();
        scratch.push_str(prefix);
        scratch.push(quote);
    }
    let mut closed = false;
    while let Some(k) = cur.peek() {
        if k.ch == '\n' {
            break;
        }
        let ch = cur.bump().expect("peeked");
        if ch.byte_start != prev_end {
            if !spliced {
                scratch.clear();
                scratch.push_str(&src[start.byte_start..prev_end]);
                spliced = true;
            }
            scratch.push(ch.ch);
        } else if spliced {
            scratch.push(ch.ch);
        }
        prev_end = ch.byte_end;
        end_byte = ch.byte_end;
        if ch.ch == '\\' {
            if let Some(esc) = cur.peek() {
                if esc.ch != '\n' {
                    let e = cur.bump().expect("esc");
                    if e.byte_start != prev_end {
                        if !spliced {
                            scratch.clear();
                            scratch.push_str(&src[start.byte_start..prev_end]);
                            spliced = true;
                        }
                        scratch.push(e.ch);
                    } else if spliced {
                        scratch.push(e.ch);
                    }
                    prev_end = e.byte_end;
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
    let slice = if spliced {
        scratch.as_str()
    } else {
        &src[start.byte_start..end_byte]
    };
    PpToken {
        kind: if quote == '"' {
            PpTokenKind::StringLit
        } else {
            PpTokenKind::CharLit
        },
        text: interner.intern(slice),
        loc: PpLocation {
            file: Arc::clone(file),
            line: sat_u32(start.line),
            col: sat_u32(start.col),
            byte_start: sat_u32(start.byte_start),
            byte_end: sat_u32(end_byte),
            expansion_from: None,
        },
        leading_space,
        at_bol,
        hide_set: None,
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

fn lex_punct(
    cur: &mut CharCursor<'_>,
    start: LogicalChar,
    interner: &mut PpStrInterner,
    scratch: &mut String,
) -> (Arc<str>, usize) {
    let next = cur.peek().map(|c| c.ch);
    let next2 = cur.peek2().map(|c| c.ch);

    match (start.ch, next, next2) {
        ('.', Some('.'), Some('.')) => {
            let _ = cur.bump();
            let c2 = cur.bump().expect(".");
            return (interner.intern("..."), c2.byte_end);
        }
        ('<', Some('<'), Some('=')) => {
            let _ = cur.bump();
            let c2 = cur.bump().expect("=");
            return (interner.intern("<<="), c2.byte_end);
        }
        ('>', Some('>'), Some('=')) => {
            let _ = cur.bump();
            let c2 = cur.bump().expect("=");
            return (interner.intern(">>="), c2.byte_end);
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
            let c1 = cur.bump().expect("second punct");
            let pair = match (start.ch, c1.ch) {
                ('#', '#') => "##",
                ('+', '+') => "++",
                ('+', '=') => "+=",
                ('-', '-') => "--",
                ('-', '=') => "-=",
                ('-', '>') => "->",
                ('*', '=') => "*=",
                ('/', '=') => "/=",
                ('%', '=') => "%=",
                ('&', '&') => "&&",
                ('&', '=') => "&=",
                ('|', '|') => "||",
                ('|', '=') => "|=",
                ('^', '=') => "^=",
                ('=', '=') => "==",
                ('!', '=') => "!=",
                ('<', '<') => "<<",
                ('<', '=') => "<=",
                ('>', '>') => ">>",
                ('>', '=') => ">=",
                _ => "::",
            };
            return (interner.intern(pair), c1.byte_end);
        }
        // Digraphs (ISO C11 §6.4.6p3)
        ('<', Some(':'), _) => {
            let c1 = cur.bump().expect(":");
            return (interner.intern("["), c1.byte_end);
        }
        (':', Some('>'), _) => {
            let c1 = cur.bump().expect(">");
            return (interner.intern("]"), c1.byte_end);
        }
        ('<', Some('%'), _) => {
            let c1 = cur.bump().expect("%");
            return (interner.intern("{"), c1.byte_end);
        }
        ('%', Some('>'), _) => {
            let c1 = cur.bump().expect(">");
            return (interner.intern("}"), c1.byte_end);
        }
        ('%', Some(':'), _) => {
            let c1 = cur.bump().expect(":");
            if cur.peek().is_some_and(|c| c.ch == '%') && cur.peek2().is_some_and(|c| c.ch == ':') {
                let _ = cur.bump();
                let c3 = cur.bump().expect(":");
                return (interner.intern("##"), c3.byte_end);
            }
            return (interner.intern("#"), c1.byte_end);
        }
        _ => {}
    }

    let mut buf = [0u8; 4];
    let s = if start.ch.is_ascii() {
        start.ch.encode_utf8(&mut buf)
    } else {
        scratch.clear();
        scratch.push(start.ch);
        scratch.as_str()
    };
    (interner.intern(s), start.byte_end)
}

/// Scans a pre-lexed token stream for a classic `#ifndef G / #define G ... #endif` guard.
///
/// `#pragma once` is intentionally NOT detected blindly here because it may live
/// inside an inactive `#if`/`#ifdef` branch; active `handle_pragma` and `_Pragma("once")`
/// record `pragma_once` accurately during directive processing.
pub fn detect_header_guards(tokens: &[PpToken]) -> (bool, Option<String>) {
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
        let gname = tokens[2].text.as_ref().to_owned();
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
                            match kw.text.as_ref() {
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

    (false, guard)
}

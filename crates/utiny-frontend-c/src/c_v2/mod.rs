//! C11/C23/GNU11 token model, literal decoder, macro-origin attachment, and AST.
//!
//! Purely `TargetSpec`-driven (`types.rs`), deterministic (`BTreeMap`/`BTreeSet`
//! only), and designed so downstream semantic analysis and SSA lowering index
//! AST nodes in O(1) via monotonic IDs stored on [`TranslationUnit`].

pub mod lower;
pub mod parser;
pub mod sema;
pub mod span;
pub mod types;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use utiny_base::diagnostic::{DiagnosticLimits, DiagnosticLocation, RelatedSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_frontend_kit::TargetSpec;
use utiny_frontend_kit::diag::syntax_error;

use crate::c_v2::span::{CSpan, CTokenLoc, FileTable};
use crate::preproc::{
    CStandard, MemoryHeaderProvider, PpToken, PpTokenKind, PreprocConfig, VisibilityKind,
    lex_pp_tokens, normalize_path, preprocess,
};

pub use lower::{CLowerConfig, lower_checked_unit};
pub use parser::{parse_c_tokens_with_origins, parse_translation_unit_with_pragmas};
pub use sema::{
    CSemaConfig, CheckedUnit, ConstVal, SymbolId, SymbolInfo, SymbolKind, SymbolStorage, TagId,
    Visibility, check_parsed,
};
pub use types::{
    CType, CTypeArena, CTypeKind, EnumInfo, FieldInfo, FieldLayoutInput, FieldLookup, RecordId,
    RecordInfo, TypeId,
};

/// C11/C23/GNU11 keywords recognized after preprocessing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Keyword {
    Auto,
    Break,
    Case,
    Char,
    Const,
    Continue,
    Default,
    Do,
    Double,
    Else,
    Enum,
    Extern,
    Float,
    For,
    Goto,
    If,
    Inline,
    Int,
    Long,
    Register,
    Restrict,
    Return,
    Short,
    Signed,
    Sizeof,
    Static,
    Struct,
    Switch,
    Typedef,
    Union,
    Unsigned,
    Void,
    Volatile,
    While,
    Alignas,
    Alignof,
    Atomic,
    Bool,
    Complex,
    Generic,
    Imaginary,
    Noreturn,
    StaticAssert,
    ThreadLocal,
    // C23
    Constexpr,
    False,
    Nullptr,
    True,
    Typeof,
    TypeofUnqual,
    BitInt,
    // GNU / compiler extensions
    Asm,
    Attribute,
    Extension,
    AutoType,
    Int128,
    Float16,
    Float32,
    Float64,
    Float128,
    Float32x,
    Float64x,
    Decimal32,
    Decimal64,
    Decimal128,
    BuiltinVaArg,
    BuiltinOffsetof,
    BuiltinTypesCompatibleP,
    BuiltinChooseExpr,
    GnuLabel,
}

impl Keyword {
    /// Classifies an identifier token according to `standard`.
    ///
    /// C23 bare keywords (`bool`, `true`, `false`, `nullptr`, `constexpr`,
    /// `alignas`, `alignof`, `static_assert`, `thread_local`, `typeof`,
    /// `typeof_unqual`) remain ordinary identifiers under C11. Reserved
    /// double-underscore GNU spellings are always recognized so system headers
    /// parse cleanly under every standard mode.
    pub fn from_ident(s: &str, standard: CStandard) -> Option<Self> {
        let kw = match s {
            "auto" => Self::Auto,
            "break" => Self::Break,
            "case" => Self::Case,
            "char" => Self::Char,
            "const" | "__const" | "__const__" => Self::Const,
            "continue" => Self::Continue,
            "default" => Self::Default,
            "do" => Self::Do,
            "double" => Self::Double,
            "else" => Self::Else,
            "enum" => Self::Enum,
            "extern" => Self::Extern,
            "float" => Self::Float,
            "for" => Self::For,
            "goto" => Self::Goto,
            "if" => Self::If,
            "inline" | "__inline" | "__inline__" => Self::Inline,
            "int" => Self::Int,
            "long" => Self::Long,
            "register" => Self::Register,
            "restrict" | "__restrict" | "__restrict__" => Self::Restrict,
            "return" => Self::Return,
            "short" => Self::Short,
            "signed" | "__signed" | "__signed__" => Self::Signed,
            "sizeof" => Self::Sizeof,
            "static" => Self::Static,
            "struct" => Self::Struct,
            "switch" => Self::Switch,
            "typedef" => Self::Typedef,
            "union" => Self::Union,
            "unsigned" => Self::Unsigned,
            "void" => Self::Void,
            "volatile" | "__volatile" | "__volatile__" => Self::Volatile,
            "while" => Self::While,
            "_Alignas" | "__alignas" => Self::Alignas,
            "_Alignof" | "__alignof" | "__alignof__" => Self::Alignof,
            "_Atomic" => Self::Atomic,
            "_Bool" => Self::Bool,
            "_Complex" | "__complex" | "__complex__" => Self::Complex,
            "_Generic" => Self::Generic,
            "_Imaginary" => Self::Imaginary,
            "_Noreturn" => Self::Noreturn,
            "_Static_assert" => Self::StaticAssert,
            "_Thread_local" | "__thread" => Self::ThreadLocal,
            "_BitInt" => Self::BitInt,
            // C23 standard-gated bare spellings
            "bool" if standard.is_c23() => Self::Bool,
            "true" if standard.is_c23() => Self::True,
            "false" if standard.is_c23() => Self::False,
            "nullptr" if standard.is_c23() => Self::Nullptr,
            "constexpr" if standard.is_c23() => Self::Constexpr,
            "alignas" if standard.is_c23() => Self::Alignas,
            "alignof" if standard.is_c23() => Self::Alignof,
            "static_assert" if standard.is_c23() => Self::StaticAssert,
            "thread_local" if standard.is_c23() => Self::ThreadLocal,
            "typeof_unqual" if standard.is_c23() => Self::TypeofUnqual,
            "typeof" if standard.is_c23() || standard.is_gnu() => Self::Typeof,
            // GNU bare `asm` and always-reserved `__`-prefixed spellings
            "asm" if standard.is_gnu() => Self::Asm,
            "__asm" | "__asm__" => Self::Asm,
            "__typeof" | "__typeof__" => Self::Typeof,
            "__typeof_unqual__" => Self::TypeofUnqual,
            "__attribute" | "__attribute__" => Self::Attribute,
            "__extension__" => Self::Extension,
            "__auto_type" => Self::AutoType,
            "__int128" | "__int128__" => Self::Int128,
            "_Float16" | "__bf16" => Self::Float16,
            "_Float32" => Self::Float32,
            "_Float64" => Self::Float64,
            "_Float128" | "__float128" => Self::Float128,
            "_Float32x" => Self::Float32x,
            "_Float64x" => Self::Float64x,
            "_Decimal32" => Self::Decimal32,
            "_Decimal64" => Self::Decimal64,
            "_Decimal128" => Self::Decimal128,
            "__builtin_va_arg" => Self::BuiltinVaArg,
            "__builtin_offsetof" => Self::BuiltinOffsetof,
            "__builtin_types_compatible_p" => Self::BuiltinTypesCompatibleP,
            "__builtin_choose_expr" => Self::BuiltinChooseExpr,
            "__label__" => Self::GnuLabel,
            _ => return None,
        };
        Some(kw)
    }
}

/// C punctuator tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Punct {
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Dot,
    Arrow,
    PlusPlus,
    MinusMinus,
    Comma,
    Colon,
    ColonColon,
    Semi,
    Question,
    Ellipsis,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Tilde,
    Bang,
    And,
    Or,
    Xor,
    LShift,
    RShift,
    Lt,
    Gt,
    Le,
    Ge,
    Eq,
    Ne,
    AndAnd,
    OrOr,
    Assign,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PercentEq,
    AndEq,
    OrEq,
    XorEq,
    LShiftEq,
    RShiftEq,
    Hash,
    HashHash,
}

impl Punct {
    pub fn from_spelling(s: &str) -> Option<Self> {
        let p = match s {
            "(" => Self::LParen,
            ")" => Self::RParen,
            "[" => Self::LBracket,
            "]" => Self::RBracket,
            "{" => Self::LBrace,
            "}" => Self::RBrace,
            "." => Self::Dot,
            "->" => Self::Arrow,
            "++" => Self::PlusPlus,
            "--" => Self::MinusMinus,
            "," => Self::Comma,
            ":" => Self::Colon,
            "::" => Self::ColonColon,
            ";" => Self::Semi,
            "?" => Self::Question,
            "..." => Self::Ellipsis,
            "+" => Self::Plus,
            "-" => Self::Minus,
            "*" => Self::Star,
            "/" => Self::Slash,
            "%" => Self::Percent,
            "~" => Self::Tilde,
            "!" => Self::Bang,
            "&" => Self::And,
            "|" => Self::Or,
            "^" => Self::Xor,
            "<<" => Self::LShift,
            ">>" => Self::RShift,
            "<" => Self::Lt,
            ">" => Self::Gt,
            "<=" => Self::Le,
            ">=" => Self::Ge,
            "==" => Self::Eq,
            "!=" => Self::Ne,
            "&&" => Self::AndAnd,
            "||" => Self::OrOr,
            "=" => Self::Assign,
            "+=" => Self::PlusEq,
            "-=" => Self::MinusEq,
            "*=" => Self::StarEq,
            "/=" => Self::SlashEq,
            "%=" => Self::PercentEq,
            "&=" => Self::AndEq,
            "|=" => Self::OrEq,
            "^=" => Self::XorEq,
            "<<=" => Self::LShiftEq,
            ">>=" => Self::RShiftEq,
            "#" => Self::Hash,
            "##" => Self::HashHash,
            // Digraphs
            "<:" => Self::LBracket,
            ":>" => Self::RBracket,
            "<%" => Self::LBrace,
            "%>" => Self::RBrace,
            "%:" => Self::Hash,
            "%:%:" => Self::HashHash,
            _ => return None,
        };
        Some(p)
    }
}

/// Decoded integer literal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntLit {
    pub value: u128,
    pub unsigned: bool,
    pub long_count: u8,
    pub bit_int: bool,
    pub is_non_decimal: bool,
}

/// Floating-point literal suffix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatSuffix {
    None,
    Float,
    LongDouble,
    Float16,
    Float32,
    Float64,
    Float128,
    Float32x,
    Float64x,
    Decimal32,
    Decimal64,
    Decimal128,
}

/// Decoded floating-point literal.
#[derive(Debug, Clone, PartialEq)]
pub struct FloatLit {
    pub value: f64,
    pub f80_bits: u128,
    pub suffix: FloatSuffix,
    pub imaginary: bool,
}

/// Encoding prefix for character and string literals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StringPrefix {
    None,
    U8,
    L,
    U16,
    U32,
}

/// Decoded character literal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CharLit {
    pub value: u32,
    pub prefix: StringPrefix,
}

/// Decoded string literal (bytes encoded as UTF-8 for Unicode escapes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StringLit {
    pub bytes: Vec<u8>,
    pub prefix: StringPrefix,
}

/// Post-preprocessor C token.
#[derive(Debug, Clone, PartialEq)]
pub enum CTokenKind {
    Ident(Arc<str>),
    Kw(Keyword),
    Int(Box<IntLit>),
    Float(Box<FloatLit>),
    Char(CharLit),
    Str(Box<StringLit>),
    Punct(Punct),
    Eof,
}

/// Positioned C token retaining its compact file-interned location and raw spelling.
#[derive(Debug, Clone, PartialEq)]
pub struct CToken {
    pub kind: CTokenKind,
    pub loc: CTokenLoc,
    pub raw: Arc<str>,
    pub leading_space: bool,
}

impl CToken {
    #[inline]
    pub fn span(&self) -> CSpan {
        self.loc.to_cspan()
    }
}

/// Mapping from a macro callsite span to its originating macro definition span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacroOriginEntry {
    pub call_file: String,
    pub call_start: usize,
    pub call_end: usize,
    pub def_file: String,
    pub def_start: usize,
    pub def_end: usize,
    pub def_line: Option<usize>,
    pub def_col: Option<usize>,
    pub macro_name: String,
}

/// Attaches deduplicated `macro_definition` [`RelatedSpan`] entries to diagnostics
/// whose primary span overlaps a recorded macro callsite range.
///
/// Deduplicates by `(file, line)` when `location` is present, falling back to
/// `(start, end)` when `location` is `None`.
pub fn attach_macro_origins(bag: &mut DiagnosticBag, origins: &[MacroOriginEntry]) {
    if bag.items().is_empty() || origins.is_empty() {
        return;
    }
    let mut by_file: BTreeMap<String, Vec<(usize, &MacroOriginEntry)>> = BTreeMap::new();
    for diag in bag.items() {
        if let Some(primary) = diag.primary.as_deref() {
            if !by_file.contains_key(primary.file.as_str()) {
                by_file.insert(primary.file.clone(), Vec::new());
            }
        }
    }
    if by_file.is_empty() {
        return;
    }
    for (idx, entry) in origins.iter().enumerate() {
        if let Some(bucket) = by_file.get_mut(entry.call_file.as_str()) {
            bucket.push((idx, entry));
        }
    }
    if by_file.values().all(Vec::is_empty) {
        return;
    }
    bag.map_diagnostics(|diag| {
        let Some(primary) = diag.primary.as_deref() else {
            return;
        };
        let Some(candidates) = by_file.get(primary.file.as_str()) else {
            return;
        };
        if candidates.is_empty() {
            return;
        }
        let mut seen: BTreeSet<(&str, bool, usize, usize)> = BTreeSet::new();
        for existing in diag.related.iter() {
            if existing.kind.as_deref() != Some("macro_definition") {
                continue;
            }
            let key = match &existing.location {
                Some(loc) => (existing.file.as_str(), true, loc.line, 0),
                None => (existing.file.as_str(), false, existing.start, existing.end),
            };
            let _ = seen.insert(key);
        }
        let mut to_add = Vec::new();
        for &(_, entry) in candidates {
            if !spans_overlap(primary.start, primary.end, entry.call_start, entry.call_end) {
                continue;
            }
            let key = match entry.def_line {
                Some(line) => (entry.def_file.as_str(), true, line, 0),
                None => (
                    entry.def_file.as_str(),
                    false,
                    entry.def_start,
                    entry.def_end,
                ),
            };
            if !seen.insert(key) {
                continue;
            }
            let label = if entry.macro_name.is_empty() {
                "in expansion of macro".to_owned()
            } else {
                format!("in expansion of macro `{}`", entry.macro_name)
            };
            let mut rel = RelatedSpan::new(
                entry.def_file.clone(),
                entry.def_start,
                entry.def_end,
                label,
            )
            .with_kind("macro_definition");
            if let Some(line) = entry.def_line {
                let col = entry.def_col.unwrap_or(1);
                rel.location = Some(DiagnosticLocation {
                    line,
                    column: col,
                    end_line: line,
                    end_column: col,
                });
            }
            to_add.push(rel);
        }
        diag.related.extend(to_add);
    });
}

/// Attaches macro-definition provenance to diagnostics directly from `pp_tokens`
/// without eagerly materializing origins for unaffected tokens or files.
pub(crate) fn attach_macro_origins_from_tokens(bag: &mut DiagnosticBag, pp_tokens: &[PpToken]) {
    if bag.items().is_empty() || pp_tokens.is_empty() {
        return;
    }
    let mut active_spans: BTreeMap<&str, Vec<(usize, usize)>> = BTreeMap::new();
    for diag in bag.items() {
        if let Some(primary) = diag.primary.as_deref() {
            active_spans
                .entry(primary.file.as_str())
                .or_default()
                .push((primary.start, primary.end));
        }
    }
    if active_spans.is_empty() {
        return;
    }
    for spans in active_spans.values_mut() {
        spans.sort_unstable();
        spans.dedup();
    }
    let mut filtered = Vec::new();
    let mut seen = BTreeSet::new();
    for tok in pp_tokens {
        if tok.loc.expansion_from.is_none() {
            continue;
        }
        let Some(spans) = active_spans.get(tok.loc.file.as_ref()) else {
            continue;
        };
        let t_start = tok.loc.byte_start as usize;
        let t_end = tok.loc.byte_end as usize;
        let overlaps_any = spans
            .iter()
            .any(|&(ds, de)| spans_overlap(ds, de, t_start, t_end));
        if !overlaps_any {
            continue;
        }
        let mut cur = tok.loc.expansion_from.as_deref();
        let mut depth = 0usize;
        while let Some(origin) = cur {
            let key = (
                tok.loc.file.as_ref(),
                t_start,
                t_end,
                origin.file.as_ref(),
                origin.line,
                origin.byte_start,
                origin.byte_end,
            );
            if seen.insert(key) {
                let hs = tok.hide_slice();
                let macro_name = hs
                    .iter()
                    .rev()
                    .nth(depth)
                    .or_else(|| hs.last())
                    .map(|s| s.as_ref().to_owned())
                    .unwrap_or_default();
                filtered.push(MacroOriginEntry {
                    call_file: tok.loc.file.as_ref().to_owned(),
                    call_start: t_start,
                    call_end: t_end,
                    def_file: origin.file.as_ref().to_owned(),
                    def_start: origin.byte_start as usize,
                    def_end: origin.byte_end as usize,
                    def_line: (origin.line > 0).then_some(origin.line as usize),
                    def_col: (origin.col > 0).then_some(origin.col as usize),
                    macro_name,
                });
            }
            depth += 1;
            cur = origin.expansion_from.as_deref();
        }
    }
    if !filtered.is_empty() {
        attach_macro_origins(bag, &filtered);
    }
}

fn spans_overlap(a_start: usize, a_end: usize, b_start: usize, b_end: usize) -> bool {
    if a_start == a_end && b_start == b_end {
        a_start == b_start
    } else if a_start == a_end {
        b_start <= a_start && a_start < b_end
    } else if b_start == b_end {
        a_start <= b_start && b_start < a_end
    } else {
        a_start < b_end && b_start < a_end
    }
}

/// Extracts [`MacroOriginEntry`] records from `PpToken` provenance chains.
pub fn extract_macro_origins(pp_tokens: &[PpToken]) -> Vec<MacroOriginEntry> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for tok in pp_tokens {
        let mut cur = tok.loc.expansion_from.as_deref();
        let mut depth = 0usize;
        while let Some(origin) = cur {
            let key = (
                tok.loc.file.as_ref(),
                tok.loc.byte_start,
                tok.loc.byte_end,
                origin.file.as_ref(),
                origin.line,
                origin.byte_start,
                origin.byte_end,
            );
            if seen.insert(key) {
                let hs = tok.hide_slice();
                let macro_name = hs
                    .iter()
                    .rev()
                    .nth(depth)
                    .or_else(|| hs.last())
                    .map(|s| s.as_ref().to_owned())
                    .unwrap_or_default();
                out.push(MacroOriginEntry {
                    call_file: tok.loc.file.as_ref().to_owned(),
                    call_start: tok.loc.byte_start as usize,
                    call_end: tok.loc.byte_end as usize,
                    def_file: origin.file.as_ref().to_owned(),
                    def_start: origin.byte_start as usize,
                    def_end: origin.byte_end as usize,
                    def_line: (origin.line > 0).then_some(origin.line as usize),
                    def_col: (origin.col > 0).then_some(origin.col as usize),
                    macro_name,
                });
            }
            depth += 1;
            cur = origin.expansion_from.as_deref();
        }
    }
    out
}

/// Converts a slice of [`PpToken`]s into compact [`CToken`]s with a [`FileTable`],
/// preserving indices 1:1 (placemarkers are skipped).
pub fn convert_pp_tokens(
    pp_tokens: &[PpToken],
    standard: CStandard,
    diags: &mut DiagnosticBag,
) -> (Vec<CToken>, Vec<usize>, FileTable) {
    let mut out = Vec::with_capacity(pp_tokens.len() + 1);
    let mut pp_indices = Vec::with_capacity(pp_tokens.len());
    let mut files = FileTable::new();
    for (idx, tok) in pp_tokens.iter().enumerate() {
        if tok.placemarker {
            continue;
        }
        let kind = match tok.kind {
            PpTokenKind::Ident => match Keyword::from_ident(&tok.text, standard) {
                Some(kw) => CTokenKind::Kw(kw),
                None => CTokenKind::Ident(Arc::clone(&tok.text)),
            },
            PpTokenKind::Number => match decode_pp_number(&tok.text, standard) {
                Ok(num) => num,
                Err(msg) => {
                    diags.push_boxed(syntax_error(
                        "E-C-NUM-01",
                        msg,
                        tok.loc.to_source_span(),
                        "check the numeric literal syntax and suffix",
                    ));
                    CTokenKind::Int(Box::new(IntLit {
                        value: 0,
                        unsigned: false,
                        long_count: 0,
                        bit_int: false,
                        is_non_decimal: false,
                    }))
                }
            },
            PpTokenKind::CharLit => match decode_char_literal(&tok.text) {
                Ok(ch) => CTokenKind::Char(ch),
                Err(msg) => {
                    diags.push_boxed(syntax_error(
                        "E-C-CHAR-01",
                        msg,
                        tok.loc.to_source_span(),
                        "check the character literal escape sequence",
                    ));
                    CTokenKind::Char(CharLit {
                        value: 0,
                        prefix: StringPrefix::None,
                    })
                }
            },
            PpTokenKind::StringLit => match decode_string_literal(&tok.text) {
                Ok(st) => CTokenKind::Str(Box::new(st)),
                Err(msg) => {
                    diags.push_boxed(syntax_error(
                        "E-C-STR-01",
                        msg,
                        tok.loc.to_source_span(),
                        "check the string literal escape sequence",
                    ));
                    CTokenKind::Str(Box::new(StringLit {
                        bytes: Vec::new(),
                        prefix: StringPrefix::None,
                    }))
                }
            },
            PpTokenKind::Punct => match Punct::from_spelling(&tok.text) {
                Some(p) => CTokenKind::Punct(p),
                None => {
                    diags.push_boxed(syntax_error(
                        "E-C-TOK-01",
                        format!("unexpected punctuator `{}`", tok.text),
                        tok.loc.to_source_span(),
                        "remove or replace the invalid token",
                    ));
                    continue;
                }
            },
            PpTokenKind::HeaderName | PpTokenKind::Other => {
                diags.push_boxed(syntax_error(
                    "E-C-TOK-02",
                    format!("unexpected preprocessing token `{}`", tok.text),
                    tok.loc.to_source_span(),
                    "remove or replace the stray token",
                ));
                continue;
            }
        };
        let file = files.intern_arc(&tok.loc.file);
        pp_indices.push(idx);
        out.push(CToken {
            kind,
            loc: CTokenLoc {
                file,
                line: tok.loc.line,
                col: tok.loc.col,
                byte_start: tok.loc.byte_start,
                byte_end: tok.loc.byte_end,
            },
            raw: Arc::clone(&tok.text),
            leading_space: tok.leading_space,
        });
    }
    let eof_loc = pp_tokens
        .last()
        .map(|t| CTokenLoc {
            file: files.intern_arc(&t.loc.file),
            line: t.loc.line,
            col: t.loc.col,
            byte_start: t.loc.byte_end,
            byte_end: t.loc.byte_end,
        })
        .unwrap_or_else(CTokenLoc::empty);
    out.push(CToken {
        kind: CTokenKind::Eof,
        loc: eof_loc,
        raw: Arc::from(""),
        leading_space: false,
    });
    (out, pp_indices, files)
}

fn validate_digit_separators(
    raw: &str,
    is_hex: bool,
    is_bin: bool,
    is_oct: bool,
) -> Result<(), String> {
    let bytes = raw.as_bytes();
    let mut in_exp = false;
    let body_start = if is_hex || is_bin { 2 } else { 0 };
    for (i, &b) in bytes.iter().enumerate() {
        if !in_exp
            && i >= body_start
            && ((is_hex && (b == b'p' || b == b'P'))
                || (!is_hex && !is_bin && (b == b'e' || b == b'E')))
        {
            in_exp = true;
            continue;
        }
        if b == b'\'' {
            if i == 0 || i <= body_start && (is_hex || is_bin) || i + 1 >= bytes.len() {
                return Err(format!("invalid digit separator in `{raw}`"));
            }
            let prev = bytes[i - 1];
            let next = bytes[i + 1];
            let valid_digit = |ch: u8| {
                if in_exp {
                    ch.is_ascii_digit()
                } else if is_hex {
                    ch.is_ascii_hexdigit()
                } else if is_bin {
                    ch == b'0' || ch == b'1'
                } else if is_oct {
                    (b'0'..=b'7').contains(&ch)
                } else {
                    ch.is_ascii_digit()
                }
            };
            if !valid_digit(prev) || !valid_digit(next) {
                return Err(format!("invalid digit separator in `{raw}`"));
            }
        }
    }
    Ok(())
}

fn decode_pp_number(raw: &str, standard: CStandard) -> Result<CTokenKind, String> {
    let has_sep = raw.contains('\'');
    if has_sep && !standard.is_c23() {
        return Err(format!("digit separators require C23: `{raw}`"));
    }
    let cleaned: String = raw.chars().filter(|&c| c != '\'').collect();
    if cleaned.is_empty() {
        return Err("empty numeric literal".to_owned());
    }
    let bytes = cleaned.as_bytes();
    let is_hex = bytes.len() >= 2 && bytes[0] == b'0' && (bytes[1] == b'x' || bytes[1] == b'X');
    let is_bin = bytes.len() >= 2 && bytes[0] == b'0' && (bytes[1] == b'b' || bytes[1] == b'B');

    let is_float = if is_hex {
        cleaned.contains('.') || cleaned.contains('p') || cleaned.contains('P')
    } else if is_bin {
        false
    } else {
        cleaned.contains('.') || cleaned.contains('e') || cleaned.contains('E')
    };

    let is_oct = !is_hex
        && !is_bin
        && !is_float
        && bytes[0] == b'0'
        && bytes.len() > 1
        && bytes[1].is_ascii_digit();
    if has_sep {
        validate_digit_separators(raw, is_hex, is_bin, is_oct)?;
    }

    if is_float {
        return decode_float_lit(&cleaned, is_hex, raw);
    }

    let (radix, body_start) = if is_hex {
        (16u32, 2usize)
    } else if is_bin {
        (2u32, 2usize)
    } else if is_oct {
        (8u32, 1usize)
    } else {
        (10u32, 0usize)
    };

    let mut end = body_start;
    while end < bytes.len() {
        let b = bytes[end];
        let valid = match radix {
            2 => b == b'0' || b == b'1',
            8 => (b'0'..=b'7').contains(&b),
            10 => b.is_ascii_digit(),
            16 => b.is_ascii_hexdigit(),
            _ => false,
        };
        if valid {
            end += 1;
        } else {
            break;
        }
    }
    let digits = &cleaned[body_start..end];
    if digits.is_empty() && !(radix == 8 && bytes[0] == b'0') {
        return Err(format!("invalid numeric literal `{raw}`"));
    }
    let value = if digits.is_empty() {
        0u128
    } else {
        u128::from_str_radix(digits, radix)
            .map_err(|_| format!("integer literal out of range: `{raw}`"))?
    };

    let suffix = cleaned[end..].to_ascii_lowercase();
    let base_suffix = if let Some(s) = suffix.strip_suffix(['i', 'j']) {
        s
    } else if let Some(s) = suffix.strip_prefix(['i', 'j']) {
        s
    } else {
        suffix.as_str()
    };
    let (unsigned, long_count, bit_int) = match base_suffix {
        "" => (false, 0u8, false),
        "u" => (true, 0u8, false),
        "l" => (false, 1u8, false),
        "ll" => (false, 2u8, false),
        "ul" | "lu" => (true, 1u8, false),
        "ull" | "llu" => (true, 2u8, false),
        "wb" => (false, 0u8, true),
        "uwb" | "wbu" => (true, 0u8, true),
        _ => return Err(format!("invalid integer suffix in `{raw}`")),
    };

    Ok(CTokenKind::Int(Box::new(IntLit {
        value,
        unsigned,
        long_count,
        bit_int,
        is_non_decimal: radix != 10,
    })))
}

fn decode_float_lit(cleaned: &str, is_hex: bool, raw: &str) -> Result<CTokenKind, String> {
    let bytes = cleaned.as_bytes();
    let mut end = if is_hex { 2 } else { 0 };
    while end < bytes.len() {
        let b = bytes[end];
        let is_digit = if is_hex {
            b.is_ascii_hexdigit() || b == b'.'
        } else {
            b.is_ascii_digit() || b == b'.'
        };
        if is_digit {
            end += 1;
        } else {
            break;
        }
    }
    let has_exp = end < bytes.len()
        && ((is_hex && (bytes[end] == b'p' || bytes[end] == b'P'))
            || (!is_hex && (bytes[end] == b'e' || bytes[end] == b'E')));
    if has_exp {
        end += 1;
        if end < bytes.len() && (bytes[end] == b'+' || bytes[end] == b'-') {
            end += 1;
        }
        let exp_digits_start = end;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        if end == exp_digits_start {
            return Err(format!("exponent has no digits in `{raw}`"));
        }
    } else if is_hex {
        return Err(format!(
            "hexadecimal floating constant requires an exponent: `{raw}`"
        ));
    }
    let body = &cleaned[..end];
    let suffix_str = cleaned[end..].to_ascii_lowercase();
    let (suffix_trimmed, imaginary) = if let Some(s) = suffix_str.strip_suffix(['i', 'j']) {
        (s, true)
    } else if let Some(s) = suffix_str.strip_prefix(['i', 'j']) {
        (s, true)
    } else {
        (suffix_str.as_str(), false)
    };
    let suffix = match suffix_trimmed {
        "" => FloatSuffix::None,
        "f" => FloatSuffix::Float,
        "l" => FloatSuffix::LongDouble,
        "f16" => FloatSuffix::Float16,
        "f32" => FloatSuffix::Float32,
        "f64" => FloatSuffix::Float64,
        "f128" | "q" => FloatSuffix::Float128,
        "f32x" => FloatSuffix::Float32x,
        "f64x" => FloatSuffix::Float64x,
        "df" => FloatSuffix::Decimal32,
        "dd" => FloatSuffix::Decimal64,
        "dl" => FloatSuffix::Decimal128,
        _ => return Err(format!("invalid floating suffix in `{raw}`")),
    };
    let value = if is_hex {
        parse_hex_float(body)?
    } else {
        body.parse::<f64>()
            .map_err(|_| format!("invalid floating literal `{raw}`"))?
    };
    let f80_bits = if suffix == FloatSuffix::LongDouble {
        if is_hex {
            parse_hex_f80(body)?
        } else {
            parse_dec_f80(body)?
        }
    } else {
        f64_to_f80_bits(value)
    };
    Ok(CTokenKind::Float(Box::new(FloatLit {
        value,
        f80_bits,
        suffix,
        imaginary,
    })))
}

fn parse_hex_float(s: &str) -> Result<f64, String> {
    let rest = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .ok_or_else(|| format!("invalid hex float `{s}`"))?;
    let (mant, exp_str) = match rest.find(['p', 'P']) {
        Some(idx) => (&rest[..idx], Some(&rest[idx + 1..])),
        None => (rest, None),
    };
    let (int_part, frac_part) = match mant.split_once('.') {
        Some((a, b)) => (a, b),
        None => (mant, ""),
    };
    if int_part.is_empty() && frac_part.is_empty() {
        return Err(format!("invalid hexadecimal floating constant `{s}`"));
    }
    let exp_val: i64 = match exp_str {
        Some(es) => {
            if let Ok(v) = es.parse::<i64>() {
                v
            } else if es.starts_with('-') {
                i64::MIN / 4
            } else {
                i64::MAX / 4
            }
        }
        None => 0,
    };

    // Collect binary bits starting from the first nonzero hex digit.
    let mut bits: Vec<bool> = Vec::with_capacity((int_part.len() + frac_part.len()) * 4);
    let mut msb_exp: Option<i64> = None;
    for (idx, b) in int_part.bytes().enumerate() {
        let d = hex_digit(b).ok_or_else(|| format!("invalid hex digit in `{s}`"))?;
        let base_e = 4 * ((int_part.len() - 1 - idx) as i64);
        for shift in (0..4).rev() {
            let bit = ((d >> shift) & 1) != 0;
            if msb_exp.is_none() {
                if bit {
                    msb_exp = Some(base_e + shift as i64);
                    bits.push(true);
                }
            } else {
                bits.push(bit);
            }
        }
    }
    for (idx, b) in frac_part.bytes().enumerate() {
        let d = hex_digit(b).ok_or_else(|| format!("invalid hex digit in `{s}`"))?;
        let base_e = -4 * ((idx + 1) as i64);
        for shift in (0..4).rev() {
            let bit = ((d >> shift) & 1) != 0;
            if msb_exp.is_none() {
                if bit {
                    msb_exp = Some(base_e + shift as i64);
                    bits.push(true);
                }
            } else {
                bits.push(bit);
            }
        }
    }

    let Some(first_e) = msb_exp else {
        return Ok(0.0);
    };
    let mut e = exp_val.saturating_add(first_e);
    if e > 1023 {
        return Ok(f64::INFINITY);
    }

    let bit_at = |i: usize| -> bool { bits.get(i).copied().unwrap_or(false) };
    let any_from =
        |start: usize| -> bool { start < bits.len() && bits[start..].iter().any(|&b| b) };

    if e >= -1022 {
        // Normal IEEE-754 binary64: 53 significand bits (leading 1 implicit).
        let mut sig: u64 = 0;
        for i in 0..53usize {
            sig = (sig << 1) | u64::from(bit_at(i));
        }
        let round_bit = bit_at(53);
        let sticky = any_from(54);
        if round_bit && (sticky || (sig & 1) == 1) {
            sig += 1;
            if sig == (1u64 << 53) {
                sig >>= 1;
                e += 1;
                if e > 1023 {
                    return Ok(f64::INFINITY);
                }
            }
        }
        let biased = (e + 1023) as u64;
        let raw_bits = (biased << 52) | (sig & ((1u64 << 52) - 1));
        Ok(f64::from_bits(raw_bits))
    } else {
        // Subnormal or underflow to zero.
        let shift = (-1022 - e) as usize;
        if shift > 53 {
            return Ok(0.0);
        }
        let kept = 53 - shift;
        let mut sig: u64 = 0;
        for i in 0..kept {
            sig = (sig << 1) | u64::from(bit_at(i));
        }
        let round_bit = bit_at(kept);
        let sticky = any_from(kept + 1);
        if round_bit && (sticky || (sig & 1) == 1) {
            sig += 1;
        }
        Ok(f64::from_bits(sig))
    }
}

const F80_SIGN_BIT: u128 = 1u128 << 79;
const F80_INF: u128 = 0x7FFF_8000_0000_0000_0000;
const F80_QNAN: u128 = 0x7FFF_C000_0000_0000_0000;

/// Converts an IEEE-754 `f64` into an exact 80-bit `x86_fp80` bit pattern (`(se << 64) | sig`).
pub fn f64_to_f80_bits(f: f64) -> u128 {
    let raw = f.to_bits();
    let sign = u128::from(raw >> 63) << 79;
    let exp = ((raw >> 52) & 0x7FF) as i32;
    let frac = raw & ((1u64 << 52) - 1);
    if exp == 0x7FF {
        return if frac == 0 {
            sign | F80_INF
        } else {
            sign | F80_QNAN
        };
    }
    if exp == 0 {
        if frac == 0 {
            return sign;
        }
        let lz = frac.leading_zeros() as i32;
        let e = -1074 + (63 - lz);
        let biased = (e + 16383) as u128;
        let sig = u128::from(frac << lz);
        return sign | (biased << 64) | sig;
    }
    let biased = (exp - 1023 + 16383) as u128;
    let sig = u128::from((1u64 << 63) | (frac << 11));
    sign | (biased << 64) | sig
}

/// Converts an unsigned 128-bit integer to `x86_fp80` with round-to-nearest-even.
pub fn u128_to_f80_bits(v: u128) -> u128 {
    if v == 0 {
        return 0;
    }
    let msb = 127 - v.leading_zeros() as i32;
    let mut e = msb;
    let sig = if msb <= 63 {
        (v << (63 - msb)) as u64
    } else {
        let shift = msb - 63;
        let mut s = (v >> shift) as u64;
        let rem_mask = (1u128 << shift) - 1;
        let rem = v & rem_mask;
        let half = 1u128 << (shift - 1);
        if rem > half || (rem == half && (s & 1) == 1) {
            let (s2, ov) = s.overflowing_add(1);
            if ov {
                e += 1;
                1u64 << 63
            } else {
                s = s2;
                s
            }
        } else {
            s
        }
    };
    (((e + 16383) as u128) << 64) | u128::from(sig)
}

/// Converts a signed 128-bit integer to `x86_fp80` with round-to-nearest-even.
pub fn i128_to_f80_bits(v: i128) -> u128 {
    if v < 0 {
        F80_SIGN_BIT | u128_to_f80_bits(v.unsigned_abs())
    } else {
        u128_to_f80_bits(v as u128)
    }
}

fn finish_f80(mut e: i64, mut sig: u64, round_up: bool) -> u128 {
    if e >= -16382 {
        if round_up {
            let (s2, ov) = sig.overflowing_add(1);
            if ov {
                sig = 1u64 << 63;
                e += 1;
                if e > 16383 {
                    return F80_INF;
                }
            } else {
                sig = s2;
            }
        }
        (((e + 16383) as u128) << 64) | u128::from(sig)
    } else {
        if round_up {
            sig = sig.saturating_add(1);
        }
        if sig == (1u64 << 63) {
            (1u128 << 64) | u128::from(sig)
        } else {
            u128::from(sig)
        }
    }
}

fn parse_hex_f80(s: &str) -> Result<u128, String> {
    let rest = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .ok_or_else(|| format!("invalid hex float `{s}`"))?;
    let (mant, exp_str) = match rest.find(['p', 'P']) {
        Some(idx) => (&rest[..idx], Some(&rest[idx + 1..])),
        None => (rest, None),
    };
    let (int_part, frac_part) = match mant.split_once('.') {
        Some((a, b)) => (a, b),
        None => (mant, ""),
    };
    if int_part.is_empty() && frac_part.is_empty() {
        return Err(format!("invalid hexadecimal floating constant `{s}`"));
    }
    let exp_val: i64 = match exp_str {
        Some(es) => {
            if let Ok(v) = es.parse::<i64>() {
                v
            } else if es.starts_with('-') {
                i64::MIN / 4
            } else {
                i64::MAX / 4
            }
        }
        None => 0,
    };
    let mut bits: Vec<bool> = Vec::with_capacity((int_part.len() + frac_part.len()) * 4);
    let mut msb_exp: Option<i64> = None;
    for (idx, b) in int_part.bytes().enumerate() {
        let d = hex_digit(b).ok_or_else(|| format!("invalid hex digit in `{s}`"))?;
        let base_e = 4 * ((int_part.len() - 1 - idx) as i64);
        for shift in (0..4).rev() {
            let bit = ((d >> shift) & 1) != 0;
            if msb_exp.is_none() {
                if bit {
                    msb_exp = Some(base_e + shift as i64);
                    bits.push(true);
                }
            } else {
                bits.push(bit);
            }
        }
    }
    for (idx, b) in frac_part.bytes().enumerate() {
        let d = hex_digit(b).ok_or_else(|| format!("invalid hex digit in `{s}`"))?;
        let base_e = -4 * ((idx + 1) as i64);
        for shift in (0..4).rev() {
            let bit = ((d >> shift) & 1) != 0;
            if msb_exp.is_none() {
                if bit {
                    msb_exp = Some(base_e + shift as i64);
                    bits.push(true);
                }
            } else {
                bits.push(bit);
            }
        }
    }
    let Some(first_e) = msb_exp else {
        return Ok(0);
    };
    let e = exp_val.saturating_add(first_e);
    if e > 16383 {
        return Ok(F80_INF);
    }
    if e < -16446 {
        return Ok(0);
    }
    let kept = if e >= -16382 {
        64usize
    } else {
        (64 - (-16382 - e)) as usize
    };
    let bit_at = |i: usize| -> bool { bits.get(i).copied().unwrap_or(false) };
    let any_from =
        |start: usize| -> bool { start < bits.len() && bits[start..].iter().any(|&b| b) };
    let mut sig: u64 = 0;
    for i in 0..kept {
        sig = (sig << 1) | u64::from(bit_at(i));
    }
    let round_bit = bit_at(kept);
    let sticky = any_from(kept + 1);
    let round_up = round_bit && (sticky || (sig & 1) == 1);
    Ok(finish_f80(e, sig, round_up))
}

#[derive(Clone)]
struct BigUint {
    limbs: Vec<u32>,
}

impl BigUint {
    fn from_u32(v: u32) -> Self {
        if v == 0 {
            Self { limbs: Vec::new() }
        } else {
            Self { limbs: vec![v] }
        }
    }

    fn trim(&mut self) {
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
    }

    fn is_zero(&self) -> bool {
        self.limbs.is_empty()
    }

    fn bit_len(&self) -> usize {
        match self.limbs.last() {
            None => 0,
            Some(&top) => (self.limbs.len() - 1) * 32 + (32 - top.leading_zeros() as usize),
        }
    }

    fn mul_add_u32(&mut self, mul: u32, add: u32) {
        let mut carry = u64::from(add);
        let m = u64::from(mul);
        for l in &mut self.limbs {
            let prod = u64::from(*l) * m + carry;
            *l = prod as u32;
            carry = prod >> 32;
        }
        if carry != 0 {
            self.limbs.push(carry as u32);
        }
        self.trim();
    }

    fn mul(&self, rhs: &Self) -> Self {
        if self.is_zero() || rhs.is_zero() {
            return Self { limbs: Vec::new() };
        }
        let mut out = vec![0u32; self.limbs.len() + rhs.limbs.len()];
        for (i, &a) in self.limbs.iter().enumerate() {
            let mut carry = 0u64;
            let av = u64::from(a);
            for (j, &b) in rhs.limbs.iter().enumerate() {
                let cur = u64::from(out[i + j]) + av * u64::from(b) + carry;
                out[i + j] = cur as u32;
                carry = cur >> 32;
            }
            if carry != 0 {
                out[i + rhs.limbs.len()] = out[i + rhs.limbs.len()].wrapping_add(carry as u32);
            }
        }
        let mut res = Self { limbs: out };
        res.trim();
        res
    }

    fn pow5(mut exp: u32) -> Self {
        let mut base = Self::from_u32(5);
        let mut acc = Self::from_u32(1);
        while exp > 0 {
            if (exp & 1) != 0 {
                acc = acc.mul(&base);
            }
            exp >>= 1;
            if exp > 0 {
                base = base.mul(&base);
            }
        }
        acc
    }

    fn shl_assign(&mut self, bits: usize) {
        if bits == 0 || self.is_zero() {
            return;
        }
        let words = bits / 32;
        let rem = bits % 32;
        if rem == 0 {
            self.limbs.splice(0..0, std::iter::repeat_n(0, words));
            return;
        }
        let mut new_limbs = vec![0u32; words + self.limbs.len() + 1];
        let mut carry = 0u32;
        for (i, &l) in self.limbs.iter().enumerate() {
            new_limbs[words + i] = (l << rem) | carry;
            carry = l >> (32 - rem);
        }
        new_limbs[words + self.limbs.len()] = carry;
        self.limbs = new_limbs;
        self.trim();
    }

    fn cmp_mag(&self, rhs: &Self) -> std::cmp::Ordering {
        if self.limbs.len() != rhs.limbs.len() {
            return self.limbs.len().cmp(&rhs.limbs.len());
        }
        for i in (0..self.limbs.len()).rev() {
            if self.limbs[i] != rhs.limbs[i] {
                return self.limbs[i].cmp(&rhs.limbs[i]);
            }
        }
        std::cmp::Ordering::Equal
    }

    fn sub_assign(&mut self, rhs: &Self) {
        let mut borrow = 0i64;
        for i in 0..self.limbs.len() {
            let a = i64::from(self.limbs[i]);
            let b = i64::from(rhs.limbs.get(i).copied().unwrap_or(0));
            let diff = a - b - borrow;
            if diff < 0 {
                self.limbs[i] = (diff + (1i64 << 32)) as u32;
                borrow = 1;
            } else {
                self.limbs[i] = diff as u32;
                borrow = 0;
            }
        }
        self.trim();
    }
}

fn parse_dec_f80(s: &str) -> Result<u128, String> {
    let (mant, exp_str) = match s.find(['e', 'E']) {
        Some(idx) => (&s[..idx], Some(&s[idx + 1..])),
        None => (s, None),
    };
    let (int_part, frac_part) = match mant.split_once('.') {
        Some((a, b)) => (a, b),
        None => (mant, ""),
    };
    let mut digits: Vec<u8> = Vec::with_capacity(int_part.len() + frac_part.len());
    for b in int_part.bytes().chain(frac_part.bytes()) {
        if !b.is_ascii_digit() {
            return Err(format!("invalid decimal floating literal `{s}`"));
        }
        digits.push(b);
    }
    let first_nz = digits.iter().position(|&b| b != b'0');
    let Some(start) = first_nz else {
        if let Some(es) = exp_str {
            let body = es
                .strip_prefix('+')
                .or_else(|| es.strip_prefix('-'))
                .unwrap_or(es);
            if body.is_empty() || !body.bytes().all(|b| b.is_ascii_digit()) {
                return Err(format!("invalid decimal floating literal `{s}`"));
            }
        }
        return Ok(0);
    };
    let parsed_exp: i64 = match exp_str {
        Some(es) => {
            if let Ok(v) = es.parse::<i64>() {
                v
            } else if es.starts_with('-') {
                return Ok(0);
            } else {
                return Ok(F80_INF);
            }
        }
        None => 0,
    };
    let last_nz = digits.iter().rposition(|&b| b != b'0').unwrap_or(start);
    let trimmed = &digits[start..=last_nz];
    let dropped_trailing = (digits.len() - 1 - last_nz) as i64;
    let exp10 = parsed_exp
        .saturating_sub(frac_part.len() as i64)
        .saturating_add(dropped_trailing);
    let l = trimmed.len() as i64;
    if l.saturating_add(exp10) > 4934 {
        return Ok(F80_INF);
    }
    if l.saturating_sub(1).saturating_add(exp10) < -4953 {
        return Ok(0);
    }

    let mut mant_big = BigUint::from_u32(0);
    for chunk in trimmed.chunks(9) {
        let mut mul = 1u32;
        let mut val = 0u32;
        for &b in chunk {
            mul *= 10;
            val = val * 10 + u32::from(b - b'0');
        }
        mant_big.mul_add_u32(mul, val);
    }

    let (mut num, mut den, bin_exp) = if exp10 >= 0 {
        let p5 = BigUint::pow5(exp10 as u32);
        (mant_big.mul(&p5), BigUint::from_u32(1), exp10)
    } else {
        let p5 = BigUint::pow5((-exp10) as u32);
        (mant_big, p5, exp10)
    };

    let diff = num.bit_len() as i64 - den.bit_len() as i64;
    if diff > 0 {
        den.shl_assign(diff as usize);
    } else if diff < 0 {
        num.shl_assign((-diff) as usize);
    }
    let mut e = bin_exp.saturating_add(diff);
    if num.cmp_mag(&den) == std::cmp::Ordering::Less {
        num.shl_assign(1);
        e -= 1;
    }
    if e > 16383 {
        return Ok(F80_INF);
    }
    if e < -16446 {
        return Ok(0);
    }
    if e == -16446 {
        return Ok(u128::from(num.cmp_mag(&den) == std::cmp::Ordering::Greater));
    }
    let keep_bits = if e >= -16382 {
        64usize
    } else {
        (64 - (-16382 - e)) as usize
    };
    let mut sig: u64 = 0;
    for i in 0..keep_bits {
        if num.cmp_mag(&den) != std::cmp::Ordering::Less {
            sig = (sig << 1) | 1;
            num.sub_assign(&den);
        } else {
            sig <<= 1;
        }
        if i + 1 < keep_bits {
            num.shl_assign(1);
        }
    }
    num.shl_assign(1);
    let round_up = match num.cmp_mag(&den) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Equal => (sig & 1) == 1,
        std::cmp::Ordering::Less => false,
    };
    Ok(finish_f80(e, sig, round_up))
}

enum F80Val {
    Zero(u128),
    Finite { sign: u128, exp: i64, sig: u64 },
    Inf(u128),
    Nan(u128),
}

fn unpack_f80(bits: u128) -> F80Val {
    let sign = bits & F80_SIGN_BIT;
    let biased = ((bits >> 64) & 0x7FFF) as i64;
    let mut sig = bits as u64;
    if biased == 0x7FFF {
        if (sig & ((1u64 << 63) - 1)) == 0 {
            F80Val::Inf(sign)
        } else {
            F80Val::Nan(bits | (1u128 << 62))
        }
    } else if biased == 0 {
        if sig == 0 {
            F80Val::Zero(sign)
        } else {
            let lz = sig.leading_zeros() as i64;
            sig <<= lz;
            F80Val::Finite {
                sign,
                exp: -16382 - lz,
                sig,
            }
        }
    } else if sig == 0 {
        F80Val::Zero(sign)
    } else {
        let lz = sig.leading_zeros() as i64;
        sig <<= lz;
        F80Val::Finite {
            sign,
            exp: biased - 16383 - lz,
            sig,
        }
    }
}

fn shr_u64_sticky(val: u64, shift: u32, mut guard: bool, mut sticky: bool) -> (u64, bool, bool) {
    if shift == 0 {
        (val, guard, sticky)
    } else if shift > 64 {
        (0, false, sticky || guard || val != 0)
    } else if shift == 64 {
        sticky |= guard || (val & ((1u64 << 63) - 1)) != 0;
        guard = (val >> 63) != 0;
        (0, guard, sticky)
    } else {
        let mask = (1u64 << (shift - 1)) - 1;
        sticky |= guard || (val & mask) != 0;
        guard = ((val >> (shift - 1)) & 1) != 0;
        (val >> shift, guard, sticky)
    }
}

fn round_pack_f80(
    sign: u128,
    mut exp: i64,
    mut sig: u64,
    mut guard: bool,
    mut sticky: bool,
) -> u128 {
    if sig == 0 && !guard && !sticky {
        return sign;
    }
    if exp < -16382 {
        let sh = (-16382 - exp) as u64;
        let shift = sh.min(65) as u32;
        (sig, guard, sticky) = shr_u64_sticky(sig, shift, guard, sticky);
        exp = -16382;
    }
    if guard && (sticky || (sig & 1) == 1) {
        let (s2, ov) = sig.overflowing_add(1);
        if ov {
            sig = 1u64 << 63;
            exp += 1;
        } else {
            sig = s2;
        }
    }
    if sig == 0 {
        return sign;
    }
    if exp > 16383 {
        return sign | F80_INF;
    }
    if exp == -16382 && (sig >> 63) == 0 {
        sign | u128::from(sig)
    } else {
        sign | (((exp + 16383) as u128) << 64) | u128::from(sig)
    }
}

fn f80_to_ieee_bits(bits: u128, exp_bits: u32, frac_bits: u32) -> u64 {
    let bias = (1i64 << (exp_bits - 1)) - 1;
    let inf_exp = (1u64 << exp_bits) - 1;
    let sign_shift = exp_bits + frac_bits;
    match unpack_f80(bits) {
        F80Val::Zero(s) => u64::from(s != 0) << sign_shift,
        F80Val::Inf(s) => (u64::from(s != 0) << sign_shift) | (inf_exp << frac_bits),
        F80Val::Nan(n) => {
            let s = u64::from((n & F80_SIGN_BIT) != 0) << sign_shift;
            let payload = ((n as u64) >> (63 - frac_bits)) & ((1u64 << frac_bits) - 1);
            s | (inf_exp << frac_bits) | (1u64 << (frac_bits - 1)) | payload
        }
        F80Val::Finite { sign, mut exp, sig } => {
            let s = u64::from(sign != 0) << sign_shift;
            let min_exp = 1 - bias;
            let base_shift = 63 - frac_bits;
            let (mut frac, guard, sticky) = if exp < min_exp {
                let extra = (min_exp - exp) as u64;
                let total_shift = (u64::from(base_shift) + extra).min(65) as u32;
                exp = min_exp - 1;
                shr_u64_sticky(sig, total_shift, false, false)
            } else {
                shr_u64_sticky(sig, base_shift, false, false)
            };
            if guard && (sticky || (frac & 1) == 1) {
                frac += 1;
                if exp >= min_exp && frac >= (2u64 << frac_bits) {
                    frac >>= 1;
                    exp += 1;
                } else if exp < min_exp && frac == (1u64 << frac_bits) {
                    exp = min_exp;
                }
            }
            if exp > bias {
                return s | (inf_exp << frac_bits);
            }
            if exp < min_exp {
                s | (frac & ((1u64 << frac_bits) - 1))
            } else {
                let biased = (exp + bias) as u64;
                s | (biased << frac_bits) | (frac & ((1u64 << frac_bits) - 1))
            }
        }
    }
}

/// Converts `x86_fp80` bits to `f64` with single IEEE-754 round-to-nearest-even rounding.
pub fn f80_to_f64(bits: u128) -> f64 {
    f64::from_bits(f80_to_ieee_bits(bits, 11, 52))
}

/// Converts `x86_fp80` bits to `f32` with single IEEE-754 round-to-nearest-even rounding.
pub fn f80_to_f32(bits: u128) -> f32 {
    f32::from_bits(f80_to_ieee_bits(bits, 8, 23) as u32)
}

/// Adds two `x86_fp80` values with 64-bit significand and round-to-nearest-even.
pub fn f80_add(a: u128, b: u128) -> u128 {
    match (unpack_f80(a), unpack_f80(b)) {
        (F80Val::Nan(n), _) | (_, F80Val::Nan(n)) => n,
        (F80Val::Inf(sa), F80Val::Inf(sb)) => {
            if sa == sb {
                sa | F80_INF
            } else {
                F80_QNAN
            }
        }
        (F80Val::Inf(s), _) | (_, F80Val::Inf(s)) => s | F80_INF,
        (F80Val::Zero(sa), F80Val::Zero(sb)) => sa & sb,
        (F80Val::Zero(_), _) => b,
        (_, F80Val::Zero(_)) => a,
        (
            F80Val::Finite {
                sign: sa,
                exp: ea,
                sig: ma,
            },
            F80Val::Finite {
                sign: sb,
                exp: eb,
                sig: mb,
            },
        ) => {
            let ((sign_big, mut exp, sig_big), (sign_sm, exp_sm, sig_sm)) = if (ea, ma) >= (eb, mb)
            {
                ((sa, ea, ma), (sb, eb, mb))
            } else {
                ((sb, eb, mb), (sa, ea, ma))
            };
            let raw_diff = exp - exp_sm;
            let diff = raw_diff.min(65) as u32;
            let (aligned_sm, guard, sticky) = shr_u64_sticky(sig_sm, diff, false, false);
            if sign_big == sign_sm {
                let sum = u128::from(sig_big) + u128::from(aligned_sm);
                if (sum >> 64) != 0 {
                    let g = (sum & 1) != 0;
                    let st = guard || sticky;
                    round_pack_f80(sign_big, exp + 1, (sum >> 1) as u64, g, st)
                } else {
                    round_pack_f80(sign_big, exp, sum as u64, guard, sticky)
                }
            } else if diff <= 64 {
                let big = u128::from(sig_big) << 64;
                let sm = u128::from(sig_sm) << (64 - diff);
                let mut d = big - sm;
                if d == 0 {
                    return 0;
                }
                while (d >> 127) == 0 && exp > -16382 {
                    d <<= 1;
                    exp -= 1;
                }
                let hi = (d >> 64) as u64;
                let g = ((d >> 63) & 1) != 0;
                let st = (d & ((1u128 << 63) - 1)) != 0;
                round_pack_f80(sign_big, exp, hi, g, st)
            } else if sig_big == (1u64 << 63) && raw_diff == 65 && sig_sm > (1u64 << 63) {
                round_pack_f80(sign_big, exp - 1, u64::MAX, false, false)
            } else {
                round_pack_f80(sign_big, exp, sig_big, false, false)
            }
        }
    }
}

/// Returns `true` if `bits` represents any non-zero `x86_fp80` value (including subnormals/Inf/NaN).
pub fn f80_is_nonzero(bits: u128) -> bool {
    (bits & ((1u128 << 79) - 1)) != 0
}

/// Truncates an `x86_fp80` value toward zero to `i128`, returning `None` on NaN/Inf/out-of-range.
pub fn f80_to_i128(bits: u128) -> Option<i128> {
    match unpack_f80(bits) {
        F80Val::Zero(_) => Some(0),
        F80Val::Inf(_) | F80Val::Nan(_) => None,
        F80Val::Finite { sign, exp, sig } => {
            if exp < 0 {
                return Some(0);
            }
            if exp > 127 {
                return None;
            }
            let mag = if exp <= 63 {
                u128::from(sig >> (63 - exp))
            } else {
                u128::from(sig) << (exp - 63)
            };
            if sign == 0 {
                (mag <= i128::MAX as u128).then_some(mag as i128)
            } else if mag == (1u128 << 127) {
                Some(i128::MIN)
            } else if mag < (1u128 << 127) {
                Some(-(mag as i128))
            } else {
                None
            }
        }
    }
}

/// Truncates an `x86_fp80` value toward zero to `u128`, returning `None` on NaN/Inf/out-of-range.
pub fn f80_to_u128(bits: u128) -> Option<u128> {
    match unpack_f80(bits) {
        F80Val::Zero(_) => Some(0),
        F80Val::Inf(_) | F80Val::Nan(_) => None,
        F80Val::Finite { sign, exp, sig } => {
            if exp < 0 {
                return Some(0);
            }
            if sign != 0 || exp > 127 {
                return None;
            }
            Some(if exp <= 63 {
                u128::from(sig >> (63 - exp))
            } else {
                u128::from(sig) << (exp - 63)
            })
        }
    }
}

/// Subtracts two `x86_fp80` values with 64-bit significand and round-to-nearest-even.
pub fn f80_sub(a: u128, b: u128) -> u128 {
    f80_add(a, b ^ F80_SIGN_BIT)
}

/// Multiplies two `x86_fp80` values with 64-bit significand and round-to-nearest-even.
pub fn f80_mul(a: u128, b: u128) -> u128 {
    match (unpack_f80(a), unpack_f80(b)) {
        (F80Val::Nan(n), _) | (_, F80Val::Nan(n)) => n,
        (F80Val::Inf(_), F80Val::Zero(_)) | (F80Val::Zero(_), F80Val::Inf(_)) => F80_QNAN,
        (F80Val::Inf(sa), F80Val::Inf(sb)) => (sa ^ sb) | F80_INF,
        (F80Val::Inf(sa), F80Val::Finite { sign: sb, .. })
        | (F80Val::Finite { sign: sb, .. }, F80Val::Inf(sa)) => (sa ^ sb) | F80_INF,
        (F80Val::Zero(sa), F80Val::Zero(sb)) => sa ^ sb,
        (F80Val::Zero(sa), F80Val::Finite { sign: sb, .. })
        | (F80Val::Finite { sign: sb, .. }, F80Val::Zero(sa)) => sa ^ sb,
        (
            F80Val::Finite {
                sign: sa,
                exp: ea,
                sig: ma,
            },
            F80Val::Finite {
                sign: sb,
                exp: eb,
                sig: mb,
            },
        ) => {
            let sign = sa ^ sb;
            let prod = u128::from(ma) * u128::from(mb);
            if (prod >> 127) != 0 {
                let hi = (prod >> 64) as u64;
                let guard = ((prod >> 63) & 1) != 0;
                let sticky = (prod & ((1u128 << 63) - 1)) != 0;
                round_pack_f80(sign, ea + eb + 1, hi, guard, sticky)
            } else {
                let hi = (prod >> 63) as u64;
                let guard = ((prod >> 62) & 1) != 0;
                let sticky = (prod & ((1u128 << 62) - 1)) != 0;
                round_pack_f80(sign, ea + eb, hi, guard, sticky)
            }
        }
    }
}

/// Divides two `x86_fp80` values with 64-bit significand and round-to-nearest-even.
pub fn f80_div(a: u128, b: u128) -> u128 {
    match (unpack_f80(a), unpack_f80(b)) {
        (F80Val::Nan(n), _) | (_, F80Val::Nan(n)) => n,
        (F80Val::Inf(_), F80Val::Inf(_)) | (F80Val::Zero(_), F80Val::Zero(_)) => F80_QNAN,
        (F80Val::Inf(sa), F80Val::Finite { sign: sb, .. })
        | (F80Val::Inf(sa), F80Val::Zero(sb)) => (sa ^ sb) | F80_INF,
        (F80Val::Finite { sign: sa, .. }, F80Val::Inf(sb))
        | (F80Val::Zero(sa), F80Val::Inf(sb)) => sa ^ sb,
        (F80Val::Finite { sign: sa, .. }, F80Val::Zero(sb)) => (sa ^ sb) | F80_INF,
        (F80Val::Zero(sa), F80Val::Finite { sign: sb, .. }) => sa ^ sb,
        (
            F80Val::Finite {
                sign: sa,
                exp: ea,
                sig: ma,
            },
            F80Val::Finite {
                sign: sb,
                exp: eb,
                sig: mb,
            },
        ) => {
            let sign = sa ^ sb;
            let mut exp = ea - eb;
            let mut rem = u128::from(ma);
            let den = u128::from(mb);
            if rem < den {
                rem <<= 1;
                exp -= 1;
            }
            let mut sig = 0u64;
            for _ in 0..64 {
                sig <<= 1;
                if rem >= den {
                    rem -= den;
                    sig |= 1;
                }
                rem <<= 1;
            }
            let guard = if rem >= den {
                rem -= den;
                true
            } else {
                false
            };
            let sticky = rem != 0;
            round_pack_f80(sign, exp, sig, guard, sticky)
        }
    }
}

fn hex_digit(b: u8) -> Option<u32> {
    match b {
        b'0'..=b'9' => Some(u32::from(b - b'0')),
        b'a'..=b'f' => Some(u32::from(b - b'a') + 10),
        b'A'..=b'F' => Some(u32::from(b - b'A') + 10),
        _ => None,
    }
}

fn split_string_prefix(raw: &str, quote: char) -> (StringPrefix, &str) {
    if let Some(rest) = raw.strip_prefix("u8") {
        if rest.starts_with(quote) {
            return (StringPrefix::U8, rest);
        }
    }
    if let Some(rest) = raw.strip_prefix('L') {
        if rest.starts_with(quote) {
            return (StringPrefix::L, rest);
        }
    }
    if let Some(rest) = raw.strip_prefix('u') {
        if rest.starts_with(quote) {
            return (StringPrefix::U16, rest);
        }
    }
    if let Some(rest) = raw.strip_prefix('U') {
        if rest.starts_with(quote) {
            return (StringPrefix::U32, rest);
        }
    }
    (StringPrefix::None, raw)
}

fn decode_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Result<u32, String> {
    let ch = chars
        .next()
        .ok_or_else(|| "unterminated escape sequence".to_owned())?;
    let val = match ch {
        'a' => 0x07,
        'b' => 0x08,
        'e' | 'E' => 0x1b,
        'f' => 0x0c,
        'n' => b'\n' as u32,
        'r' => b'\r' as u32,
        't' => b'\t' as u32,
        'v' => 0x0b,
        '\\' => b'\\' as u32,
        '\'' => b'\'' as u32,
        '"' => b'"' as u32,
        '?' => b'?' as u32,
        '0'..='7' => {
            let mut acc = (ch as u8 - b'0') as u32;
            for _ in 0..2 {
                if let Some(&next) = chars.peek() {
                    if ('0'..='7').contains(&next) {
                        acc = acc * 8 + (next as u8 - b'0') as u32;
                        let _ = chars.next();
                    } else {
                        break;
                    }
                }
            }
            acc
        }
        'x' => {
            let mut acc = 0u32;
            let mut count = 0usize;
            while let Some(&next) = chars.peek() {
                if let Some(d) = next.is_ascii().then(|| hex_digit(next as u8)).flatten() {
                    acc = acc.wrapping_mul(16).wrapping_add(d);
                    let _ = chars.next();
                    count += 1;
                } else {
                    break;
                }
            }
            if count == 0 {
                return Err("`\\x` used with no following hex digits".to_owned());
            }
            acc
        }
        'u' => decode_ucn(chars, 4)?,
        'U' => decode_ucn(chars, 8)?,
        other => other as u32,
    };
    Ok(val)
}

fn decode_ucn(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    digits: usize,
) -> Result<u32, String> {
    let mut acc = 0u32;
    for _ in 0..digits {
        let ch = chars
            .next()
            .ok_or_else(|| "incomplete universal character name".to_owned())?;
        let d = ch
            .is_ascii()
            .then(|| hex_digit(ch as u8))
            .flatten()
            .ok_or_else(|| format!("invalid hex digit `{ch}` in universal character name"))?;
        acc = (acc << 4) | d;
    }
    Ok(acc)
}

fn decode_char_literal(raw: &str) -> Result<CharLit, String> {
    let (prefix, rest) = split_string_prefix(raw, '\'');
    let inner = rest
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .ok_or_else(|| format!("malformed character literal `{raw}`"))?;
    if inner.is_empty() {
        return Err("empty character literal".to_owned());
    }
    let mut chars = inner.chars().peekable();
    let mut value = 0u32;
    let is_narrow = matches!(prefix, StringPrefix::None | StringPrefix::U8);
    let mask = if is_narrow {
        0xffu32
    } else if matches!(prefix, StringPrefix::U16) {
        0xffffu32
    } else {
        u32::MAX
    };
    while let Some(ch) = chars.next() {
        let unit = if ch == '\\' {
            decode_escape(&mut chars)?
        } else {
            ch as u32
        };
        if is_narrow {
            value = value.wrapping_shl(8) | (unit & mask);
        } else {
            value = unit & mask;
        }
    }
    Ok(CharLit { value, prefix })
}

fn decode_string_literal(raw: &str) -> Result<StringLit, String> {
    let (prefix, rest) = split_string_prefix(raw, '"');
    let inner = rest
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .ok_or_else(|| format!("malformed string literal `{raw}`"))?;
    if !inner.contains('\\') && inner.is_ascii() {
        return Ok(StringLit {
            bytes: inner.as_bytes().to_vec(),
            prefix,
        });
    }
    let mut chars = inner.chars().peekable();
    let mut bytes = Vec::with_capacity(inner.len());
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            let escaped = chars.peek().copied();
            let code = decode_escape(&mut chars)?;
            if matches!(escaped, Some('u' | 'U')) {
                if let Some(uc) = char::from_u32(code) {
                    let mut buf = [0u8; 4];
                    bytes.extend_from_slice(uc.encode_utf8(&mut buf).as_bytes());
                } else {
                    return Err(format!("invalid Unicode scalar value U+{code:04X}"));
                }
            } else {
                bytes.push((code & 0xff) as u8);
            }
        } else {
            let mut buf = [0u8; 4];
            bytes.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
        }
    }
    Ok(StringLit { bytes, prefix })
}

// ============================================================================
// AST definitions (monotonic IDs for O(1) side-table indexing in sema/lower)
// ============================================================================

/// Complete parsed translation unit and metadata counts for side-table sizing.
#[derive(Debug, Clone)]
pub struct TranslationUnit {
    pub decls: Vec<ExternalDecl>,
    pub expr_count: usize,
    pub decl_count: usize,
    pub type_name_count: usize,
    pub record_count: usize,
    pub record_pp_indices: Vec<usize>,
    pub enum_count: usize,
    /// Interned file paths referenced by [`CSpan`] nodes across this translation unit.
    pub files: FileTable,
    /// Per-`FileId` sorted `(byte_start, line, col)` entries captured from tokens for DWARF5.
    pub line_map: Vec<Vec<(u32, u32, u32)>>,
}

/// Result of parsing a C translation unit.
#[derive(Debug, Clone)]
pub struct ParsedUnit {
    pub tu: TranslationUnit,
    pub diagnostics: DiagnosticBag,
}

/// Top-level external declaration or directive event.
#[derive(Debug, Clone)]
pub enum ExternalDecl {
    FuncDef(Box<FuncDef>),
    Decl(Declaration),
    StaticAssert(StaticAssert),
    Asm(AsmStmt),
    PragmaVisibility(Option<VisibilityKind>),
    Empty(CSpan),
}

/// Parsed attribute (`__attribute__((name(args)))` or C23 `[[ns::name(args)]]`).
///
/// Leading/trailing `__` on GNU attribute names are normalized (e.g.
/// `__packed__` -> `"packed"`).
#[derive(Debug, Clone, PartialEq)]
pub struct CAttr {
    pub namespace: Option<String>,
    pub name: String,
    pub args: Vec<AttrArg>,
    pub span: CSpan,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AttrArg {
    Ident(String),
    Int(u128),
    Str(String),
    Expr(Expr),
}

/// Storage-class specifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageClass {
    Typedef,
    Extern,
    Static,
    ThreadLocal,
    Auto,
    Register,
    Constexpr,
}

/// Function specifier flags.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FuncSpecs {
    pub is_inline: bool,
    pub is_noreturn: bool,
}

/// Type qualifier bitflags.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TypeQualifiers {
    pub is_const: bool,
    pub is_volatile: bool,
    pub is_restrict: bool,
    pub is_atomic: bool,
}

/// `_Alignas(...)` / `alignas(...)` specifier.
#[derive(Debug, Clone, PartialEq)]
pub enum AlignSpec {
    Type(Box<TypeName>),
    Expr(Box<Expr>),
}

/// Declaration specifiers.
#[derive(Debug, Clone, PartialEq)]
pub struct DeclSpecs {
    pub storage: Vec<StorageClass>,
    pub type_specs: Vec<TypeSpec>,
    pub quals: TypeQualifiers,
    pub func_specs: FuncSpecs,
    pub aligns: Vec<AlignSpec>,
    pub attrs: Vec<CAttr>,
    pub span: CSpan,
}

/// Individual type specifier inside [`DeclSpecs`].
#[derive(Debug, Clone, PartialEq)]
pub enum TypeSpec {
    Void,
    Char,
    Short,
    Int,
    Long,
    Float,
    Double,
    Signed,
    Unsigned,
    Bool,
    Complex,
    Imaginary,
    Int128,
    Float16,
    Float32,
    Float64,
    Float128,
    Float32x,
    Float64x,
    Decimal32,
    Decimal64,
    Decimal128,
    AutoType,
    BitInt(Box<Expr>),
    AtomicType(Box<TypeName>),
    Typeof(Box<TypeofArg>, bool),
    Record(RecordDef),
    Enum(EnumDef),
    TypedefName(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum TypeofArg {
    Type(TypeName),
    Expr(Expr),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordKind {
    Struct,
    Union,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecordDef {
    pub record_id: usize,
    pub kind: RecordKind,
    pub tag: Option<String>,
    pub items: Option<Vec<RecordItem>>,
    pub attrs: Vec<CAttr>,
    pub span: CSpan,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RecordItem {
    Field(FieldDecl),
    StaticAssert(StaticAssert),
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldDecl {
    pub specs: DeclSpecs,
    pub declarators: Vec<FieldDeclarator>,
    pub attrs: Vec<CAttr>,
    pub span: CSpan,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldDeclarator {
    pub declarator: Option<Declarator>,
    pub bit_width: Option<Expr>,
    pub attrs: Vec<CAttr>,
    pub span: CSpan,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnumDef {
    pub enum_id: usize,
    pub tag: Option<String>,
    pub underlying: Option<Box<TypeName>>,
    pub variants: Option<Vec<EnumVariant>>,
    pub attrs: Vec<CAttr>,
    pub span: CSpan,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnumVariant {
    pub name: String,
    pub value: Option<Expr>,
    pub attrs: Vec<CAttr>,
    pub span: CSpan,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StaticAssert {
    pub cond: Box<Expr>,
    pub message: Option<StringLit>,
    pub span: CSpan,
}

/// Variable / typedef / prototype declaration.
#[derive(Debug, Clone, PartialEq)]
pub struct Declaration {
    pub decl_id: usize,
    pub specs: DeclSpecs,
    pub declarators: Vec<InitDeclarator>,
    pub span: CSpan,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InitDeclarator {
    pub declarator: Declarator,
    pub asm_label: Option<StringLit>,
    pub init: Option<Initializer>,
    pub attrs: Vec<CAttr>,
    pub span: CSpan,
}

/// Declarator holding its identifier name, identifier span, and derived chain.
///
/// The `derived` list is ordered inside-out (first element applies directly to
/// the base identifier, matching spiral reading order).
#[derive(Debug, Clone, PartialEq)]
pub struct Declarator {
    pub name: Option<String>,
    pub span: CSpan,
    pub derived: Vec<DerivedDecl>,
    pub attrs: Vec<CAttr>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DerivedDecl {
    Pointer(TypeQualifiers, Vec<CAttr>),
    Array(ArrayDecl),
    Func(ParamList),
    IdentList(Vec<(String, CSpan)>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ArrayDecl {
    pub quals: TypeQualifiers,
    pub is_static: bool,
    pub is_vla_star: bool,
    pub size: Option<Box<Expr>>,
    pub attrs: Vec<CAttr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParamList {
    pub params: Vec<ParamDecl>,
    pub variadic: bool,
    pub is_kr_empty: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParamDecl {
    pub specs: DeclSpecs,
    pub declarator: Option<Declarator>,
    pub attrs: Vec<CAttr>,
    pub span: CSpan,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TypeName {
    pub type_name_id: usize,
    pub specs: DeclSpecs,
    pub declarator: Option<Declarator>,
    pub span: CSpan,
}

/// Function definition (ANSI or K&R style).
#[derive(Debug, Clone, PartialEq)]
pub struct FuncDef {
    pub decl_id: usize,
    pub specs: DeclSpecs,
    pub declarator: Declarator,
    pub kr_decls: Vec<Declaration>,
    pub body: Stmt,
    pub span: CSpan,
}

/// Statements.
#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    Compound(Vec<BlockItem>, CSpan),
    Decl(Declaration),
    Expr(Option<Expr>, CSpan),
    If {
        cond: Expr,
        then_branch: Box<Stmt>,
        else_branch: Option<Box<Stmt>>,
        span: CSpan,
    },
    Switch {
        cond: Expr,
        body: Box<Stmt>,
        span: CSpan,
    },
    While {
        cond: Expr,
        body: Box<Stmt>,
        span: CSpan,
    },
    DoWhile {
        body: Box<Stmt>,
        cond: Expr,
        span: CSpan,
    },
    For {
        init: Option<Box<ForInit>>,
        cond: Option<Expr>,
        step: Option<Expr>,
        body: Box<Stmt>,
        span: CSpan,
    },
    Goto(String, CSpan),
    GotoExpr(Expr, CSpan),
    Continue(CSpan),
    Break(CSpan),
    Return(Option<Expr>, CSpan),
    Label(String, Vec<CAttr>, Box<Stmt>, CSpan),
    Case {
        low: Expr,
        high: Option<Expr>,
        stmt: Box<Stmt>,
        span: CSpan,
    },
    Default(Box<Stmt>, CSpan),
    Asm(AsmStmt),
    Error(CSpan),
}

#[derive(Debug, Clone, PartialEq)]
pub enum BlockItem {
    Decl(Declaration),
    StaticAssert(StaticAssert),
    LocalLabels(Vec<String>, CSpan),
    Stmt(Stmt),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ForInit {
    Decl(Declaration),
    Expr(Expr),
}

/// Initializers and designators.
#[derive(Debug, Clone, PartialEq)]
pub enum Initializer {
    Expr(Expr),
    List(Vec<InitItem>, CSpan),
}

#[derive(Debug, Clone, PartialEq)]
pub struct InitItem {
    pub designators: Vec<Designator>,
    pub init: Initializer,
    pub span: CSpan,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Designator {
    Field(String, CSpan),
    Index(Expr, CSpan),
    IndexRange(Expr, Expr, CSpan),
}

/// Expressions with monotonic `expr_id`.
#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub expr_id: usize,
    pub kind: ExprKind,
    pub span: CSpan,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    Ident(String),
    Int(IntLit),
    Float(FloatLit),
    Char(CharLit),
    Str(Vec<StringLit>),
    Bool(bool),
    Nullptr,
    LabelAddr(String),
    Paren(Box<Expr>),
    Binary(BinaryOp, Box<Expr>, Box<Expr>),
    Assign(AssignOp, Box<Expr>, Box<Expr>),
    Unary(UnaryOp, Box<Expr>),
    PostInc(Box<Expr>),
    PostDec(Box<Expr>),
    Conditional {
        cond: Box<Expr>,
        then_expr: Option<Box<Expr>>,
        else_expr: Box<Expr>,
    },
    Comma(Box<Expr>, Box<Expr>),
    Cast(Box<TypeName>, Box<Expr>),
    CompoundLiteral(Box<TypeName>, Box<Initializer>),
    Call(Box<Expr>, Vec<Expr>),
    Index(Box<Expr>, Box<Expr>),
    Member(Box<Expr>, String),
    PtrMember(Box<Expr>, String),
    SizeofExpr(Box<Expr>),
    SizeofType(Box<TypeName>),
    AlignofExpr(Box<Expr>),
    AlignofType(Box<TypeName>),
    Generic {
        controlling: Box<Expr>,
        assocs: Vec<GenericAssoc>,
    },
    StmtExpr(Vec<BlockItem>),
    VaArg(Box<Expr>, Box<TypeName>),
    BitCast(Box<TypeName>, Box<Expr>),
    Offsetof(Box<TypeName>, Vec<OffsetofStep>),
    TypesCompatibleP(Box<TypeName>, Box<TypeName>),
    ChooseExpr(Box<Expr>, Box<Expr>, Box<Expr>),
    Error,
}

#[derive(Debug, Clone, PartialEq)]
pub enum OffsetofStep {
    Field(String),
    Index(Expr),
}

#[derive(Debug, Clone, PartialEq)]
pub struct GenericAssoc {
    pub ty: Option<TypeName>,
    pub expr: Expr,
    pub span: CSpan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Mul,
    Div,
    Rem,
    Add,
    Sub,
    Shl,
    Shr,
    Lt,
    Gt,
    Le,
    Ge,
    Eq,
    Ne,
    BitAnd,
    BitXor,
    BitOr,
    LogAnd,
    LogOr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignOp {
    Assign,
    Mul,
    Div,
    Rem,
    Add,
    Sub,
    Shl,
    Shr,
    BitAnd,
    BitXor,
    BitOr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    PreInc,
    PreDec,
    AddrOf,
    Deref,
    Plus,
    Minus,
    BitNot,
    LogNot,
    RealPart,
    ImagPart,
}

/// GNU basic, extended, and `asm goto` statement.
#[derive(Debug, Clone, PartialEq)]
pub struct AsmStmt {
    pub is_volatile: bool,
    pub is_inline: bool,
    pub is_goto: bool,
    pub template: String,
    pub outputs: Vec<AsmOperand>,
    pub inputs: Vec<AsmOperand>,
    pub clobbers: Vec<String>,
    pub goto_labels: Vec<String>,
    pub span: CSpan,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AsmOperand {
    pub name: Option<String>,
    pub constraint: String,
    pub expr: Expr,
    pub span: CSpan,
}

// ============================================================================
// Convenience entry points
// ============================================================================

/// Lexes raw C source (via the PP lexer) into [`CToken`]s without macro expansion.
pub fn lex_c_source(file: &str, source: &str, standard: CStandard) -> (Vec<CToken>, DiagnosticBag) {
    let mut diags = DiagnosticBag::new(DiagnosticLimits::default());
    let file_arc: Arc<str> = Arc::from(normalize_path(file));
    let pp_tokens = lex_pp_tokens(&file_arc, source, &mut diags);
    let (toks, _, _) = convert_pp_tokens(&pp_tokens, standard, &mut diags);
    (toks, diags)
}

/// Preprocesses and parses a single in-memory C source file.
pub fn parse_c_source(
    file: &str,
    source: &str,
    target: TargetSpec,
    standard: CStandard,
) -> ParsedUnit {
    let cfg = PreprocConfig::new(target, standard);
    let pp = preprocess(file, source, &cfg, &MemoryHeaderProvider::default());
    let mut unit =
        parse_translation_unit_with_pragmas(&pp.tokens, &pp.pragma_visibilities, target, standard);
    let mut merged = pp.diagnostics;
    merged.merge(unit.diagnostics);
    unit.diagnostics = merged;
    unit
}

/// Parses already-preprocessed tokens with no pragma visibility events.
pub fn parse_preprocessed(
    pp_tokens: &[PpToken],
    target: TargetSpec,
    standard: CStandard,
) -> ParsedUnit {
    parse_translation_unit_with_pragmas(pp_tokens, &[], target, standard)
}

/// Owned convenience wrapper matching [`parse_preprocessed`].
pub fn parse_preprocessed_owned(
    pp_tokens: Vec<PpToken>,
    target: TargetSpec,
    standard: CStandard,
) -> ParsedUnit {
    parse_translation_unit_with_pragmas(&pp_tokens, &[], target, standard)
}

/// Preprocesses, parses, and semantically checks a single in-memory C source file.
pub fn parse_and_check(
    file: &str,
    source: &str,
    target: TargetSpec,
    standard: CStandard,
) -> CheckedUnit {
    let pp_cfg = PreprocConfig::new(target, standard);
    let pp = preprocess(file, source, &pp_cfg, &MemoryHeaderProvider::default());
    let mut parsed = parser::parse_translation_unit_with_pragmas_deferred_origins(
        &pp.tokens,
        &pp.pragma_visibilities,
        target,
        standard,
    );
    attach_macro_origins_from_tokens(&mut parsed.diagnostics, &pp.tokens);
    let mut cfg = CSemaConfig::new(target, standard);
    cfg.pragma_packs = pp.pragma_packs;
    let mut checked = check_parsed(&parsed, &cfg);
    attach_macro_origins_from_tokens(&mut checked.diagnostics, &pp.tokens);
    let mut merged = pp.diagnostics;
    merged.merge(parsed.diagnostics);
    merged.merge(checked.diagnostics);
    checked.diagnostics = merged;
    checked
}

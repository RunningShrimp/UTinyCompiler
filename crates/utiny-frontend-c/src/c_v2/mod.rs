//! C11/C23/GNU11 token model, literal decoder, macro-origin attachment, and AST.
//!
//! Purely `TargetSpec`-driven (`types.rs`), deterministic (`BTreeMap`/`BTreeSet`
//! only), and designed so downstream semantic analysis and SSA lowering index
//! AST nodes in O(1) via monotonic IDs stored on [`TranslationUnit`].

mod f80;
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

pub use f80::{
    f64_to_f80_bits, f80_add, f80_div, f80_is_nonzero, f80_mul, f80_sub, f80_to_f32, f80_to_f64,
    f80_to_i128, f80_to_u128, i128_to_f80_bits, u128_to_f80_bits,
};
use f80::{parse_dec_f80, parse_hex_f80, parse_hex_float};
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

pub(crate) fn hex_digit(b: u8) -> Option<u32> {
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

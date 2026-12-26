//! Python 3.12+ indentation-sensitive lexer (`SPEC-PY-001 AC-PY-02`).

use super::ast::Span;
use utiny_base::diagnostic::{Diagnostic, RelatedSpan, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::numerics::BigInt;

mod lex_number;
mod lex_punct;
mod run;
mod scan_bytes_body;
mod scan_str_body;
mod token_kind;
mod try_lex_string_or_prefix;

use lex_punct::radix_to_decimal;
pub use lex_punct::unescape_fstring_chunk;
use token_kind::{IndentStyle, Lexer};
pub use token_kind::{Token, TokenKind, lex, lex_fragment};

//! ISO C++20/23 Lexer with bounded error recovery (`SPEC-CPP-001`).

use std::ops::Range;
use utiny_core::diagnostic::{Diagnostic, SourceSpan};
use utiny_core::diagnostic_bag::DiagnosticBag;

mod lex_number_fn;
mod span;
mod tokenize_fn;
mod try_lex_raw_string_fn;

use lex_number_fn::lex_number;
pub use span::{IntSuffix, Span, Token, TokenKind};
use span::{match_keyword, syntax_err};
pub use tokenize_fn::tokenize;
use try_lex_raw_string_fn::{lex_char_lit, lex_string_lit, try_lex_raw_string};

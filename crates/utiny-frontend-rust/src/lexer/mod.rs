//! Rust 2024 Lexer with exact byte spans and macro-expansion provenance tracking.

use std::sync::Arc;
use utiny_core::diagnostic::{Diagnostic, SourceSpan};
use utiny_core::diagnostic_bag::DiagnosticBag;

mod is_ident_start_byte_fn;
mod lex_char_literal_fn;
mod lex_file_fn;
mod macro_origin;

use is_ident_start_byte_fn::{
    is_char_literal_start, is_ident_continue_byte, is_ident_start_byte, is_raw_string_start,
    lex_cooked_string, lex_raw_string,
};
use lex_char_literal_fn::{lex_char_literal, lex_number};
pub use lex_file_fn::lex_file;
pub use macro_origin::{MacroOrigin, Token, TokenKind, is_rust_keyword};

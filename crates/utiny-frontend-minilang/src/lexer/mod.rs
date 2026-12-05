//! Deterministic lexer and lightweight import scanner for `minilang/0.1`.

use std::ops::Range;
use utiny_core::diagnostic::{Diagnostic, SourceSpan};
use utiny_core::diagnostic_bag::DiagnosticBag;

mod lex_file_fn;
mod scan_imports_fn;
mod token_kind;

pub use lex_file_fn::lex_file;
pub use scan_imports_fn::scan_imports;
pub use token_kind::{Token, TokenKind};

mod body;

use std::collections::BTreeMap;
use std::ops::Range;
use utiny_core::diagnostic::{Diagnostic, RelatedSpan, SourceSpan};
use utiny_core::source::{CapturedFile, digest_bytes};
use utiny_frontend_spi::facts::{AnalysisFacts, EntityKind};
use utiny_frontend_spi::{BodyCache, CachedBody, LexCache, TokenSpans};
use utiny_ir::{CompareOp, I32Op, ProgramIr, ValueType};

mod c0_result;
mod expr;
mod parse_statement;
mod tokenize_fn;

use c0_result::{C0Result, FunctionDecl, Signature, Visibility};
pub use c0_result::{analyze_project, compile_project, compile_with_cache, lower_main};
use expr::{BinaryOp, Expr, Parameter, ProjectParser, Statement};
use parse_statement::{Token, cached_tokens, source_type_error};
use tokenize_fn::{binary_operator, is_keyword, syntax_error, tokenize};

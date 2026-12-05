mod integer;

use integer::Integer;
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::Path;
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult, RelatedSpan, SourceSpan};
use utiny_core::source::{CapturedFile, digest_bytes};
use utiny_frontend_spi::facts::{AnalysisFacts, EntityKind};
use utiny_frontend_spi::{BodyCache, CachedBody, LexCache, TokenSpans};
use utiny_ir::{
    BlockIr, CompareOp, FunctionIr, I32Op, Instruction, Overflow, ProgramIr, Terminator, ValueType,
};

mod emit_expression;
mod function;
mod lower_main_fn;
mod parse_call;
mod parse_loop_control;
mod token;
mod tokenize_fn;

use emit_expression::{fold_integer, source_error, syntax_error, type_name};
use lower_main_fn::related;
pub use lower_main_fn::{analyze_project, compile_project, compile_with_cache, lower_main};
use token::{Cursor, FunctionDecl, Token, cached_tokens, insert_semicolon};
use tokenize_fn::{
    BinaryOp, Expression, ExpressionKind, Local, LoopContext, Parser, binary_operator,
    is_identifier, tokenize,
};

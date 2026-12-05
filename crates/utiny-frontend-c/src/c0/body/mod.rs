use super::{BinaryOp, C0Result, Expr, FunctionDecl, Statement, Visibility, source_type_error};
use std::collections::BTreeMap;
use std::ops::Range;
use utiny_core::diagnostic::{RelatedSpan, SourceSpan};
use utiny_frontend_spi::facts::{AnalysisFacts, EntityKind};
use utiny_ir::{
    BlockIr, CompareOp, FunctionIr, I32Op, Instruction, Overflow, Terminator, ValueType,
};

mod checked;
mod loop_statement;
mod symbols;

use checked::related;
use symbols::{Local, Loop, Lowerer};
pub(super) use symbols::{Symbols, lower};

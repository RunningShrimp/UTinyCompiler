//! Multi-error type checker, poison cascade suppressor, `AnalysisFacts` emitter,
//! and `ModuleIrV2` lowerer for `minilang/0.1`.

use super::MINILANG_PROFILE;
use super::ast::{
    BinaryOp, BlockAst, CastTarget, Expr, ExprKind, FileAst, FnDecl, Item, Stmt, StructDecl,
    TypeRef, UnaryOp,
};
use super::parser::parse_file;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use utiny_core::diagnostic::{Diagnostic, RelatedSpan, SourceSpan, find_similar_name};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::serde_json::json;
use utiny_core::source::digest_bytes;
use utiny_frontend_spi::facts::{AnalysisFacts, EntityKind};
use utiny_frontend_spi::spi::{FrontendUnitOutput, UnitCompileContext};
use utiny_frontends_common::ScopeStack;
use utiny_ir::v2::{
    BlockIrV2, CastMode, CompareOpV2, ExportFunc, FloatOp, FloatWidth, FunctionIrV2, ImportFunc,
    InstructionV2, IntOp, IntWidth, MAX_BY_VALUE_AGGREGATE_BYTES, ModuleIrV2, NominalId,
    OverflowMode, StructFieldDef, TerminatorV2, TypeId, TypeKind, TypeTable, VerifiedModuleIrV2,
};

mod align_up_fn;
mod check_call_args;
mod check_unused_scope;
mod compile_module_fn;
mod emit_assign_mismatch;
mod emit_binop_error;
mod lower_binary;
mod lower_expr;
mod lower_int_lit;
mod lower_stmt;
mod module_env;
mod priv_struct_marker;

use align_up_fn::{FnLowerer, resolve_local_struct};
use check_call_args::{check_and_lower_fn, is_int_literal, stmt_span};
pub use compile_module_fn::compile_module;
use priv_struct_marker::{
    ExprResult, ImportedFnInfo, LocalFnInfo, LocalVar, MiniType, ModuleEnv, PRIV_STRUCT_MARKER,
    StructFieldInfo, StructInfo,
};

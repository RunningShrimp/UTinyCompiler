//! `rustc`-grade ownership / move / borrow / lifetime checker for `rust2024/0.1`
//! (NLL approximation via CFG liveness with bounded two-pass loop handling).

use super::ast::{Block, Expr, ExprKind, Pattern, PatternKind, Stmt, StmtKind, UnaryOp};
use super::sema::{err_span, span_key_pub};
use super::types::{Callee, CheckedCrate, FnDef, Ty};
use std::collections::{BTreeMap, BTreeSet};
use utiny_core::diagnostic::{Diagnostic, RelatedSpan, SourceSpan};
use utiny_core::diagnostic_bag::DiagnosticBag;

mod check_expr;
mod collect_free_paths_pub_fn;
mod declare_pattern;
mod declare_pattern_locals;
mod error_borrow_conflict;
mod place;
mod scopes_snapshot;

use collect_free_paths_pub_fn::collect_free_paths;
pub use collect_free_paths_pub_fn::collect_free_paths_pub;
pub use place::{BorrowCk, Place};
use place::{FlowState, Loan, MovedPart, RefOrigin};
pub use scopes_snapshot::Usage;

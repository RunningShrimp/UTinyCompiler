//! ISO C++20/23 expression checking: name binding, overload resolution,
//! conversions, operators, and virtual STL call recognition (`SPEC-CPP-001`).

use super::ast::{
    AssignOp, BinOp, CaptureDefault, CastKind, Expr, ExprKind, QualifiedName, Stmt, TemplateArg,
    UnaryOp,
};
use super::check::{Ck, substitute_tparam};
use super::lexer::{IntSuffix, Span};
use super::sema::{ConstVal, FreeFuncInfo, Sema, TemplateArgVal};
use super::types::CheckedStmt;
use super::types::{
    CheckedExpr, CheckedExprKind, CheckedLambda, CheckedParam, CppType, MethodInfo, StlCallOp,
    StlKind, ValueCat,
};
use std::collections::BTreeMap;

mod binary_numeric;
mod call;
mod call_fallback;
mod call_std;
mod ck;
mod ck_fill_defaults;
mod construct_value;
mod convert;
mod convert_recv_to_base;
mod field_of;
mod ident;
mod instantiate_func_template;
mod instantiate_generic_lambda;
mod lambda;
mod levenshtein_fn;
mod math_call2;
mod member_on;
mod new_expr;
mod overload_helpers;
mod post_incdec;
mod resolve_overload;
mod stl_member_call;
mod to_string_type;

pub(crate) use binary_numeric::OpKindRef;
use instantiate_generic_lambda::fty_elem;
use levenshtein_fn::{common_type, levenshtein};
use math_call2::{iter_elem_ty, pair_name};
pub(crate) use new_expr::conversion_rank_raw;
use new_expr::{collect_deduction, iter_elem_of_class};

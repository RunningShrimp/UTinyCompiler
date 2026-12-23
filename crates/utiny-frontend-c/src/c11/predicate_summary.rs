//! r18-c86: summaries of simple static-inline unary pointer predicates.
//!
//! A function is summarized only when its definition makes the semantics
//! mechanically obvious: a `static` function with one object-pointer
//! parameter, exactly `_Bool`/`bool` return type, and a body consisting of a
//! single `return <pure expression>;` over that parameter.  The expression
//! language is restricted to null tests, 64-bit pointer-representation
//! comparisons, `&&`/`||`/`!`, parentheses, `__builtin_expect`, and
//! bit-width-preserving casts.  Anything else yields no summary and callers
//! stay conservative.  The summary is derived from the function's own body,
//! never from its name.

use super::*;

mod expr_parse;
mod type_parse;

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub(crate) enum CmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl CmpOp {
    pub(crate) fn negate(self) -> Self {
        match self {
            Self::Eq => Self::Ne,
            Self::Ne => Self::Eq,
            Self::Lt => Self::Ge,
            Self::Le => Self::Gt,
            Self::Gt => Self::Le,
            Self::Ge => Self::Lt,
        }
    }

    fn flip(self) -> Self {
        match self {
            Self::Lt => Self::Gt,
            Self::Le => Self::Ge,
            Self::Gt => Self::Lt,
            Self::Ge => Self::Le,
            other => other,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub(crate) enum PredAtom {
    /// The pointer parameter is null.
    Null,
    /// Unsigned 64-bit comparison of the pointer parameter's representation.
    BitsCmp { op: CmpOp, value: u64 },
}

#[derive(Clone, Debug)]
pub(crate) enum PredFormula {
    Const(bool),
    Atom(PredAtom),
    Not(Box<PredFormula>),
    And(Box<PredFormula>, Box<PredFormula>),
    Or(Box<PredFormula>, Box<PredFormula>),
}

impl PredFormula {
    pub(crate) fn not(inner: Self) -> Self {
        match inner {
            Self::Const(v) => Self::Const(!v),
            Self::Not(x) => *x,
            other => Self::Not(Box::new(other)),
        }
    }

    pub(crate) fn and(lhs: Self, rhs: Self) -> Self {
        match (lhs, rhs) {
            (Self::Const(false), _) | (_, Self::Const(false)) => Self::Const(false),
            (Self::Const(true), r) => r,
            (l, Self::Const(true)) => l,
            (l, r) => Self::And(Box::new(l), Box::new(r)),
        }
    }

    pub(crate) fn or(lhs: Self, rhs: Self) -> Self {
        match (lhs, rhs) {
            (Self::Const(true), _) | (_, Self::Const(true)) => Self::Const(true),
            (Self::Const(false), r) => r,
            (l, Self::Const(false)) => l,
            (l, r) => Self::Or(Box::new(l), Box::new(r)),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct PredicateSummary {
    pub(crate) formula: PredFormula,
}

/// Installs summaries for all eligible definitions in the parsed TU.
/// Summaries are keyed by the actual definition's identifier; calls are only
/// summarized when the caller also resolves to a non-shadowed function.
pub(crate) fn install_predicate_summaries(defs: &[FunctionDecl], env: &mut C11TypeEnv) {
    let mut map = BTreeMap::new();
    for def in defs {
        if let Some(summary) = summarize_definition(def, env) {
            map.insert(def.signature.name.clone(), summary);
        }
    }
    env.predicate_summaries = map;
}

fn summarize_definition(def: &FunctionDecl, env: &C11TypeEnv) -> Option<PredicateSummary> {
    if !def.is_static || def.signature.is_variadic || def.params.len() != 1 {
        return None;
    }
    // Only `_Bool`/`bool` results have C's canonical 0/1 truth conversion.
    // Narrower or wider integer returns truncate/sign-extend the expression
    // and can invert its truth value.
    if !matches!(def.signature.return_type.strip_aligned(), C11Type::Bool) {
        return None;
    }
    let param = &def.params[0];
    if param.name.is_empty() || !param_quals_allowed(param) {
        return None;
    }
    let body = def.body.as_deref()?;
    if body.len() < 5 || !is_symbol(&body[0], "{") || !is_symbol(body.last()?, "}") {
        return None;
    }
    let inner = &body[1..body.len() - 1];
    if inner.len() < 3
        || !matches!(&inner[0].kind, TokenKind::Keyword(k) if k == "return")
        || !is_symbol(inner.last()?, ";")
    {
        return None;
    }
    let expr = &inner[1..inner.len() - 1];
    if expr.is_empty()
        || expr.iter().any(|t| {
            matches!(
                &t.kind,
                TokenKind::Symbol(s) if matches!(s.as_str(), ";" | "{" | "}")
            )
        })
    {
        return None;
    }
    let formula = expr_parse::parse_predicate_expr(expr, &param.name, env)?;
    Some(PredicateSummary { formula })
}

/// The parameter must be an object pointer whose own qualifiers and every
/// pointer level's pointee qualifiers are free of `volatile`/`_Atomic`.
/// Read-only `const` (e.g. swapfile's `const void *ptr`) remains eligible.
fn param_quals_allowed(param: &Parameter) -> bool {
    if param.quals.is_volatile || param.quals.is_atomic {
        return false;
    }
    fn pointer_clean(ty: &C11Type) -> bool {
        match ty.strip_aligned() {
            C11Type::Pointer { target, quals } => {
                !quals.is_volatile && !quals.is_atomic && pointer_clean(target)
            }
            _ => true,
        }
    }
    matches!(param.ty.strip_aligned(), C11Type::Pointer { .. }) && pointer_clean(&param.ty)
}

fn is_symbol(tok: &Token, want: &str) -> bool {
    matches!(&tok.kind, TokenKind::Symbol(s) if s == want)
}

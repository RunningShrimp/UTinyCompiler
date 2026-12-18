//! Static type inference for `sizeof(...)` operands and lvalue classification,
//! split out of `eval_sizeof_expr.rs` to keep that dispatcher within budget.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Best-effort compile-time type of an expression without lowering it.
    /// Locals (including file-scope names surfaced as function locals) are
    /// resolved through `find_local`; compound forms recurse structurally.
    pub(super) fn expr_static_ty(&self, e: &Expr) -> Option<C11Type> {
        match e {
            Expr::Var(name, _) => self.find_local(name).map(|l| l.ty),
            Expr::Field(obj, fname, _) => match self.expr_static_ty(obj)? {
                C11Type::Struct(sid) => self.env.structs[sid]
                    .fields
                    .iter()
                    .find(|f| f.name == *fname)
                    .map(|f| f.ty.clone()),
                C11Type::Union(uid) => self.env.unions[uid]
                    .fields
                    .iter()
                    .find(|(n, _)| n == fname)
                    .map(|(_, t)| t.clone()),
                _ => None,
            },
            Expr::Arrow(ptr, fname, _) => match self.expr_static_ty(ptr)? {
                C11Type::Pointer { target, .. } => match *target {
                    C11Type::Struct(sid) => self.env.structs[sid]
                        .fields
                        .iter()
                        .find(|f| f.name == *fname)
                        .map(|f| f.ty.clone()),
                    C11Type::Union(uid) => self.env.unions[uid]
                        .fields
                        .iter()
                        .find(|(n, _)| n == fname)
                        .map(|(_, t)| t.clone()),
                    _ => None,
                },
                _ => None,
            },
            Expr::Deref(ptr, _) => match self.expr_static_ty(ptr)? {
                C11Type::Pointer { target, .. } => Some(*target),
                _ => None,
            },
            Expr::Index(base, _, _) => match self.expr_static_ty(base)? {
                C11Type::Array(elem, _)
                | C11Type::IncompleteArray(elem)
                | C11Type::Pointer { target: elem, .. } => Some(*elem),
                _ => None,
            },
            _ => None,
        }
    }
}

//! Static type inference for `sizeof(...)` operands and lvalue classification,
//! split out of `eval_sizeof_expr.rs` to keep that dispatcher within budget.

use super::*;

/// Flexible array members live in `flex_member` instead of the field list;
/// their declared shape is the zero-length array type (C11 6.7.2.1p18), which
/// `sizeof(*(p)->member)` / `typeof(p->member)` must still see (W5-C: the
/// kernel struct_size/__must_be_array chains).
fn flex_field_array_ty(env: &C11TypeEnv, sid: usize, name: &str) -> Option<C11Type> {
    let (flex_name, fty, _) = env.structs[sid].flex_member.as_ref()?;
    if flex_name != name {
        return None;
    }
    Some(match fty {
        C11Type::Array(..) => fty.clone(),
        other => C11Type::Array(Box::new(other.clone()), 0),
    })
}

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
                    .map(|f| f.ty.clone())
                    .or_else(|| flex_field_array_ty(self.env, sid, fname)),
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
                        .map(|f| f.ty.clone())
                        .or_else(|| flex_field_array_ty(self.env, sid, fname)),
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
            // An explicit cast has a known result type without lowering the
            // operand (`((struct C *)p)->cap`, kernel typeof chains).
            Expr::Cast(ty, _, _) => Some(ty.clone()),
            // `&lvalue` yields a pointer to the statically known object type
            // (`(&boot_cpu_data)->x86_capability`, the boot_cpu_has macro
            // expansion), so `sizeof`/lvalue classification see the same
            // member-array type the value path decays from.
            Expr::AddrOf(inner, _) => {
                let ty = self.expr_static_ty(inner)?;
                Some(C11Type::Pointer {
                    target: Box::new(ty),
                    quals: Qualifiers::default(),
                })
            }
            // A call's result type is the callee's declared return type
            // (`(getp())->cap`); the typeof(expr) path already resolves
            // function types through `fn_signatures`.
            Expr::Call(callee, _, _) => match callee.as_ref() {
                Expr::Var(name, _) => match self.env.fn_signatures.get(name)? {
                    C11Type::FuncPtr { return_type, .. } => Some((**return_type).clone()),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        }
    }
}

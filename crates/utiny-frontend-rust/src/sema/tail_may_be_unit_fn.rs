use super::*;

/// Whether a block-tail expression is unit-shaped (`if` without `else`, loops),
/// in which case a non-unit `expected` must surface as E-RUST-MISSING-RETURN.
pub(super) fn tail_may_be_unit(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::If { else_branch, .. } | ExprKind::IfLet { else_branch, .. } => {
            else_branch.is_none()
        }
        ExprKind::Loop { .. }
        | ExprKind::While { .. }
        | ExprKind::WhileLet { .. }
        | ExprKind::For { .. } => true,
        ExprKind::Block { block, .. } => match &block.tail {
            Some(t) => tail_may_be_unit(t),
            None => true,
        },
        _ => false,
    }
}

pub(crate) fn peel_refs_ty(ty: &Ty) -> Ty {
    let mut cur = ty.clone();
    loop {
        match cur {
            Ty::Ref { inner, .. } => cur = (*inner).clone(),
            _ => return cur,
        }
    }
}

/// Views an argument type through an unsizing coercion so generic inference can
/// bind parameters: `&Vec<T>` as `&[T]`, `&[T; N]` as `&[T]`, `&String` as `&str`.
pub(super) fn coerce_view(declared: &Ty, got: &Ty) -> Option<Ty> {
    let (
        Ty::Ref { inner: di, .. },
        Ty::Ref {
            mutable, inner: gi, ..
        },
    ) = (declared, got)
    else {
        return None;
    };
    let viewed = match (di.as_ref(), gi.as_ref()) {
        (Ty::Slice(_), Ty::Vec(e)) => Ty::Slice(e.clone()),
        (Ty::Slice(_), Ty::Array { elem, .. }) => Ty::Slice(elem.clone()),
        (Ty::Str, Ty::String) => Ty::Str,
        _ => return None,
    };
    Some(Ty::Ref {
        mutable: *mutable,
        lifetime: None,
        inner: Box::new(viewed),
    })
}

/// Collects inferred generic bindings from a (declared, actual) type pair.
pub fn collect_infer_bindings(
    declared: &Ty,
    actual: &Ty,
    params: &[String],
    out: &mut BTreeMap<String, Ty>,
) {
    match (declared, actual) {
        (Ty::TypeParam(name), a) if params.contains(name) => {
            out.entry(name.clone()).or_insert_with(|| a.clone());
        }
        (Ty::Ref { inner: d, .. }, Ty::Ref { inner: a, .. }) => {
            collect_infer_bindings(d, a, params, out);
        }
        (Ty::Vec(d), Ty::Vec(a))
        | (Ty::Box(d), Ty::Box(a))
        | (Ty::Rc(d), Ty::Rc(a))
        | (Ty::RefCell(d), Ty::RefCell(a))
        | (Ty::Option(d), Ty::Option(a))
        | (Ty::Slice(d), Ty::Slice(a)) => collect_infer_bindings(d, a, params, out),
        (Ty::Vec(d), Ty::Slice(a)) => collect_infer_bindings(d, a, params, out),
        (Ty::Result(d1, d2), Ty::Result(a1, a2)) => {
            collect_infer_bindings(d1, a1, params, out);
            collect_infer_bindings(d2, a2, params, out);
        }
        (Ty::BTreeMap(d1, d2), Ty::BTreeMap(a1, a2))
        | (Ty::HashMap(d1, d2), Ty::HashMap(a1, a2)) => {
            collect_infer_bindings(d1, a1, params, out);
            collect_infer_bindings(d2, a2, params, out);
        }
        (Ty::Tuple(d), Ty::Tuple(a)) => {
            for (x, y) in d.iter().zip(a) {
                collect_infer_bindings(x, y, params, out);
            }
        }
        (Ty::Struct { id: d1, args: a1 }, Ty::Struct { id: d2, args: a2 }) if d1 == d2 => {
            for (x, y) in a1.iter().zip(a2) {
                collect_infer_bindings(x, y, params, out);
            }
        }
        (Ty::Enum { id: d1, args: a1 }, Ty::Enum { id: d2, args: a2 }) if d1 == d2 => {
            for (x, y) in a1.iter().zip(a2) {
                collect_infer_bindings(x, y, params, out);
            }
        }
        (Ty::Array { elem: d, .. }, Ty::Array { elem: a, .. } | Ty::Slice(a)) => {
            collect_infer_bindings(d, a, params, out);
        }
        _ => {}
    }
}

pub(super) fn cast_allowed(from: &Ty, to: &Ty) -> bool {
    let f = from.resolve_defaults().strip_lifetimes();
    let t = to.strip_lifetimes();
    match (&f, &t) {
        (a, b) if a.is_numeric() && b.is_numeric() => true,
        (Ty::Char, b) if b.is_int() => true,
        (Ty::Bool, b) if b.is_int() => true,
        (a, Ty::Char) if a.is_int() => true,
        (Ty::Enum { .. }, b) if b.is_int() => true,
        _ => false,
    }
}

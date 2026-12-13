use super::*;

// ============================================================================
// Call-resolution shared helpers ([over.match.best], generic-lambda calls)
// ============================================================================

/// [expr.call]: a call whose return type is a reference is an lvalue.
pub(crate) fn call_result_cat(ret: &CppType) -> ValueCat {
    if matches!(ret, CppType::LValueRef { .. } | CppType::RValueRef { .. }) {
        ValueCat::LValue
    } else {
        ValueCat::PRValue
    }
}

/// [over.match.funcs]: the implicit object parameter carries the receiver's
/// const qualification — a const lvalue receiver prefers the const overload;
/// an rvalue (or non-const lvalue) receiver prefers the non-const one.
pub(crate) fn tie_break_by_recv_const(
    top: &mut Vec<MethodInfo>,
    recv_cat: ValueCat,
    recv_const: bool,
) {
    if top.len() < 2 {
        return;
    }
    let want_const = recv_const && matches!(recv_cat, ValueCat::LValue);
    let pref: Vec<MethodInfo> = top
        .iter()
        .filter(|m| m.is_const == want_const)
        .cloned()
        .collect();
    if pref.len() == 1 {
        *top = pref;
    }
}

/// RelatedSpan list for ambiguous-candidate diagnostics.
pub(crate) fn related_candidates(
    file: &str,
    ms: &[MethodInfo],
    prefix: &str,
) -> Vec<utiny_core::diagnostic::RelatedSpan> {
    ms.iter()
        .map(|m| {
            utiny_core::diagnostic::RelatedSpan::new(
                file.to_owned(),
                m.span.start,
                m.span.end,
                format!("{prefix}{}", m.display_sig),
            )
        })
        .collect()
}

/// StrLit actual participating in char-pointer parameter matching
/// (C++ [conv.array]/[lex.string]: a string literal decays to a pointer to
/// its char element type). Shared with the member-call path.
pub(crate) fn is_strlit_to_char_pointer(a: &CheckedExpr, param: &CppType) -> bool {
    matches!(a.kind, CheckedExprKind::StrLit(_))
        && matches!(param, CppType::Pointer { pointee, .. } if matches!(**pointee, CppType::Char))
}

/// Array argument decaying to a pointer-to-element parameter
/// (C++ [conv.array]/[temp.deduct.call]): rank-2 decay like string literals.
pub(crate) fn is_array_to_pointer_param(a: &CheckedExpr, param: &CppType) -> bool {
    if let CppType::Array { elem, .. } = &a.ty {
        matches!(param, CppType::Pointer { pointee, .. } if **pointee == **elem)
    } else {
        false
    }
}

/// Build "not viable" related spans for a rejected-candidate list (shared by
/// free-function and member overload resolution).
pub(crate) fn not_viable_related<
    'a,
    I: Iterator<Item = (&'a ::std::ops::Range<usize>, &'a str, &'a str)>,
>(
    file: &str,
    rejected: I,
) -> Vec<utiny_core::diagnostic::RelatedSpan> {
    rejected
        .map(|(span, sig, why)| {
            utiny_core::diagnostic::RelatedSpan::new(
                file.to_owned(),
                span.start,
                span.end,
                format!("not viable: {sig} — {why}"),
            )
        })
        .collect()
}

impl<'s, 'a> Ck<'s, 'a> {
    /// Generic-lambda call monomorphization ([expr.call]): a call through a
    /// generic closure instantiates it with the concrete argument types and
    /// calls the fresh instance. `None` = not a generic lambda call.
    pub(crate) fn monomorphize_generic_lambda_call(
        &mut self,
        ce: &CheckedExpr,
        checked: &[CheckedExpr],
        span: &Span,
    ) -> Option<CheckedExpr> {
        let gid = match &ce.kind {
            CheckedExprKind::MakeLambda { lambda_id, .. } => Some(*lambda_id),
            CheckedExprKind::Var(n) => self.generic_lambda_vars.get(n).copied(),
            _ => None,
        };
        let gid = gid?;
        if !self.s.generic_lambdas.contains_key(&gid) {
            return None;
        }
        let arg_tys: Vec<CppType> = checked.iter().map(|a| a.ty.clone()).collect();
        let new_id = self.instantiate_generic_lambda(gid, &arg_tys, span);
        let inst = self
            .lambdas
            .iter()
            .find(|l| l.id == new_id)
            .cloned()
            .expect("instantiated lambda");
        let caps = inst.captures.clone();
        let ptys: Vec<CppType> = inst.params.iter().map(|p| p.ty.clone()).collect();
        let rt = inst.ret_type.clone();
        let conv: Vec<CheckedExpr> = checked
            .iter()
            .zip(ptys.iter())
            .map(|(a, p)| self.convert(a.clone(), p, span))
            .collect();
        let callee = CheckedExpr {
            kind: CheckedExprKind::MakeLambda {
                lambda_id: new_id,
                captures: caps,
            },
            ty: CppType::Closure {
                id: new_id,
                params: ptys,
                ret: Box::new(rt.clone()),
            },
            cat: ValueCat::PRValue,
            span: span.clone(),
        };
        Some(CheckedExpr {
            kind: CheckedExprKind::CallIndirect {
                callee: Box::new(callee),
                args: conv,
            },
            ty: rt,
            cat: ValueCat::PRValue,
            span: span.clone(),
        })
    }
}

use super::*;

// ============================================================================
// Overload-resolution shared helpers ([over.match.best])
// ============================================================================

/// [expr.call]: a call whose return type is a reference is an lvalue.
pub(crate) fn call_result_cat(ret: &CppType) -> ValueCat {
    if matches!(ret, CppType::LValueRef { .. } | CppType::RValueRef { .. }) {
        ValueCat::LValue
    } else {
        ValueCat::PRValue
    }
}

/// receiver prefers the non-const candidate and vice versa).
pub(crate) fn tie_break_by_recv_const(top: &mut Vec<MethodInfo>, recv_cat: ValueCat) {
    if top.len() < 2 {
        return;
    }
    let want_const = !matches!(recv_cat, ValueCat::LValue);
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

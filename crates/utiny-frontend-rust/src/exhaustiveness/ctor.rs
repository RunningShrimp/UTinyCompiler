use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Ctor {
    Bool(bool),
    IntRange(i128, i128),
    CharRange(u32, u32),
    Tuple(usize),
    Struct(StructId),
    EnumVariant { enum_id: EnumId, var_idx: usize },
    OptionNone,
    OptionSome,
    ResultOk,
    ResultErr,
    OpaqueLit,
}

#[derive(Debug, Clone)]
pub(super) enum Pat {
    Wild,
    Ctor { ctor: Ctor, fields: Vec<Pat> },
}

#[derive(Debug, Clone)]
pub(super) struct MatrixRow {
    pub(super) pats: Vec<Pat>,
    pub(super) arm_span: SourceSpan,
}

pub fn check_match_exhaustiveness(
    prog: &CheckedCrate,
    scrutinee_ty: &Ty,
    scrutinee_span: &SourceSpan,
    arms: &[MatchArm],
    bag: &mut DiagnosticBag,
) {
    let base_ty = peel_refs(scrutinee_ty);
    if matches!(base_ty, Ty::Error | Ty::Infer | Ty::Never) {
        return;
    }

    let mut matrix: Vec<MatrixRow> = Vec::new();
    for arm in arms {
        let expanded = lower_pattern(&arm.pat, &base_ty, prog);
        let mut any_useful = false;
        for row_pat in &expanded {
            if is_useful(
                &matrix,
                std::slice::from_ref(row_pat),
                std::slice::from_ref(&base_ty),
                prog,
            ) {
                any_useful = true;
                break;
            }
        }
        if !any_useful {
            let mut diag = Diagnostic::warning_with_span(
                "W-RUST-UNREACHABLE-PATTERN",
                "type_check",
                "unreachable pattern: covered by earlier match arms",
                arm.pat.span.clone(),
                "remove the redundant match arm or reorder patterns",
            );
            if let Some(cover) = matrix.last() {
                diag.related.push(RelatedSpan::new(
                    cover.arm_span.file.clone(),
                    cover.arm_span.start,
                    cover.arm_span.end,
                    "matches any value before this arm",
                ));
            }
            bag.push_boxed(diag);
        }

        // Only UNGUARDED arms contribute to exhaustiveness coverage!
        if arm.guard.is_none() {
            for row_pat in expanded {
                matrix.push(MatrixRow {
                    pats: vec![row_pat],
                    arm_span: arm.pat.span.clone(),
                });
            }
        }
    }

    let witnesses = find_missing_witnesses(&matrix, std::slice::from_ref(&base_ty), prog);
    if !witnesses.is_empty() {
        let mut formatted = Vec::new();
        let mut seen = BTreeSet::new();
        for w in witnesses {
            if let Some(first) = w.into_iter().next() {
                if seen.insert(first.clone()) {
                    formatted.push(format!("`{first}`"));
                }
            }
        }
        if formatted.is_empty() {
            formatted.push("`_`".to_owned());
        }
        let mut diag = Diagnostic::user_source_with_span(
            "E-RUST-NON-EXHAUSTIVE-MATCH",
            "type_check",
            format!(
                "non-exhaustive patterns: {} not covered",
                formatted.join(", ")
            ),
            scrutinee_span.clone(),
            format!(
                "add match arm(s) for {} or add a `_ => ...` fallback",
                formatted.join(", ")
            ),
        );
        if let Ty::Enum { id, .. } = &base_ty {
            if let Some(edef) = prog.enums.get(*id) {
                diag.related.push(RelatedSpan::new(
                    edef.span.file.clone(),
                    edef.span.start,
                    edef.span.end,
                    format!("enum `{}` defined here", edef.name),
                ));
            }
        }
        bag.push_boxed(diag);
    }
}

pub(super) fn peel_refs(ty: &Ty) -> Ty {
    let mut cur = ty.resolve_defaults().strip_lifetimes();
    while let Ty::Ref { inner, .. } = cur {
        cur = (*inner).clone();
    }
    cur
}

//! Maranget-style Static Exhaustiveness Matrix & Unreachable Pattern Checker (`SPEC-RUST-001` AC-RUST-03).

use super::ast::{LitExpr, MatchArm, Pattern, PatternKind};
use super::types::{CheckedCrate, EnumId, IntKind, StructId, Ty, make_subst};
use std::collections::BTreeSet;
use utiny_base::diagnostic::{Diagnostic, RelatedSpan, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;

// --- ctor ---
#[derive(Debug, Clone, PartialEq, Eq)]
enum Ctor {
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
enum Pat {
    Wild,
    Ctor { ctor: Ctor, fields: Vec<Pat> },
}

#[derive(Debug, Clone)]
struct MatrixRow {
    pats: Vec<Pat>,
    arm_span: SourceSpan,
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

fn peel_refs(ty: &Ty) -> Ty {
    let mut cur = ty.resolve_defaults().strip_lifetimes();
    while let Ty::Ref { inner, .. } = cur {
        cur = (*inner).clone();
    }
    cur
}

// --- is_useful_fn ---
fn is_useful(matrix: &[MatrixRow], pat_vec: &[Pat], tys: &[Ty], prog: &CheckedCrate) -> bool {
    if pat_vec.is_empty() || tys.is_empty() {
        return matrix.is_empty();
    }
    let head = &pat_vec[0];
    let head_ty = peel_refs(&tys[0]);
    let rest_pat = &pat_vec[1..];
    let rest_tys = &tys[1..];

    match head {
        Pat::Ctor { ctor, fields } => {
            if matches!(ctor, Ctor::IntRange(_, _) | Ctor::CharRange(_, _)) {
                // Check if this range is completely covered by prior wildcards or union of ranges
                if matrix
                    .iter()
                    .any(|r| matches!(r.pats.first(), Some(Pat::Wild)))
                {
                    let def = default_matrix(matrix);
                    return is_useful(&def, rest_pat, rest_tys, prog);
                }
                if let Ctor::IntRange(lo, hi) = *ctor {
                    let prior: Vec<(i128, i128)> = matrix
                        .iter()
                        .filter_map(|r| match r.pats.first() {
                            Some(Pat::Ctor {
                                ctor: Ctor::IntRange(a, b),
                                ..
                            }) => Some((*a, *b)),
                            _ => None,
                        })
                        .collect();
                    return !range_fully_covered(lo, hi, &prior);
                }
                if let Ctor::CharRange(lo, hi) = *ctor {
                    let prior: Vec<(i128, i128)> = matrix
                        .iter()
                        .filter_map(|r| match r.pats.first() {
                            Some(Pat::Ctor {
                                ctor: Ctor::CharRange(a, b),
                                ..
                            }) => Some((i128::from(*a), i128::from(*b))),
                            _ => None,
                        })
                        .collect();
                    return !range_fully_covered(i128::from(lo), i128::from(hi), &prior);
                }
                return true;
            }
            let arity = fields.len();
            let spec = specialize_matrix(matrix, ctor, arity);
            let field_tys = all_ctors_for_type(&head_ty, prog)
                .and_then(|all| all.into_iter().find(|(c, _)| c == ctor).map(|(_, ft)| ft))
                .unwrap_or_else(|| vec![Ty::Infer; arity]);
            let mut next_pat = fields.clone();
            next_pat.extend_from_slice(rest_pat);
            let mut next_tys = field_tys;
            next_tys.extend_from_slice(rest_tys);
            is_useful(&spec, &next_pat, &next_tys, prog)
        }
        Pat::Wild => {
            if let Some(all_ctors) = all_ctors_for_type(&head_ty, prog) {
                for (ctor, ftys) in all_ctors {
                    let arity = ftys.len();
                    let spec = specialize_matrix(matrix, &ctor, arity);
                    let mut next_pat = vec![Pat::Wild; arity];
                    next_pat.extend_from_slice(rest_pat);
                    let mut next_tys = ftys;
                    next_tys.extend_from_slice(rest_tys);
                    if is_useful(&spec, &next_pat, &next_tys, prog) {
                        return true;
                    }
                }
                false
            } else {
                // Infinite / numeric domain: check if all values are already covered
                if matrix
                    .iter()
                    .any(|r| matches!(r.pats.first(), Some(Pat::Wild)))
                {
                    let def = default_matrix(matrix);
                    return is_useful(&def, rest_pat, rest_tys, prog);
                }
                if let Ty::Int(kind) = head_ty {
                    let prior: Vec<(i128, i128)> = matrix
                        .iter()
                        .filter_map(|r| match r.pats.first() {
                            Some(Pat::Ctor {
                                ctor: Ctor::IntRange(a, b),
                                ..
                            }) => Some((*a, *b)),
                            _ => None,
                        })
                        .collect();
                    if range_fully_covered(kind.min_value(), kind.max_value(), &prior) {
                        return false;
                    }
                }
                true
            }
        }
    }
}

fn find_missing_witnesses(
    matrix: &[MatrixRow],
    tys: &[Ty],
    prog: &CheckedCrate,
) -> Vec<Vec<String>> {
    if tys.is_empty() {
        return if matrix.is_empty() {
            vec![Vec::new()]
        } else {
            Vec::new()
        };
    }
    let head_ty = peel_refs(&tys[0]);
    let rest_tys = &tys[1..];

    if let Some(all_ctors) = all_ctors_for_type(&head_ty, prog) {
        let has_wild = matrix
            .iter()
            .any(|r| matches!(r.pats.first(), Some(Pat::Wild)));
        let mut out = Vec::new();
        for (ctor, ftys) in all_ctors {
            let present = matrix
                .iter()
                .any(|r| matches!(r.pats.first(), Some(Pat::Ctor { ctor: rc, .. }) if rc == &ctor));
            if !present && !has_wild {
                let tail_witnesses = if rest_tys.is_empty() {
                    vec![Vec::new()]
                } else {
                    vec![vec!["_".to_owned(); rest_tys.len()]]
                };
                let head_str = format_ctor_witness(&ctor, &vec!["_".to_owned(); ftys.len()], prog);
                for mut tw in tail_witnesses {
                    let mut full = vec![head_str.clone()];
                    full.append(&mut tw);
                    out.push(full);
                }
                continue;
            }
            let arity = ftys.len();
            let spec = specialize_matrix(matrix, &ctor, arity);
            let mut next_tys = ftys;
            next_tys.extend_from_slice(rest_tys);
            let sub_w = find_missing_witnesses(&spec, &next_tys, prog);
            for sw in sub_w {
                let (field_strs, tail_strs) = sw.split_at(arity.min(sw.len()));
                let head_str = format_ctor_witness(&ctor, field_strs, prog);
                let mut full = vec![head_str];
                full.extend_from_slice(tail_strs);
                out.push(full);
                if out.len() >= 16 {
                    return out;
                }
            }
        }
        return out;
    }

    // Numeric / Char / Str / Slice domain
    if matrix
        .iter()
        .any(|r| matches!(r.pats.first(), Some(Pat::Wild)))
    {
        let def = default_matrix(matrix);
        let sub = find_missing_witnesses(&def, rest_tys, prog);
        return sub
            .into_iter()
            .map(|mut tw| {
                let mut full = vec!["_".to_owned()];
                full.append(&mut tw);
                full
            })
            .collect();
    }

    if let Ty::Int(kind) = head_ty {
        let prior: Vec<(i128, i128)> = matrix
            .iter()
            .filter_map(|r| match r.pats.first() {
                Some(Pat::Ctor {
                    ctor: Ctor::IntRange(a, b),
                    ..
                }) => Some((*a, *b)),
                _ => None,
            })
            .collect();
        if range_fully_covered(kind.min_value(), kind.max_value(), &prior) {
            return Vec::new();
        }
    } else if matches!(head_ty, Ty::Char) {
        let prior: Vec<(i128, i128)> = matrix
            .iter()
            .filter_map(|r| match r.pats.first() {
                Some(Pat::Ctor {
                    ctor: Ctor::CharRange(a, b),
                    ..
                }) => Some((i128::from(*a), i128::from(*b))),
                _ => None,
            })
            .collect();
        if range_fully_covered(0, i128::from(char::MAX as u32), &prior) {
            return Vec::new();
        }
    }

    let mut row = vec!["_".to_owned()];
    row.extend(vec!["_".to_owned(); rest_tys.len()]);
    vec![row]
}

fn format_ctor_witness(ctor: &Ctor, fields: &[String], prog: &CheckedCrate) -> String {
    match ctor {
        Ctor::Bool(b) => b.to_string(),
        Ctor::OptionNone => "None".to_owned(),
        Ctor::OptionSome => format!("Some({})", fields.join(", ")),
        Ctor::ResultOk => format!("Ok({})", fields.join(", ")),
        Ctor::ResultErr => format!("Err({})", fields.join(", ")),
        Ctor::Tuple(_) => format!("({})", fields.join(", ")),
        Ctor::Struct(sid) => {
            if let Some(sdef) = prog.structs.get(*sid) {
                if sdef.is_unit {
                    sdef.name.clone()
                } else if sdef.is_tuple {
                    format!("{}({})", sdef.name, fields.join(", "))
                } else {
                    format!("{} {{ .. }}", sdef.name)
                }
            } else {
                "_".to_owned()
            }
        }
        Ctor::EnumVariant { enum_id, var_idx } => {
            if let Some(edef) = prog.enums.get(*enum_id) {
                if let Some(vdef) = edef.variants.get(*var_idx) {
                    if vdef.fields.is_empty() {
                        format!("{}::{}", edef.name, vdef.name)
                    } else if vdef.is_struct {
                        format!("{}::{} {{ .. }}", edef.name, vdef.name)
                    } else {
                        format!("{}::{}({})", edef.name, vdef.name, fields.join(", "))
                    }
                } else {
                    format!("{}::_", edef.name)
                }
            } else {
                "_".to_owned()
            }
        }
        _ => "_".to_owned(),
    }
}

// --- lower_lit_pat_fn ---
fn lower_lit_pat(lit: &LitExpr, ty: &Ty) -> Pat {
    match lit {
        LitExpr::Bool(b) => Pat::Ctor {
            ctor: Ctor::Bool(*b),
            fields: Vec::new(),
        },
        LitExpr::Int { value, .. } => Pat::Ctor {
            ctor: Ctor::IntRange(*value, *value),
            fields: Vec::new(),
        },
        LitExpr::Byte(b) => Pat::Ctor {
            ctor: Ctor::IntRange(i128::from(*b), i128::from(*b)),
            fields: Vec::new(),
        },
        LitExpr::Char(c) => {
            let code = *c as u32;
            let _ = ty;
            Pat::Ctor {
                ctor: Ctor::CharRange(code, code),
                fields: Vec::new(),
            }
        }
        _ => Pat::Ctor {
            ctor: Ctor::OpaqueLit,
            fields: Vec::new(),
        },
    }
}

fn lower_range_pat(
    start: Option<&LitExpr>,
    end: Option<&LitExpr>,
    inclusive: bool,
    ty: &Ty,
) -> Pat {
    match ty {
        Ty::Char => {
            let lo = match start {
                Some(LitExpr::Char(c)) => *c as u32,
                _ => 0,
            };
            let hi = match end {
                Some(LitExpr::Char(c)) => {
                    let v = *c as u32;
                    if inclusive { v } else { v.saturating_sub(1) }
                }
                _ => char::MAX as u32,
            };
            Pat::Ctor {
                ctor: Ctor::CharRange(lo, hi),
                fields: Vec::new(),
            }
        }
        Ty::Int(kind) => {
            let lo = match start {
                Some(LitExpr::Int { value, .. }) => *value,
                Some(LitExpr::Byte(b)) => i128::from(*b),
                _ => kind.min_value(),
            };
            let hi = match end {
                Some(LitExpr::Int { value, .. }) => {
                    if inclusive {
                        *value
                    } else {
                        value.saturating_sub(1)
                    }
                }
                Some(LitExpr::Byte(b)) => {
                    let v = i128::from(*b);
                    if inclusive { v } else { v - 1 }
                }
                _ => kind.max_value(),
            };
            Pat::Ctor {
                ctor: Ctor::IntRange(lo, hi),
                fields: Vec::new(),
            }
        }
        _ => {
            let lo = match start {
                Some(LitExpr::Int { value, .. }) => *value,
                _ => IntKind::I32.min_value(),
            };
            let hi = match end {
                Some(LitExpr::Int { value, .. }) => {
                    if inclusive {
                        *value
                    } else {
                        *value - 1
                    }
                }
                _ => IntKind::I32.max_value(),
            };
            Pat::Ctor {
                ctor: Ctor::IntRange(lo, hi),
                fields: Vec::new(),
            }
        }
    }
}

fn cartesian_append(base: Vec<Vec<Pat>>, next: &[Pat]) -> Vec<Vec<Pat>> {
    let mut out = Vec::new();
    for row in base {
        for choice in next {
            let mut r = row.clone();
            r.push(choice.clone());
            out.push(r);
            if out.len() >= 128 {
                return out;
            }
        }
    }
    out
}

fn all_ctors_for_type(ty: &Ty, prog: &CheckedCrate) -> Option<Vec<(Ctor, Vec<Ty>)>> {
    match ty {
        Ty::Bool => Some(vec![
            (Ctor::Bool(false), Vec::new()),
            (Ctor::Bool(true), Vec::new()),
        ]),
        Ty::Option(inner) => Some(vec![
            (Ctor::OptionNone, Vec::new()),
            (Ctor::OptionSome, vec![(**inner).clone()]),
        ]),
        Ty::Result(ok_ty, err_ty) => Some(vec![
            (Ctor::ResultOk, vec![(**ok_ty).clone()]),
            (Ctor::ResultErr, vec![(**err_ty).clone()]),
        ]),
        Ty::Tuple(elems) => Some(vec![(Ctor::Tuple(elems.len()), elems.clone())]),
        Ty::Struct { id, args } => {
            let sdef = prog.structs.get(*id)?;
            let subst = make_subst(&sdef.type_params, args);
            let ftys = sdef.fields.iter().map(|f| f.ty.subst(&subst)).collect();
            Some(vec![(Ctor::Struct(*id), ftys)])
        }
        Ty::Enum { id, args } => {
            let edef = prog.enums.get(*id)?;
            let subst = make_subst(&edef.type_params, args);
            let mut out = Vec::new();
            for (vi, vdef) in edef.variants.iter().enumerate() {
                let ftys = vdef.fields.iter().map(|(_, t)| t.subst(&subst)).collect();
                out.push((
                    Ctor::EnumVariant {
                        enum_id: *id,
                        var_idx: vi,
                    },
                    ftys,
                ));
            }
            Some(out)
        }
        _ => None,
    }
}

fn specialize_matrix(matrix: &[MatrixRow], ctor: &Ctor, arity: usize) -> Vec<MatrixRow> {
    let mut out = Vec::new();
    for row in matrix {
        let Some(first) = row.pats.first() else {
            continue;
        };
        match first {
            Pat::Wild => {
                let mut new_pats = vec![Pat::Wild; arity];
                new_pats.extend_from_slice(&row.pats[1..]);
                out.push(MatrixRow {
                    pats: new_pats,
                    arm_span: row.arm_span.clone(),
                });
            }
            Pat::Ctor { ctor: rc, fields } if ctors_overlap(rc, ctor) => {
                let mut new_pats = fields.clone();
                new_pats.resize(arity, Pat::Wild);
                new_pats.extend_from_slice(&row.pats[1..]);
                out.push(MatrixRow {
                    pats: new_pats,
                    arm_span: row.arm_span.clone(),
                });
            }
            _ => {}
        }
    }
    out
}

fn default_matrix(matrix: &[MatrixRow]) -> Vec<MatrixRow> {
    let mut out = Vec::new();
    for row in matrix {
        if matches!(row.pats.first(), Some(Pat::Wild)) {
            out.push(MatrixRow {
                pats: row.pats[1..].to_vec(),
                arm_span: row.arm_span.clone(),
            });
        }
    }
    out
}

fn ctors_overlap(row_ctor: &Ctor, probe: &Ctor) -> bool {
    match (row_ctor, probe) {
        (Ctor::IntRange(a1, b1), Ctor::IntRange(a2, b2)) => a1 <= b2 && a2 <= b1,
        (Ctor::CharRange(a1, b1), Ctor::CharRange(a2, b2)) => a1 <= b2 && a2 <= b1,
        (Ctor::OpaqueLit, Ctor::OpaqueLit) => false, // conservative: distinct string/float literals
        (a, b) => a == b,
    }
}

// --- lower_pattern_fn ---
fn lower_pattern(pat: &Pattern, ty: &Ty, prog: &CheckedCrate) -> Vec<Pat> {
    let base = peel_refs(ty);
    match &pat.kind {
        PatternKind::Wildcard | PatternKind::Rest => vec![Pat::Wild],
        PatternKind::Binding {
            subpat: Some(sub), ..
        } => lower_pattern(sub, &base, prog),
        PatternKind::Binding {
            name, subpat: None, ..
        } => {
            // Check unit variants / prelude variants `None`
            if name == "None" && matches!(base, Ty::Option(_)) {
                return vec![Pat::Ctor {
                    ctor: Ctor::OptionNone,
                    fields: Vec::new(),
                }];
            }
            if let Ty::Enum { id, .. } = &base {
                if let Some(edef) = prog.enums.get(*id) {
                    if let Some((vi, _)) = edef
                        .variants
                        .iter()
                        .enumerate()
                        .find(|(_, v)| v.name == *name)
                    {
                        return vec![Pat::Ctor {
                            ctor: Ctor::EnumVariant {
                                enum_id: *id,
                                var_idx: vi,
                            },
                            fields: Vec::new(),
                        }];
                    }
                }
            }
            vec![Pat::Wild]
        }
        PatternKind::Ref { inner, .. } => lower_pattern(inner, &base, prog),
        PatternKind::Or(alts) => {
            let mut out = Vec::new();
            for a in alts {
                out.extend(lower_pattern(a, &base, prog));
            }
            out
        }
        PatternKind::Lit(lit) => vec![lower_lit_pat(lit, &base)],
        PatternKind::Range {
            start,
            end,
            inclusive,
        } => vec![lower_range_pat(
            start.as_ref(),
            end.as_ref(),
            *inclusive,
            &base,
        )],
        PatternKind::Tuple(subpats) => {
            let elem_tys = match &base {
                Ty::Tuple(ts) => ts.clone(),
                _ => vec![Ty::Infer; subpats.len()],
            };
            let mut combos: Vec<Vec<Pat>> = vec![Vec::new()];
            for (i, sp) in subpats.iter().enumerate() {
                let ety = elem_tys.get(i).cloned().unwrap_or(Ty::Infer);
                let choices = lower_pattern(sp, &ety, prog);
                combos = cartesian_append(combos, &choices);
            }
            combos
                .into_iter()
                .map(|fields| Pat::Ctor {
                    ctor: Ctor::Tuple(fields.len()),
                    fields,
                })
                .collect()
        }
        PatternKind::Path(segs) => {
            let last = segs.last().map(String::as_str).unwrap_or("");
            if last == "None" && matches!(base, Ty::Option(_)) {
                return vec![Pat::Ctor {
                    ctor: Ctor::OptionNone,
                    fields: Vec::new(),
                }];
            }
            if let Ty::Enum { id, .. } = &base {
                if let Some(edef) = prog.enums.get(*id) {
                    if let Some((vi, _)) = edef
                        .variants
                        .iter()
                        .enumerate()
                        .find(|(_, v)| v.name == last)
                    {
                        return vec![Pat::Ctor {
                            ctor: Ctor::EnumVariant {
                                enum_id: *id,
                                var_idx: vi,
                            },
                            fields: Vec::new(),
                        }];
                    }
                }
            }
            vec![Pat::Wild]
        }
        PatternKind::TupleStruct { path, fields } => {
            let last = path.last().map(String::as_str).unwrap_or("");
            match &base {
                Ty::Option(inner) if last == "Some" => {
                    let sub = fields
                        .first()
                        .map(|f| lower_pattern(f, inner, prog))
                        .unwrap_or_else(|| vec![Pat::Wild]);
                    sub.into_iter()
                        .map(|p| Pat::Ctor {
                            ctor: Ctor::OptionSome,
                            fields: vec![p],
                        })
                        .collect()
                }
                Ty::Result(ok_ty, err_ty) if last == "Ok" || last == "Err" => {
                    let (ctor, inner) = if last == "Ok" {
                        (Ctor::ResultOk, ok_ty.as_ref())
                    } else {
                        (Ctor::ResultErr, err_ty.as_ref())
                    };
                    let sub = fields
                        .first()
                        .map(|f| lower_pattern(f, inner, prog))
                        .unwrap_or_else(|| vec![Pat::Wild]);
                    sub.into_iter()
                        .map(|p| Pat::Ctor {
                            ctor: ctor.clone(),
                            fields: vec![p],
                        })
                        .collect()
                }
                Ty::Enum { id, args } => {
                    if let Some(edef) = prog.enums.get(*id) {
                        if let Some((vi, vdef)) = edef
                            .variants
                            .iter()
                            .enumerate()
                            .find(|(_, v)| v.name == last)
                        {
                            let subst = make_subst(&edef.type_params, args);
                            let mut combos: Vec<Vec<Pat>> = vec![Vec::new()];
                            for (fi, (_, fty)) in vdef.fields.iter().enumerate() {
                                let sub_ty = fty.subst(&subst);
                                let choices = fields
                                    .get(fi)
                                    .map(|fp| lower_pattern(fp, &sub_ty, prog))
                                    .unwrap_or_else(|| vec![Pat::Wild]);
                                combos = cartesian_append(combos, &choices);
                            }
                            return combos
                                .into_iter()
                                .map(|fs| Pat::Ctor {
                                    ctor: Ctor::EnumVariant {
                                        enum_id: *id,
                                        var_idx: vi,
                                    },
                                    fields: fs,
                                })
                                .collect();
                        }
                    }
                    vec![Pat::Wild]
                }
                Ty::Struct { id, args } => {
                    if let Some(sdef) = prog.structs.get(*id) {
                        let subst = make_subst(&sdef.type_params, args);
                        let mut combos: Vec<Vec<Pat>> = vec![Vec::new()];
                        for (fi, fdef) in sdef.fields.iter().enumerate() {
                            let sub_ty = fdef.ty.subst(&subst);
                            let choices = fields
                                .get(fi)
                                .map(|fp| lower_pattern(fp, &sub_ty, prog))
                                .unwrap_or_else(|| vec![Pat::Wild]);
                            combos = cartesian_append(combos, &choices);
                        }
                        return combos
                            .into_iter()
                            .map(|fs| Pat::Ctor {
                                ctor: Ctor::Struct(*id),
                                fields: fs,
                            })
                            .collect();
                    }
                    vec![Pat::Wild]
                }
                _ => vec![Pat::Wild],
            }
        }
        PatternKind::Struct { path, fields, .. } => {
            let last = path.last().map(String::as_str).unwrap_or("");
            match &base {
                Ty::Enum { id, args } => {
                    if let Some(edef) = prog.enums.get(*id) {
                        if let Some((vi, vdef)) = edef
                            .variants
                            .iter()
                            .enumerate()
                            .find(|(_, v)| v.name == last)
                        {
                            let subst = make_subst(&edef.type_params, args);
                            let mut combos: Vec<Vec<Pat>> = vec![Vec::new()];
                            for (fname, fty) in &vdef.fields {
                                let sub_ty = fty.subst(&subst);
                                let choices = fields
                                    .iter()
                                    .find(|fp| fp.name == *fname)
                                    .map(|fp| lower_pattern(&fp.pat, &sub_ty, prog))
                                    .unwrap_or_else(|| vec![Pat::Wild]);
                                combos = cartesian_append(combos, &choices);
                            }
                            return combos
                                .into_iter()
                                .map(|fs| Pat::Ctor {
                                    ctor: Ctor::EnumVariant {
                                        enum_id: *id,
                                        var_idx: vi,
                                    },
                                    fields: fs,
                                })
                                .collect();
                        }
                    }
                    vec![Pat::Wild]
                }
                Ty::Struct { id, args } => {
                    if let Some(sdef) = prog.structs.get(*id) {
                        let subst = make_subst(&sdef.type_params, args);
                        let mut combos: Vec<Vec<Pat>> = vec![Vec::new()];
                        for fdef in &sdef.fields {
                            let sub_ty = fdef.ty.subst(&subst);
                            let choices = fields
                                .iter()
                                .find(|fp| fp.name == fdef.name)
                                .map(|fp| lower_pattern(&fp.pat, &sub_ty, prog))
                                .unwrap_or_else(|| vec![Pat::Wild]);
                            combos = cartesian_append(combos, &choices);
                        }
                        return combos
                            .into_iter()
                            .map(|fs| Pat::Ctor {
                                ctor: Ctor::Struct(*id),
                                fields: fs,
                            })
                            .collect();
                    }
                    vec![Pat::Wild]
                }
                _ => vec![Pat::Wild],
            }
        }
        PatternKind::Slice(_) => vec![Pat::Ctor {
            ctor: Ctor::OpaqueLit,
            fields: Vec::new(),
        }],
    }
}

// --- range_fully_covered_fn ---
fn range_fully_covered(lo: i128, hi: i128, ranges: &[(i128, i128)]) -> bool {
    if lo > hi {
        return true;
    }
    let mut clipped: Vec<(i128, i128)> = ranges
        .iter()
        .filter_map(|&(a, b)| {
            let s = a.max(lo);
            let e = b.min(hi);
            (s <= e).then_some((s, e))
        })
        .collect();
    if clipped.is_empty() {
        return false;
    }
    clipped.sort_unstable();
    let mut cur_end: Option<i128> = None;
    for (s, e) in clipped {
        match cur_end {
            None => {
                if s > lo {
                    return false;
                }
                cur_end = Some(e);
            }
            Some(ce) => {
                if s > ce.saturating_add(1) {
                    return false;
                }
                if e > ce {
                    cur_end = Some(e);
                }
            }
        }
        if cur_end == Some(hi) {
            return true;
        }
    }
    cur_end == Some(hi)
}

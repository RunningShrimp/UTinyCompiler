use super::*;

pub(super) fn is_useful(
    matrix: &[MatrixRow],
    pat_vec: &[Pat],
    tys: &[Ty],
    prog: &CheckedCrate,
) -> bool {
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

pub(super) fn find_missing_witnesses(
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

pub(super) fn format_ctor_witness(ctor: &Ctor, fields: &[String], prog: &CheckedCrate) -> String {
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

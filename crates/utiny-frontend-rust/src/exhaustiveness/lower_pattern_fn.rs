use super::*;

pub(super) fn lower_pattern(pat: &Pattern, ty: &Ty, prog: &CheckedCrate) -> Vec<Pat> {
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

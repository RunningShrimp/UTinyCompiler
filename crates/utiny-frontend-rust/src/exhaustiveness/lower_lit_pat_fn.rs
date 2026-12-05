use super::*;

pub(super) fn lower_lit_pat(lit: &LitExpr, ty: &Ty) -> Pat {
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

pub(super) fn lower_range_pat(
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

pub(super) fn cartesian_append(base: Vec<Vec<Pat>>, next: &[Pat]) -> Vec<Vec<Pat>> {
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

pub(super) fn all_ctors_for_type(ty: &Ty, prog: &CheckedCrate) -> Option<Vec<(Ctor, Vec<Ty>)>> {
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

pub(super) fn specialize_matrix(matrix: &[MatrixRow], ctor: &Ctor, arity: usize) -> Vec<MatrixRow> {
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

pub(super) fn default_matrix(matrix: &[MatrixRow]) -> Vec<MatrixRow> {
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

pub(super) fn ctors_overlap(row_ctor: &Ctor, probe: &Ctor) -> bool {
    match (row_ctor, probe) {
        (Ctor::IntRange(a1, b1), Ctor::IntRange(a2, b2)) => a1 <= b2 && a2 <= b1,
        (Ctor::CharRange(a1, b1), Ctor::CharRange(a2, b2)) => a1 <= b2 && a2 <= b1,
        (Ctor::OpaqueLit, Ctor::OpaqueLit) => false, // conservative: distinct string/float literals
        (a, b) => a == b,
    }
}

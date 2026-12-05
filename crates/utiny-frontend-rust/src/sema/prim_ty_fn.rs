use super::*;

#[allow(clippy::vec_box)]
pub(super) fn prim_ty(
    sema: &mut Sema,
    name: &str,
    last_seg: Option<&PathSegment>,
    mod_path: &ModPath,
    type_params: &[String],
    errs: &mut Vec<Box<Diagnostic>>,
) -> Ty {
    match name {
        "bool" => Ty::Bool,
        "char" => Ty::Char,
        "str" => Ty::Str,
        "String" => Ty::String,
        "f32" => Ty::Float(super::super::types::FloatKind::F32),
        "f64" => Ty::Float(super::super::types::FloatKind::F64),
        "Vec" => Ty::Vec(Box::new(first_generic_arg(
            sema,
            last_seg,
            mod_path,
            type_params,
            errs,
        ))),
        "Box" => Ty::Box(Box::new(first_generic_arg(
            sema,
            last_seg,
            mod_path,
            type_params,
            errs,
        ))),
        "Rc" => Ty::Rc(Box::new(first_generic_arg(
            sema,
            last_seg,
            mod_path,
            type_params,
            errs,
        ))),
        "RefCell" => Ty::RefCell(Box::new(first_generic_arg(
            sema,
            last_seg,
            mod_path,
            type_params,
            errs,
        ))),
        "Option" => Ty::Option(Box::new(first_generic_arg(
            sema,
            last_seg,
            mod_path,
            type_params,
            errs,
        ))),
        "Result" => {
            let args = resolve_generic_args(sema, last_seg, mod_path, type_params, errs);
            let t = args.first().cloned().unwrap_or(Ty::Infer);
            let e = args.get(1).cloned().unwrap_or(Ty::Infer);
            Ty::Result(Box::new(t), Box::new(e))
        }
        "BTreeMap" => {
            let args = resolve_generic_args(sema, last_seg, mod_path, type_params, errs);
            let k = args.first().cloned().unwrap_or(Ty::Infer);
            let v = args.get(1).cloned().unwrap_or(Ty::Infer);
            Ty::BTreeMap(Box::new(k), Box::new(v))
        }
        "HashMap" => {
            let args = resolve_generic_args(sema, last_seg, mod_path, type_params, errs);
            let k = args.first().cloned().unwrap_or(Ty::Infer);
            let v = args.get(1).cloned().unwrap_or(Ty::Infer);
            Ty::HashMap(Box::new(k), Box::new(v))
        }
        other => {
            if let Some(k) = IntKind::from_name(other) {
                Ty::Int(k)
            } else {
                Ty::Error
            }
        }
    }
}

#[allow(clippy::vec_box)]
pub(super) fn first_generic_arg(
    sema: &mut Sema,
    seg: Option<&PathSegment>,
    mod_path: &ModPath,
    type_params: &[String],
    errs: &mut Vec<Box<Diagnostic>>,
) -> Ty {
    resolve_generic_args(sema, seg, mod_path, type_params, errs)
        .into_iter()
        .next()
        .unwrap_or(Ty::Infer)
}

#[allow(clippy::vec_box)]
pub(super) fn resolve_generic_args(
    sema: &mut Sema,
    seg: Option<&PathSegment>,
    mod_path: &ModPath,
    type_params: &[String],
    errs: &mut Vec<Box<Diagnostic>>,
) -> Vec<Ty> {
    let Some(seg) = seg else {
        return Vec::new();
    };
    seg.args
        .iter()
        .filter_map(|a| match a {
            GenericArg::Type(te) => Some(resolve_type(sema, te, mod_path, type_params, errs)),
            GenericArg::AssocBinding { ty, .. } => {
                Some(resolve_type(sema, ty, mod_path, type_params, errs))
            }
            _ => None,
        })
        .collect()
}

pub(super) fn fill_infer_args(mut args: Vec<Ty>, want: usize) -> Vec<Ty> {
    while args.len() < want {
        args.push(Ty::Infer);
    }
    args
}

/// `E-RUST-BIND` with Levenshtein typo suggestions.
pub fn bind_err(
    span: &SourceSpan,
    name: &str,
    sema: &Sema,
    _mod_path: &ModPath,
) -> Box<Diagnostic> {
    bind_err_prog(span, name, &sema.prog)
}

/// `E-RUST-BIND` computed directly from a `CheckedCrate`.
pub fn bind_err_prog(span: &SourceSpan, name: &str, prog: &CheckedCrate) -> Box<Diagnostic> {
    let mut candidates: Vec<&str> = Vec::new();
    for s in &prog.structs {
        candidates.push(s.name.as_str());
    }
    for e in &prog.enums {
        candidates.push(e.name.as_str());
    }
    for t in &prog.traits {
        candidates.push(t.name.as_str());
    }
    for f in &prog.fns {
        candidates.push(f.name.as_str());
    }
    candidates.extend([
        "bool", "char", "str", "String", "Vec", "Option", "Result", "Box", "i32", "i64", "u32",
        "usize", "true", "false",
    ]);
    let mut best: Option<(&str, usize)> = None;
    for c in candidates {
        let d = edit_distance(name, c);
        if d <= 2 && best.is_none_or(|(_, bd)| d < bd) {
            best = Some((c, d));
        }
    }
    let mut d = err_span(
        "E-RUST-BIND",
        "type_check",
        format!("cannot find `{name}` in this scope"),
        span,
        "check the name is declared and in scope",
    );
    if let Some((c, _)) = best {
        d.help = Box::new(vec![format!("a similar name exists: `{c}`")]);
    }
    d
}

/// Compile-time constant integer evaluation (array lengths, const items, bounds checks).
pub fn const_eval_int(sema: &Sema, expr: &Expr, mod_path: &ModPath) -> Option<i128> {
    match &expr.kind {
        ExprKind::Lit(LitExpr::Int { value, .. }) => Some(*value),
        ExprKind::Lit(LitExpr::Char(c)) => Some(i128::from(*c as u32)),
        ExprKind::Lit(LitExpr::Byte(b)) => Some(i128::from(*b)),
        ExprKind::Unary {
            op: super::super::ast::UnaryOp::Neg,
            expr,
        } => Some(-const_eval_int(sema, expr, mod_path)?),
        ExprKind::Binary { op, lhs, rhs } => {
            let l = const_eval_int(sema, lhs, mod_path)?;
            let r = const_eval_int(sema, rhs, mod_path)?;
            use super::super::ast::BinOp::*;
            Some(match op {
                Add => l.checked_add(r)?,
                Sub => l.checked_sub(r)?,
                Mul => l.checked_mul(r)?,
                Div => {
                    if r == 0 {
                        return None;
                    }
                    l.checked_div(r)?
                }
                Rem => {
                    if r == 0 {
                        return None;
                    }
                    l.checked_rem(r)?
                }
                Shl => l.checked_shl(u32::try_from(r).ok()?)?,
                Shr => l.checked_shr(u32::try_from(r).ok()?)?,
                BitAnd => l & r,
                BitOr => l | r,
                BitXor => l ^ r,
                _ => return None,
            })
        }
        ExprKind::Path { segments } => {
            if segments.len() == 1 {
                let name = &segments[0].name;
                // Local const lookup.
                let mut cur = mod_path.clone();
                loop {
                    if let Some(scope) = sema.prog.modules.get(&cur) {
                        if let Some(&cid) = scope.consts.get(name) {
                            return sema.prog.consts[cid].int_val.or_else(|| {
                                sema.prog.consts[cid]
                                    .expr
                                    .as_ref()
                                    .and_then(|e| const_eval_int(sema, e, mod_path))
                            });
                        }
                    }
                    if cur.len() <= 1 {
                        break;
                    }
                    cur.pop();
                }
            }
            None
        }
        ExprKind::Cast { expr, .. } => const_eval_int(sema, expr, mod_path),
        _ => None,
    }
}

#[allow(clippy::vec_box)]
pub(super) fn const_eval_usize(
    sema: &Sema,
    expr: &Expr,
    mod_path: &ModPath,
    errs: &mut Vec<Box<Diagnostic>>,
) -> Option<usize> {
    match const_eval_int(sema, expr, mod_path) {
        Some(v) if v >= 0 => usize::try_from(v).ok(),
        _ => {
            errs.push(err_span(
                "E-RUST-TYPE",
                "type_check",
                "array length must be a non-negative integer constant",
                &expr.span,
                "use a literal or `const` item for the array length",
            ));
            None
        }
    }
}

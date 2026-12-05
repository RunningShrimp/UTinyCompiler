use super::*;

// ============================================================================
// TypeExpr -> Ty resolution
// ============================================================================

/// Resolves a syntactic type expression to a semantic `Ty`, collecting diagnostics.
#[allow(clippy::vec_box)]
pub fn resolve_type(
    sema: &mut Sema,
    ty: &TypeExpr,
    mod_path: &ModPath,
    type_params: &[String],
    errs: &mut Vec<Box<Diagnostic>>,
) -> Ty {
    match &ty.kind {
        TypeExprKind::Unit => Ty::Unit,
        TypeExprKind::Never => Ty::Never,
        TypeExprKind::Infer => Ty::Infer,
        TypeExprKind::Ref {
            lifetime,
            mutable,
            inner,
        } => {
            let it = resolve_type(sema, inner, mod_path, type_params, errs);
            // `&str` stays a string ref; `&[T]` stays slice ref.
            Ty::Ref {
                mutable: *mutable,
                lifetime: lifetime.clone(),
                inner: Box::new(it),
            }
        }
        TypeExprKind::RawPtr { .. } => {
            errs.push(unsupported_diag(
                &ty.span,
                "raw-pointer",
                "raw pointers permit unchecked memory access outside the Safe Rust 2024 boundary",
            ));
            Ty::Error
        }
        TypeExprKind::Slice(inner) => {
            let it = resolve_type(sema, inner, mod_path, type_params, errs);
            Ty::Slice(Box::new(it))
        }
        TypeExprKind::Array { elem, len } => {
            let it = resolve_type(sema, elem, mod_path, type_params, errs);
            let n = const_eval_usize(sema, len, mod_path, errs).unwrap_or(0);
            Ty::Array {
                elem: Box::new(it),
                len: n,
            }
        }
        TypeExprKind::Tuple(ts) => {
            if ts.is_empty() {
                Ty::Unit
            } else {
                Ty::Tuple(
                    ts.iter()
                        .map(|t| resolve_type(sema, t, mod_path, type_params, errs))
                        .collect(),
                )
            }
        }
        TypeExprKind::DynTrait(bounds) => {
            if let Some(b) = bounds.first() {
                let name = b
                    .path
                    .segments
                    .last()
                    .map(|s| s.name.clone())
                    .unwrap_or_default();
                if let Some(tid) = sema.find_trait_by_name(&name) {
                    let args = resolve_generic_args(
                        sema,
                        b.path.segments.last(),
                        mod_path,
                        type_params,
                        errs,
                    );
                    return Ty::DynTrait {
                        trait_id: tid,
                        args,
                    };
                }
                errs.push(bind_err(&b.span, &name, sema, mod_path));
            }
            Ty::Error
        }
        TypeExprKind::ImplTrait(_) => {
            errs.push(unsupported_diag(
                &ty.span,
                "impl-trait",
                "`impl Trait` in argument/return position is outside the supported core subset",
            ));
            Ty::Error
        }
        TypeExprKind::FnPtr { params, ret } => {
            let ps = params
                .iter()
                .map(|t| resolve_type(sema, t, mod_path, type_params, errs))
                .collect();
            let r = ret
                .as_ref()
                .map(|t| resolve_type(sema, t, mod_path, type_params, errs))
                .unwrap_or(Ty::Unit);
            Ty::FnPtr {
                params: ps,
                ret: Box::new(r),
            }
        }
        TypeExprKind::QualifiedAssoc { .. } => {
            errs.push(unsupported_diag(
                &ty.span,
                "qualified-assoc",
                "fully-qualified associated-type paths are outside the supported core subset",
            ));
            Ty::Error
        }
        TypeExprKind::Path(tp) => resolve_type_path(sema, tp, mod_path, type_params, errs),
    }
}

#[allow(clippy::vec_box)]
pub(super) fn resolve_type_path(
    sema: &mut Sema,
    tp: &TypePath,
    mod_path: &ModPath,
    type_params: &[String],
    errs: &mut Vec<Box<Diagnostic>>,
) -> Ty {
    let segs: Vec<String> = tp.segments.iter().map(|s| s.name.clone()).collect();
    if segs.is_empty() {
        return Ty::Error;
    }
    // Type parameter.
    if segs.len() == 1 && type_params.contains(&segs[0]) {
        return Ty::TypeParam(segs[0].clone());
    }
    // Arg-less primitive types resolve without a module lookup (generic std types such as
    // `Vec<T>` must flow through `prim_ty` so their generic arguments are resolved).
    if segs.len() == 1
        && tp.segments.last().is_some_and(|s| s.args.is_empty())
        && !matches!(
            segs[0].as_str(),
            "Vec" | "Box" | "Rc" | "RefCell" | "Option" | "Result" | "BTreeMap" | "HashMap"
        )
    {
        let prim = prim_ty_simple(&segs[0]);
        if prim != Ty::Error {
            return prim;
        }
    }
    if segs[0] == "Self" {
        if segs.len() == 1 {
            return Ty::TypeParam("Self".to_owned());
        }
        // Self::AssocType
        return Ty::AssocType {
            base: Box::new(Ty::TypeParam("Self".to_owned())),
            name: segs[1].clone(),
        };
    }
    let last_seg = tp.segments.last();
    let res = sema.lookup_type_path(&segs, mod_path, Some(&tp.span));
    match res {
        TypeRes::Prim(name) => prim_ty(sema, name, last_seg, mod_path, type_params, errs),
        TypeRes::Struct(id) => {
            let def = &sema.prog.structs[id];
            let params = def.type_params.clone();
            let args = resolve_generic_args(sema, last_seg, mod_path, type_params, errs);
            let args = fill_infer_args(args, params.len());
            Ty::Struct { id, args }
        }
        TypeRes::Enum(id) => {
            let def = &sema.prog.enums[id];
            let params = def.type_params.clone();
            let args = resolve_generic_args(sema, last_seg, mod_path, type_params, errs);
            let args = fill_infer_args(args, params.len());
            Ty::Enum { id, args }
        }
        TypeRes::Trait(id) => {
            let args = resolve_generic_args(sema, last_seg, mod_path, type_params, errs);
            Ty::DynTrait { trait_id: id, args }
        }
        TypeRes::Alias(m, name) => {
            let aliased = sema
                .prog
                .modules
                .get(&m)
                .and_then(|s| s.type_aliases.get(&name))
                .map(|(_, te, _)| te.clone());
            if let Some(te) = aliased {
                resolve_type(sema, &te, &m, type_params, errs)
            } else {
                Ty::Error
            }
        }
        TypeRes::NotFound => {
            // Assoc type on a type param: `T::Item`.
            if segs.len() == 2 && type_params.contains(&segs[0]) {
                return Ty::AssocType {
                    base: Box::new(Ty::TypeParam(segs[0].clone())),
                    name: segs[1].clone(),
                };
            }
            errs.push(bind_err(&tp.span, &segs.join("::"), sema, mod_path));
            Ty::Error
        }
    }
}

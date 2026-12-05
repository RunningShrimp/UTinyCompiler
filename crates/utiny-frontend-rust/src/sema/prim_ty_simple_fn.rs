use super::*;

pub(super) fn prim_ty_simple(name: &str) -> Ty {
    match name {
        "bool" => Ty::Bool,
        "char" => Ty::Char,
        "str" => Ty::Str,
        "String" => Ty::String,
        "f32" => Ty::Float(super::super::types::FloatKind::F32),
        "f64" => Ty::Float(super::super::types::FloatKind::F64),
        "Vec" => Ty::Vec(Box::new(Ty::Infer)),
        "Box" => Ty::Box(Box::new(Ty::Infer)),
        "Rc" => Ty::Rc(Box::new(Ty::Infer)),
        "RefCell" => Ty::RefCell(Box::new(Ty::Infer)),
        "Option" => Ty::Option(Box::new(Ty::Infer)),
        "Result" => Ty::Result(Box::new(Ty::Infer), Box::new(Ty::Infer)),
        "BTreeMap" => Ty::BTreeMap(Box::new(Ty::Infer), Box::new(Ty::Infer)),
        "HashMap" => Ty::HashMap(Box::new(Ty::Infer), Box::new(Ty::Infer)),
        other => IntKind::from_name(other).map(Ty::Int).unwrap_or(Ty::Error),
    }
}

/// Resolves a type expr within a FnChecker context (with its module + subst params).
pub(super) fn resolve_type_pub_of(ck: &mut FnChecker, t: &TypeExpr) -> Ty {
    let params = ck.fdef().type_params.clone();
    let module = ck.module.clone();
    // Build a temporary resolver shim: reuse the free resolve_type with a dummy Sema is not
    // possible; instead resolve against prog directly.
    resolve_type_in(ck.prog, t, &module, &params, &mut |d| ck.error(d))
}

pub(super) fn resolve_type_in(
    prog: &CheckedCrate,
    t: &TypeExpr,
    _module: &ModPath,
    type_params: &[String],
    emit: &mut dyn FnMut(Box<Diagnostic>),
) -> Ty {
    match &t.kind {
        TypeExprKind::Unit => Ty::Unit,
        TypeExprKind::Never => Ty::Never,
        TypeExprKind::Infer => Ty::Infer,
        TypeExprKind::Ref {
            lifetime,
            mutable,
            inner,
        } => Ty::Ref {
            mutable: *mutable,
            lifetime: lifetime.clone(),
            inner: Box::new(resolve_type_in(prog, inner, _module, type_params, emit)),
        },
        TypeExprKind::Slice(inner) => Ty::Slice(Box::new(resolve_type_in(
            prog,
            inner,
            _module,
            type_params,
            emit,
        ))),
        TypeExprKind::Array { elem, len } => {
            let it = resolve_type_in(prog, elem, _module, type_params, emit);
            let n = const_eval_int_prog(prog, len, _module)
                .and_then(|v| usize::try_from(v).ok())
                .unwrap_or(0);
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
                        .map(|x| resolve_type_in(prog, x, _module, type_params, emit))
                        .collect(),
                )
            }
        }
        TypeExprKind::Path(tp) => {
            let segs: Vec<String> = tp.segments.iter().map(|s| s.name.clone()).collect();
            if segs.len() == 1 && type_params.contains(&segs[0]) {
                return Ty::TypeParam(segs[0].clone());
            }
            if segs[0] == "Self" {
                if segs.len() == 1 {
                    return Ty::TypeParam("Self".to_owned());
                }
                return Ty::AssocType {
                    base: Box::new(Ty::TypeParam("Self".to_owned())),
                    name: segs[1].clone(),
                };
            }
            resolve_type_path_in(prog, &segs, tp, _module, type_params, emit)
        }
        TypeExprKind::DynTrait(bounds) => {
            if let Some(b) = bounds.first() {
                let name = b
                    .path
                    .segments
                    .last()
                    .map(|s| s.name.clone())
                    .unwrap_or_default();
                if let Some(tid) = prog.traits.iter().find(|t| t.name == name).map(|t| t.id) {
                    return Ty::DynTrait {
                        trait_id: tid,
                        args: Vec::new(),
                    };
                }
            }
            Ty::Error
        }
        _ => {
            emit(unsupported_diag(
                &t.span,
                "type",
                "this type form is outside the supported subset",
            ));
            Ty::Error
        }
    }
}

pub(super) fn resolve_type_path_in(
    prog: &CheckedCrate,
    segs: &[String],
    tp: &TypePath,
    module: &ModPath,
    _type_params: &[String],
    _emit: &mut dyn FnMut(Box<Diagnostic>),
) -> Ty {
    // Single-segment: primitives, locals.
    if segs.len() == 1 {
        let name = &segs[0];
        if matches!(
            name.as_str(),
            "Vec" | "Box" | "Rc" | "RefCell" | "Option" | "Result" | "BTreeMap" | "HashMap"
        ) {
            let args = generic_args_in(prog, tp, module, _type_params, _emit);
            return match name.as_str() {
                "Vec" => Ty::Vec(Box::new(args.first().cloned().unwrap_or(Ty::Infer))),
                "Box" => Ty::Box(Box::new(args.first().cloned().unwrap_or(Ty::Infer))),
                "Rc" => Ty::Rc(Box::new(args.first().cloned().unwrap_or(Ty::Infer))),
                "RefCell" => Ty::RefCell(Box::new(args.first().cloned().unwrap_or(Ty::Infer))),
                "Option" => Ty::Option(Box::new(args.first().cloned().unwrap_or(Ty::Infer))),
                "Result" => Ty::Result(
                    Box::new(args.first().cloned().unwrap_or(Ty::Infer)),
                    Box::new(args.get(1).cloned().unwrap_or(Ty::Infer)),
                ),
                "BTreeMap" => Ty::BTreeMap(
                    Box::new(args.first().cloned().unwrap_or(Ty::Infer)),
                    Box::new(args.get(1).cloned().unwrap_or(Ty::Infer)),
                ),
                _ => Ty::HashMap(
                    Box::new(args.first().cloned().unwrap_or(Ty::Infer)),
                    Box::new(args.get(1).cloned().unwrap_or(Ty::Infer)),
                ),
            };
        }
        let prim = prim_ty_simple(name);
        if prim != Ty::Error {
            return prim;
        }
        let mut cur = module.clone();
        loop {
            if let Some(scope) = prog.modules.get(&cur) {
                if let Some(&id) = scope.structs.get(name) {
                    let args = generic_args_in(prog, tp, module, _type_params, _emit);
                    return Ty::Struct {
                        id,
                        args: fill_infer_args(args, prog.structs[id].type_params.len()),
                    };
                }
                if let Some(&id) = scope.enums.get(name) {
                    let args = generic_args_in(prog, tp, module, _type_params, _emit);
                    return Ty::Enum {
                        id,
                        args: fill_infer_args(args, prog.enums[id].type_params.len()),
                    };
                }
                if let Some(&id) = scope.traits.get(name) {
                    return Ty::DynTrait {
                        trait_id: id,
                        args: Vec::new(),
                    };
                }
                for u in &scope.uses {
                    if !u.is_glob && u.local_name == *name {
                        return resolve_type_path_in(
                            prog,
                            &u.target_path.clone(),
                            tp,
                            &cur,
                            _type_params,
                            _emit,
                        );
                    }
                }
            }
            if cur.len() <= 1 {
                break;
            }
            cur.pop();
        }
        return Ty::Error;
    }
    // Multi-segment: canonicalize.
    let first = segs[0].as_str();
    let canon: Vec<String> = match first {
        "crate" => {
            let mut v = vec![module[0].clone()];
            v.extend(segs[1..].iter().cloned());
            v
        }
        "self" => {
            let mut v = module.clone();
            v.extend(segs[1..].iter().cloned());
            v
        }
        "super" => {
            let mut v = module.clone();
            v.pop();
            if v.is_empty() {
                v.push(module[0].clone());
            }
            v.extend(segs[1..].iter().cloned());
            v
        }
        _ => segs.to_vec(),
    };
    // std roots.
    if is_virtual_std_root(&canon[0]) {
        let last = canon.last().unwrap().as_str();
        let prim = prim_ty_simple(last);
        if prim != Ty::Error {
            return prim;
        }
        return Ty::Error;
    }
    let name = canon.last().unwrap();
    let mod_prefix = &canon[..canon.len() - 1];
    if let Some(scope) = prog.modules.get(mod_prefix) {
        if let Some(&id) = scope.structs.get(name) {
            let args = generic_args_in(prog, tp, module, _type_params, _emit);
            return Ty::Struct {
                id,
                args: fill_infer_args(args, prog.structs[id].type_params.len()),
            };
        }
        if let Some(&id) = scope.enums.get(name) {
            let args = generic_args_in(prog, tp, module, _type_params, _emit);
            return Ty::Enum {
                id,
                args: fill_infer_args(args, prog.enums[id].type_params.len()),
            };
        }
        if let Some(&id) = scope.traits.get(name) {
            return Ty::DynTrait {
                trait_id: id,
                args: Vec::new(),
            };
        }
    }
    Ty::Error
}

pub(super) fn generic_args_in(
    prog: &CheckedCrate,
    tp: &TypePath,
    module: &ModPath,
    type_params: &[String],
    emit: &mut dyn FnMut(Box<Diagnostic>),
) -> Vec<Ty> {
    let Some(seg) = tp.segments.last() else {
        return Vec::new();
    };
    seg.args
        .iter()
        .filter_map(|a| match a {
            GenericArg::Type(te) => Some(resolve_type_in(prog, te, module, type_params, emit)),
            _ => None,
        })
        .collect()
}

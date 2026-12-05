use super::*;

impl<'a> FnChecker<'a> {
    /// Associated (static) functions on a type: inherent impls + built-in ctors.
    pub(super) fn lookup_inherent_assoc(&mut self, base: Ty, name: &str) -> Option<ValueRes> {
        // Built-in associated functions.
        match (&base, name) {
            (Ty::String, "new") => return Some(ValueRes::Builtin(BuiltinMethod::StrNew)),
            (Ty::String, "from") => return Some(ValueRes::Builtin(BuiltinMethod::StrFrom)),
            (Ty::Vec(_), "new") => return Some(ValueRes::Builtin(BuiltinMethod::VecNew)),
            (Ty::Vec(_), "with_capacity") => {
                return Some(ValueRes::Builtin(BuiltinMethod::VecWithCapacity));
            }
            (Ty::BTreeMap(_, _), "new") | (Ty::HashMap(_, _), "new") => {
                return Some(ValueRes::Builtin(BuiltinMethod::MapNew));
            }
            (Ty::Rc(_), "new") => return Some(ValueRes::Builtin(BuiltinMethod::RcNew)),
            (Ty::Rc(_), "clone") => return Some(ValueRes::Builtin(BuiltinMethod::RcClone)),
            (Ty::Rc(_), "strong_count") => {
                return Some(ValueRes::Builtin(BuiltinMethod::RcStrongCount));
            }
            (Ty::RefCell(_), "new") => return Some(ValueRes::Builtin(BuiltinMethod::RefCellNew)),
            (Ty::Box(_), "new") => return Some(ValueRes::Builtin(BuiltinMethod::BoxNew)),
            _ => {}
        }
        // `Type::default()` via Default impl/derive.
        if name == "default" && self.prog.implements_trait_name(&base, "Default") {
            return Some(ValueRes::Builtin(BuiltinMethod::DefaultCtor));
        }
        // Inherent impl fns.
        for imp in &self.prog.impls {
            if imp.trait_id.is_none()
                && super::super::types::ty_matches_impl_self(&base, &imp.self_ty, &imp.type_params)
            {
                if let Some(&fid) = imp.methods.get(name) {
                    return Some(ValueRes::Fn(fid, Vec::new()));
                }
            }
        }
        // Trait static fns (e.g. `Rect::default` handled above; `Type::from_x` via traits skipped).
        None
    }

    pub fn lookup_type_path_pub(&mut self, segs: &[String], span: &SourceSpan) -> TypeRes {
        if segs.len() == 1 {
            let name = &segs[0];
            // `Self` resolves to the enclosing impl's self type.
            if name == "Self" {
                if let Some(st) = self.self_ty.clone() {
                    match st {
                        Ty::Struct { id, .. } => return TypeRes::Struct(id),
                        Ty::Enum { id, .. } => return TypeRes::Enum(id),
                        _ => {}
                    }
                }
            }
            if let Some(res) = self.lookup_local_type_pub(name) {
                return res;
            }
            // use bindings
            let mut cur = self.module.clone();
            loop {
                if let Some(scope) = self.prog.modules.get(&cur) {
                    for u in &scope.uses {
                        if !u.is_glob && u.local_name == *name {
                            self.out.used_imports.insert((cur.clone(), name.clone()));
                            let t = u.target_path.clone();
                            return self.lookup_type_absolute(&t, span);
                        }
                    }
                }
                if cur.len() <= 1 {
                    break;
                }
                cur.pop();
            }
            // Primitives.
            return match name.as_str() {
                "String" => TypeRes::Prim("String"),
                "Vec" => TypeRes::Prim("Vec"),
                "Box" => TypeRes::Prim("Box"),
                "Rc" => TypeRes::Prim("Rc"),
                "RefCell" => TypeRes::Prim("RefCell"),
                "Option" => TypeRes::Prim("Option"),
                "Result" => TypeRes::Prim("Result"),
                "BTreeMap" => TypeRes::Prim("BTreeMap"),
                "HashMap" => TypeRes::Prim("HashMap"),
                "bool" => TypeRes::Prim("bool"),
                "char" => TypeRes::Prim("char"),
                "str" => TypeRes::Prim("str"),
                "i8" => TypeRes::Prim("i8"),
                "i16" => TypeRes::Prim("i16"),
                "i32" => TypeRes::Prim("i32"),
                "i64" => TypeRes::Prim("i64"),
                "isize" => TypeRes::Prim("isize"),
                "u8" => TypeRes::Prim("u8"),
                "u16" => TypeRes::Prim("u16"),
                "u32" => TypeRes::Prim("u32"),
                "u64" => TypeRes::Prim("u64"),
                "usize" => TypeRes::Prim("usize"),
                "f32" => TypeRes::Prim("f32"),
                "f64" => TypeRes::Prim("f64"),
                _ => TypeRes::NotFound,
            };
        }
        let canon = self.canonicalize(segs);
        match canon {
            Some(c) => self.lookup_type_absolute(&c, span),
            None => TypeRes::NotFound,
        }
    }

    fn lookup_local_type_pub(&self, name: &str) -> Option<TypeRes> {
        let mut cur = self.module.clone();
        loop {
            if let Some(scope) = self.prog.modules.get(&cur) {
                if let Some(&id) = scope.structs.get(name) {
                    return Some(TypeRes::Struct(id));
                }
                if let Some(&id) = scope.enums.get(name) {
                    return Some(TypeRes::Enum(id));
                }
                if let Some(&id) = scope.traits.get(name) {
                    return Some(TypeRes::Trait(id));
                }
                if scope.type_aliases.contains_key(name) {
                    return Some(TypeRes::Alias(cur.clone(), name.to_owned()));
                }
            }
            if cur.len() <= 1 {
                break;
            }
            cur.pop();
        }
        None
    }

    fn lookup_type_absolute(&mut self, path: &[String], span: &SourceSpan) -> TypeRes {
        if path.is_empty() {
            return TypeRes::NotFound;
        }
        if is_virtual_std_root(&path[0]) {
            let last = path.last().unwrap().as_str();
            return match last {
                "String" => TypeRes::Prim("String"),
                "Vec" => TypeRes::Prim("Vec"),
                "Box" => TypeRes::Prim("Box"),
                "Rc" => TypeRes::Prim("Rc"),
                "RefCell" => TypeRes::Prim("RefCell"),
                "Option" => TypeRes::Prim("Option"),
                "Result" => TypeRes::Prim("Result"),
                "BTreeMap" => TypeRes::Prim("BTreeMap"),
                "HashMap" => TypeRes::Prim("HashMap"),
                _ => TypeRes::NotFound,
            };
        }
        // Navigate module prefix.
        let name = path.last().unwrap();
        let mod_prefix = &path[..path.len() - 1];
        if let Some(scope) = self.prog.modules.get(mod_prefix) {
            let res = if let Some(&id) = scope.structs.get(name) {
                Some(TypeRes::Struct(id))
            } else if let Some(&id) = scope.enums.get(name) {
                Some(TypeRes::Enum(id))
            } else if let Some(&id) = scope.traits.get(name) {
                Some(TypeRes::Trait(id))
            } else {
                None
            };
            if let Some(res) = res {
                let (def_mod, vis, def_span) = match &res {
                    TypeRes::Struct(id) => {
                        let d = &self.prog.structs[*id];
                        (d.module.clone(), d.vis.clone(), d.span.clone())
                    }
                    TypeRes::Enum(id) => {
                        let d = &self.prog.enums[*id];
                        (d.module.clone(), d.vis.clone(), d.span.clone())
                    }
                    TypeRes::Trait(id) => {
                        let d = &self.prog.traits[*id];
                        (d.module.clone(), d.vis.clone(), d.span.clone())
                    }
                    _ => unreachable!(),
                };
                self.check_item_vis(&def_mod, &vis, &def_span, name, span);
                return res;
            }
        }
        TypeRes::NotFound
    }

    pub(super) fn check_item_vis(
        &mut self,
        def_mod: &ModPath,
        vis: &Visibility,
        def_span: &SourceSpan,
        name: &str,
        access_span: &SourceSpan,
    ) {
        let is_local = self.module == *def_mod
            || (self.module.len() > def_mod.len() && self.module.starts_with(def_mod));
        if !is_local && !is_visible_from(def_mod, vis, &self.module) {
            let mut d = err_span(
                "E-RUST-VISIBILITY",
                "type_check",
                format!("`{name}` is private"),
                access_span,
                format!("mark `{name}` as `pub` to access it from other modules"),
            );
            d.related.push(RelatedSpan::new(
                def_span.file.clone(),
                def_span.start,
                def_span.end,
                format!("`{name}` defined here"),
            ));
            self.error(d);
        }
    }
}

/// Binding mode for match ergonomics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindMode {
    Value,
    Ref,
    RefMut,
}

pub(super) fn lit_type(lit: &LitExpr) -> Ty {
    match lit {
        LitExpr::Bool(_) => Ty::Bool,
        LitExpr::Int { suffix, .. } => suffix
            .as_deref()
            .and_then(IntKind::from_name)
            .map(Ty::Int)
            .unwrap_or(Ty::IntVar),
        LitExpr::Float { suffix, .. } => match suffix.as_deref() {
            Some("f32") => Ty::Float(super::super::types::FloatKind::F32),
            Some("f64") => Ty::Float(super::super::types::FloatKind::F64),
            _ => Ty::FloatVar,
        },
        LitExpr::Char(_) => Ty::Char,
        LitExpr::Byte(_) => Ty::Int(IntKind::U8),
        LitExpr::Str(_) => Ty::Ref {
            mutable: false,
            lifetime: Some("static".to_owned()),
            inner: Box::new(Ty::Str),
        },
        LitExpr::ByteStr(_) => Ty::Ref {
            mutable: false,
            lifetime: Some("static".to_owned()),
            inner: Box::new(Ty::Slice(Box::new(Ty::Int(IntKind::U8)))),
        },
    }
}

/// Whether `ty` mentions any of the given type parameters.
pub(super) fn ty_contains_param(ty: &Ty, params: &[String]) -> bool {
    match ty {
        Ty::TypeParam(n) => params.contains(n),
        Ty::Ref { inner, .. } => ty_contains_param(inner, params),
        Ty::Array { elem, .. }
        | Ty::Slice(elem)
        | Ty::Vec(elem)
        | Ty::Box(elem)
        | Ty::Rc(elem)
        | Ty::RefCell(elem)
        | Ty::Option(elem) => ty_contains_param(elem, params),
        Ty::Tuple(ts) => ts.iter().any(|t| ty_contains_param(t, params)),
        Ty::Result(a, b) | Ty::BTreeMap(a, b) | Ty::HashMap(a, b) => {
            ty_contains_param(a, params) || ty_contains_param(b, params)
        }
        Ty::Struct { args, .. } | Ty::Enum { args, .. } | Ty::DynTrait { args, .. } => {
            args.iter().any(|t| ty_contains_param(t, params))
        }
        Ty::FnPtr { params: ps, ret }
        | Ty::Closure {
            params: ps, ret, ..
        } => ps.iter().any(|t| ty_contains_param(t, params)) || ty_contains_param(ret, params),
        Ty::Iter { item, .. } => ty_contains_param(item, params),
        Ty::AssocType { base, .. } => ty_contains_param(base, params),
        _ => false,
    }
}

use super::*;

impl<'a> Sema<'a> {
    pub(super) fn register_impl(&mut self, i: &ImplItem, mod_path: &ModPath) {
        let id = self.prog.impls.len();
        let type_params: Vec<String> = i
            .generics
            .params
            .iter()
            .filter_map(|p| match &p.kind {
                GenericParamKind::Type { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect();
        let self_ty = self.resolve_type_pub(&i.self_ty, mod_path, &type_params);
        let (trait_id, trait_name) = i.trait_ref.as_ref().map_or((None, None), |tp| {
            let name = tp.segments.last().map(|s| s.name.clone());
            let tid = name.as_deref().and_then(|n| self.find_trait_by_name(n));
            (tid, name)
        });
        let mut methods = BTreeMap::new();
        let mut assoc_types = BTreeMap::new();
        let mut bounds: Vec<TraitBoundInfo> = Vec::new();
        for p in &i.generics.params {
            if let GenericParamKind::Type {
                name, bounds: bs, ..
            } = &p.kind
            {
                for b in bs {
                    bounds.push(self.make_bound_info(name, b));
                }
            }
        }
        self.prog.impls.push(ImplDef {
            id,
            module: mod_path.clone(),
            type_params: type_params.clone(),
            trait_bounds: bounds,
            trait_id,
            trait_name: trait_name.clone(),
            self_ty: self_ty.clone(),
            assoc_types: BTreeMap::new(),
            methods: BTreeMap::new(),
            span: i.span.clone(),
        });
        for item in &i.items {
            match item {
                ImplAssocItem::Fn(f, vis) => {
                    let fid =
                        self.register_fn(f, mod_path, vis, Some(id), trait_id, Some(&self_ty), &[]);
                    methods.insert(f.name.clone(), fid);
                }
                ImplAssocItem::TypeAlias { name, ty, .. } => {
                    let rty = self.resolve_type_pub(ty, mod_path, &type_params);
                    assoc_types.insert(name.clone(), rty);
                }
                ImplAssocItem::Const { .. } => {}
            }
        }
        if let Some(imp) = self.prog.impls.get_mut(id) {
            imp.methods = methods;
            imp.assoc_types = assoc_types;
        }
        // Record Drop impls for RAII glue.
        if trait_name.as_deref() == Some("Drop") {
            match &self_ty {
                Ty::Struct { id: sid, .. } => {
                    if let Some(&drop_fn) = self.prog.impls[id].methods.get("drop") {
                        self.prog.drop_impls_struct.insert(*sid, drop_fn);
                    }
                }
                Ty::Enum { id: eid, .. } => {
                    if let Some(&drop_fn) = self.prog.impls[id].methods.get("drop") {
                        self.prog.drop_impls_enum.insert(*eid, drop_fn);
                    }
                }
                _ => {}
            }
        }
    }

    // ------------------------------------------------------------------
    // Public type resolution used across registration (lenient: errors recorded).
    // ------------------------------------------------------------------

    pub fn resolve_type_pub(
        &mut self,
        ty: &TypeExpr,
        mod_path: &ModPath,
        type_params: &[String],
    ) -> Ty {
        let mut errs = Vec::new();
        let out = resolve_type(self, ty, mod_path, type_params, &mut errs);
        for d in errs {
            self.bag.push_boxed(d);
        }
        out
    }

    /// Looks up a visible type-namespace item named `name` from `mod_path`.
    pub fn lookup_type_name(&mut self, name: &'static str, mod_path: &ModPath) -> TypeRes {
        // Primitives first.
        let prim: Option<&'static str> = match name {
            "bool" | "char" | "str" | "String" | "Vec" | "Box" | "Rc" | "RefCell" | "Option"
            | "Result" | "BTreeMap" | "HashMap" | "i8" | "i16" | "i32" | "i64" | "isize" | "u8"
            | "u16" | "u32" | "u64" | "usize" | "f32" | "f64" => Some(name),
            _ => None,
        };
        if let Some(p) = prim {
            return TypeRes::Prim(p);
        }
        self.lookup_type_path(&[name.to_owned()], mod_path, None)
    }

    /// Resolves a type path of segments against modules and `use` bindings.
    pub fn lookup_type_path(
        &mut self,
        segs: &[String],
        mod_path: &ModPath,
        use_span: Option<&SourceSpan>,
    ) -> TypeRes {
        let Some(first) = segs.first() else {
            return TypeRes::NotFound;
        };
        // Primitive / virtual-std type names first (single-segment).
        if segs.len() == 1 {
            if matches!(
                first.as_str(),
                "bool"
                    | "char"
                    | "str"
                    | "String"
                    | "Vec"
                    | "Box"
                    | "Rc"
                    | "RefCell"
                    | "Option"
                    | "Result"
                    | "BTreeMap"
                    | "HashMap"
                    | "i8"
                    | "i16"
                    | "i32"
                    | "i64"
                    | "isize"
                    | "u8"
                    | "u16"
                    | "u32"
                    | "u64"
                    | "usize"
                    | "f32"
                    | "f64"
            ) {
                let name: &'static str = match first.as_str() {
                    "bool" => "bool",
                    "char" => "char",
                    "str" => "str",
                    "String" => "String",
                    "Vec" => "Vec",
                    "Box" => "Box",
                    "Rc" => "Rc",
                    "RefCell" => "RefCell",
                    "Option" => "Option",
                    "Result" => "Result",
                    "BTreeMap" => "BTreeMap",
                    "HashMap" => "HashMap",
                    "i8" => "i8",
                    "i16" => "i16",
                    "i32" => "i32",
                    "i64" => "i64",
                    "isize" => "isize",
                    "u8" => "u8",
                    "u16" => "u16",
                    "u32" => "u32",
                    "u64" => "u64",
                    "usize" => "usize",
                    "f32" => "f32",
                    _ => "f64",
                };
                return TypeRes::Prim(name);
            }
            if let Some(res) = self.lookup_local_type(first, mod_path) {
                return res;
            }
            // Use bindings.
            if let Some(target) = self.resolve_use_name(first, mod_path, use_span) {
                return self.lookup_type_path(&target, mod_path, use_span);
            }
        }
        // Absolute / multi-segment paths.
        let canonical = self.canonicalize_path(segs, mod_path);
        if let Some(c) = &canonical {
            return self.lookup_absolute_type(c, segs, mod_path, use_span);
        }
        TypeRes::NotFound
    }

    fn lookup_local_type(&self, name: &str, mod_path: &ModPath) -> Option<TypeRes> {
        // Walk from current module up to crate root.
        let mut cur = mod_path.clone();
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

    /// Finds a `use` binding for `name`, marking it used.
    fn resolve_use_name(
        &mut self,
        name: &str,
        mod_path: &ModPath,
        _use_span: Option<&SourceSpan>,
    ) -> Option<Vec<String>> {
        let mut cur = mod_path.clone();
        loop {
            if let Some(scope) = self.prog.modules.get(&cur) {
                for u in &scope.uses {
                    if !u.is_glob && u.local_name == name {
                        self.use_used.insert((cur.clone(), name.to_owned()), true);
                        return Some(u.target_path.clone());
                    }
                }
                // Glob bindings: try appending.
                for u in &scope.uses {
                    if u.is_glob {
                        let mut t = u.target_path.clone();
                        t.push(name.to_owned());
                        return Some(t);
                    }
                }
            }
            if cur.len() <= 1 {
                break;
            }
            cur.pop();
        }
        None
    }
}

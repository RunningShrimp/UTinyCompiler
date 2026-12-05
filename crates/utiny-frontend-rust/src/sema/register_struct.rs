use super::*;

impl<'a> Sema<'a> {
    pub(super) fn register_struct(
        &mut self,
        s: &StructItem,
        mod_path: &ModPath,
        vis: &Visibility,
        attrs: &[Attr],
    ) {
        let id = self.prog.structs.len();
        let type_params: Vec<String> = s
            .generics
            .params
            .iter()
            .filter_map(|p| match &p.kind {
                GenericParamKind::Type { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect();
        // Pre-register for recursive field references (`struct Node { next: Box<Node> }`).
        self.prog.structs.push(StructDef {
            id,
            name: s.name.clone(),
            module: mod_path.clone(),
            vis: vis.clone(),
            type_params: type_params.clone(),
            is_tuple: false,
            is_unit: false,
            fields: Vec::new(),
            derives: parse_derives(attrs),
            span: s.span.clone(),
        });
        if let Some(scope) = self.prog.modules.get_mut(mod_path) {
            scope.structs.insert(s.name.clone(), id);
        }
        let (is_tuple, is_unit, fields) = match &s.kind {
            StructKind::Named(fs) => (
                false,
                false,
                fs.iter()
                    .map(|f| StructFieldInfo {
                        name: f.name.clone(),
                        vis: f.vis.clone(),
                        ty: self.resolve_type_pub(&f.ty, mod_path, &type_params),
                        span: f.span.clone(),
                    })
                    .collect(),
            ),
            StructKind::Tuple(fs) => (
                true,
                false,
                fs.iter()
                    .enumerate()
                    .map(|(i, f)| StructFieldInfo {
                        name: i.to_string(),
                        vis: f.vis.clone(),
                        ty: self.resolve_type_pub(&f.ty, mod_path, &type_params),
                        span: f.span.clone(),
                    })
                    .collect(),
            ),
            StructKind::Unit => (false, true, Vec::new()),
        };
        if let Some(def) = self.prog.structs.get_mut(id) {
            def.is_tuple = is_tuple;
            def.is_unit = is_unit;
            def.fields = fields;
        }
    }

    pub(super) fn register_enum(
        &mut self,
        e: &EnumItem,
        mod_path: &ModPath,
        vis: &Visibility,
        attrs: &[Attr],
    ) {
        let id = self.prog.enums.len();
        let type_params: Vec<String> = e
            .generics
            .params
            .iter()
            .filter_map(|p| match &p.kind {
                GenericParamKind::Type { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect();
        // Pre-register the enum so variants may reference it recursively (`Box<Expr>`).
        self.prog.enums.push(EnumDef {
            id,
            name: e.name.clone(),
            module: mod_path.clone(),
            vis: vis.clone(),
            type_params: type_params.clone(),
            variants: Vec::new(),
            derives: parse_derives(attrs),
            span: e.span.clone(),
        });
        if let Some(scope) = self.prog.modules.get_mut(mod_path) {
            scope.enums.insert(e.name.clone(), id);
        }
        let variants: Vec<EnumVariantInfo> = e
            .variants
            .iter()
            .enumerate()
            .map(|(tag, v)| {
                let (is_tuple, is_struct, fields) = match &v.kind {
                    VariantKind::Unit => (false, false, Vec::new()),
                    VariantKind::Tuple(ts) => (
                        true,
                        false,
                        ts.iter()
                            .enumerate()
                            .map(|(i, t)| {
                                (
                                    i.to_string(),
                                    self.resolve_type_pub(t, mod_path, &type_params),
                                )
                            })
                            .collect(),
                    ),
                    VariantKind::Struct(fs) => (
                        false,
                        true,
                        fs.iter()
                            .map(|f| {
                                (
                                    f.name.clone(),
                                    self.resolve_type_pub(&f.ty, mod_path, &type_params),
                                )
                            })
                            .collect(),
                    ),
                };
                EnumVariantInfo {
                    name: v.name.clone(),
                    tag: tag as u32,
                    is_tuple,
                    is_struct,
                    fields,
                    span: v.span.clone(),
                }
            })
            .collect();
        if let Some(def) = self.prog.enums.get_mut(id) {
            def.variants = variants;
        }
    }

    pub(super) fn register_trait(&mut self, t: &TraitItem, mod_path: &ModPath, vis: &Visibility) {
        let id = self.prog.traits.len();
        let type_params: Vec<String> = t
            .generics
            .params
            .iter()
            .filter_map(|p| match &p.kind {
                GenericParamKind::Type { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect();
        let supertraits: Vec<(TraitId, SourceSpan)> = t
            .supertraits
            .iter()
            .filter_map(|b| {
                let name = b.path.segments.last().map(|s| s.name.as_str())?;
                self.find_trait_by_name(name)
                    .map(|tid| (tid, b.span.clone()))
            })
            .collect();
        let assoc_types: Vec<(String, SourceSpan)> = t
            .assoc_types
            .iter()
            .map(|a: &AssocTypeDecl| (a.name.clone(), a.span.clone()))
            .collect();
        let methods: Vec<TraitMethodSig> = t
            .methods
            .iter()
            .map(|m| {
                let mut param_tys = Vec::new();
                let mut has_self = false;
                let mut self_mut = false;
                let mut self_by_value = false;
                for p in &m.params {
                    if p.is_self {
                        has_self = true;
                        if let Some(SelfKind::Ref { is_mut }) = p.self_kind {
                            self_mut = is_mut;
                        }
                        if matches!(p.self_kind, Some(SelfKind::Value { .. })) {
                            self_by_value = true;
                        }
                        continue;
                    }
                    param_tys.push(self.resolve_type_pub(&p.ty, mod_path, &type_params));
                }
                let ret_ty = m
                    .ret_ty
                    .as_ref()
                    .map(|t| self.resolve_type_pub(t, mod_path, &type_params))
                    .unwrap_or(Ty::Unit);
                TraitMethodSig {
                    name: m.name.clone(),
                    has_self,
                    self_mut,
                    self_by_value,
                    param_tys,
                    ret_ty,
                    default_body: m.body.clone(),
                    ast_fn: m.clone(),
                    span: m.span.clone(),
                }
            })
            .collect();
        let def = TraitDef {
            id,
            name: t.name.clone(),
            module: mod_path.clone(),
            vis: vis.clone(),
            type_params,
            supertraits,
            assoc_types,
            methods,
            span: t.span.clone(),
        };
        self.prog.traits.push(def);
        if let Some(scope) = self.prog.modules.get_mut(mod_path) {
            scope.traits.insert(t.name.clone(), id);
        }
    }

    pub(super) fn find_trait_by_name(&self, name: &str) -> Option<TraitId> {
        self.prog
            .traits
            .iter()
            .find(|t| t.name == name)
            .map(|t| t.id)
    }
}

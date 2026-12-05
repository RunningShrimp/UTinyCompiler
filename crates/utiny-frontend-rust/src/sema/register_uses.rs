use super::*;

impl<'a> Sema<'a> {
    pub(super) fn register_uses(
        &mut self,
        tree: &UseTree,
        mod_path: &ModPath,
        vis: &Visibility,
        span: &SourceSpan,
    ) {
        let mut flat: Vec<(Vec<String>, Option<String>, bool, SourceSpan)> = Vec::new();
        flatten_use_tree(tree, &mut Vec::new(), &mut flat);
        for (segs, alias, is_glob, sp) in flat {
            if segs.is_empty() {
                continue;
            }
            // Resolve leading `crate`/`self`/`super`.
            let resolved = self.resolve_use_prefix(&segs, mod_path, span);
            let Some(mut target) = resolved else {
                continue;
            };
            // External crate check.
            let first = target.first().cloned().unwrap_or_default();
            if !self.prog.modules.contains_key(std::slice::from_ref(&first))
                && !is_virtual_std_root(&first)
                && first != "crate"
                && segs[0] != "self"
                && segs[0] != "super"
                && segs[0] != "crate"
            {
                let mut d = err_span(
                    "E-RUST-EXTERNAL-CRATE-UNSUPPORTED",
                    "import",
                    format!(
                        "external crates.io dependency `{first}` is unsupported in offline mode"
                    ),
                    &sp,
                    "only local workspace crates and virtual `core`/`alloc`/`std` are resolvable offline",
                );
                d.category = "unsupported_feature".to_owned();
                self.bag.push_boxed(d);
                continue;
            }
            // Unsupported host std paths.
            if is_virtual_std_root(&first) {
                let joined = target.join("::");
                if let Some(reason) = unsupported_host_std_reason(&joined) {
                    self.bag.push_boxed(unsupported_diag(&sp, &joined, reason));
                    continue;
                }
                if !is_supported_std_path(&joined) && !joined.starts_with("std::prelude") {
                    self.bag.push_boxed(unsupported_diag(
                        &sp,
                        &joined,
                        "this `std` submodule is outside the virtual deterministic core subset",
                    ));
                    continue;
                }
            }
            let local = alias.clone().unwrap_or_else(|| {
                if is_glob {
                    String::new()
                } else {
                    target.last().cloned().unwrap_or_default()
                }
            });
            // std paths resolve directly; local paths are validated lazily at use.
            if let Some(scope) = self.prog.modules.get_mut(mod_path) {
                scope.uses.push(UseBinding {
                    local_name: local.clone(),
                    target_path: std::mem::take(&mut target),
                    is_pub: matches!(vis, Visibility::Pub),
                    is_glob,
                    span: sp.clone(),
                });
                if !is_glob {
                    self.use_used.insert((mod_path.clone(), local), false);
                }
            }
        }
    }

    /// Resolves `crate`/`self`/`super` prefixes of a use path to a canonical module path.
    fn resolve_use_prefix(
        &self,
        segs: &[String],
        mod_path: &ModPath,
        _span: &SourceSpan,
    ) -> Option<Vec<String>> {
        let first = segs[0].as_str();
        let mut out: Vec<String>;
        match first {
            "crate" => {
                out = vec![mod_path[0].clone()];
                out.extend(segs[1..].iter().cloned());
            }
            "self" => {
                out = mod_path.clone();
                out.extend(segs[1..].iter().cloned());
            }
            "super" => {
                let mut base = mod_path.clone();
                base.pop();
                if base.is_empty() {
                    base.push(mod_path[0].clone());
                }
                out = base;
                out.extend(segs[1..].iter().cloned());
            }
            _ => {
                out = segs.to_vec();
            }
        }
        Some(out)
    }

    // ------------------------------------------------------------------
    // Declaration registration
    // ------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub(super) fn register_fn(
        &mut self,
        f: &FnItem,
        mod_path: &ModPath,
        vis: &Visibility,
        owner_impl: Option<ImplId>,
        owner_trait: Option<TraitId>,
        self_ty: Option<&Ty>,
        _attrs: &[Attr],
    ) -> FnId {
        let id = self.prog.fns.len();
        let type_params: Vec<String> = f
            .generics
            .params
            .iter()
            .filter_map(|p| match &p.kind {
                GenericParamKind::Type { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect();
        let lifetime_params: Vec<(String, Vec<String>, SourceSpan)> = f
            .generics
            .params
            .iter()
            .filter_map(|p| match &p.kind {
                GenericParamKind::Lifetime { name, bounds } => {
                    Some((name.clone(), bounds.clone(), p.span.clone()))
                }
                _ => None,
            })
            .collect();
        let mut bounds: Vec<TraitBoundInfo> = Vec::new();
        for p in &f.generics.params {
            if let GenericParamKind::Type {
                name, bounds: bs, ..
            } = &p.kind
            {
                for b in bs {
                    bounds.push(self.make_bound_info(name, b));
                }
            }
        }
        for wp in &f.generics.where_clause {
            if let TypeExprKind::Path(tp) = &wp.target_ty.kind {
                if let Some(tname) = tp.segments.first().map(|s| s.name.clone()) {
                    for b in &wp.bounds {
                        bounds.push(self.make_bound_info(&tname, b));
                    }
                }
            }
        }
        let mut param_names = Vec::new();
        let mut param_muts = Vec::new();
        let mut param_tys = Vec::new();
        let mut param_spans = Vec::new();
        let mut ast_params = Vec::new();
        let mut has_self = false;
        let mut self_mut = false;
        let mut self_by_value = false;
        for FnParam {
            pat,
            ty,
            is_self,
            self_kind,
            span,
        } in &f.params
        {
            if *is_self {
                has_self = true;
                let base = self_ty.cloned().unwrap_or(Ty::Infer);
                let (sk_mut, by_value) = match self_kind {
                    Some(SelfKind::Value { is_mut }) => (*is_mut, true),
                    Some(SelfKind::Ref { is_mut }) => (*is_mut, false),
                    None => (false, false),
                };
                self_mut = sk_mut;
                self_by_value = by_value;
                let sty = match self_kind {
                    Some(SelfKind::Ref { is_mut }) => Ty::Ref {
                        mutable: *is_mut,
                        lifetime: None,
                        inner: Box::new(base),
                    },
                    _ => base,
                };
                param_names.push("self".to_owned());
                param_muts.push(sk_mut);
                param_tys.push(sty);
                param_spans.push(span.clone());
                ast_params.push(pat.clone());
                continue;
            }
            let pty = self.resolve_type_pub(ty, mod_path, &type_params);
            param_names.push(pattern_binding_name(pat));
            param_muts.push(pattern_is_mut(pat));
            param_tys.push(pty);
            param_spans.push(span.clone());
            ast_params.push(pat.clone());
        }
        let ret_ty = f
            .ret_ty
            .as_ref()
            .map(|t| self.resolve_type_pub(t, mod_path, &type_params))
            .unwrap_or(Ty::Unit);
        let qualified = if let Some(st) = self_ty {
            format!("{}::{}", st.display_in(&self.prog), f.name)
        } else {
            format!("{}::{}", mod_path.join("::"), f.name)
        };
        let def = FnDef {
            id,
            name: f.name.clone(),
            qualified_name: qualified,
            module: mod_path.clone(),
            vis: vis.clone(),
            owner_impl,
            owner_self_ty: self_ty.cloned(),
            owner_trait_id: owner_trait,
            type_params,
            lifetime_params,
            trait_bounds: bounds,
            has_self,
            self_mut,
            self_by_value,
            param_names,
            param_muts,
            param_tys,
            param_spans,
            ret_ty,
            ret_span: f.ret_ty.as_ref().map(|t| t.span.clone()),
            sig_span: f.sig_span.clone(),
            span: f.span.clone(),
            body: f.body.clone(),
            ast_params,
            generics: f.generics.clone(),
        };
        self.prog.fns.push(def);
        if owner_impl.is_none() && owner_trait.is_none() {
            if let Some(scope) = self.prog.modules.get_mut(mod_path) {
                scope.fns.insert(f.name.clone(), id);
            }
        }
        if f.name == "main" && owner_impl.is_none() && owner_trait.is_none() {
            self.prog.main_fn = Some(id);
        }
        id
    }

    pub(super) fn make_bound_info(&self, type_param: &str, b: &TypeBound) -> TraitBoundInfo {
        TraitBoundInfo {
            type_param: type_param.to_owned(),
            trait_name: b
                .path
                .segments
                .last()
                .map(|s| s.name.clone())
                .unwrap_or_default(),
            trait_id: None,
            span: b.span.clone(),
        }
    }
}

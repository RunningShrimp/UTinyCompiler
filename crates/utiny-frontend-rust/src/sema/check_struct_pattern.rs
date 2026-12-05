use super::*;

impl<'a> FnChecker<'a> {
    pub(super) fn check_struct_pattern(
        &mut self,
        pat: &Pattern,
        path: &[String],
        fields: &[FieldPattern],
        _has_rest: bool,
        scrut_ty: &Ty,
        mode: BindMode,
    ) {
        // Match ergonomics: peel reference layers off the scrutinee.
        let mut scrut_peeled = scrut_ty.clone();
        let mut mode = mode;
        while let Ty::Ref { inner, mutable, .. } = scrut_peeled.clone() {
            scrut_peeled = (*inner).clone();
            mode = match (mode, mutable) {
                (BindMode::Value, true) => BindMode::RefMut,
                (BindMode::Value, false) => BindMode::Ref,
                (BindMode::Ref, true) => BindMode::RefMut,
                (m, _) => m,
            };
        }
        let scrut_ty = &scrut_peeled;
        let last = path.last().map(String::as_str).unwrap_or("");
        // Enum struct variant?
        if let Ty::Enum { id, args } = scrut_ty {
            let edef = &self.prog.enums[*id];
            if let Some(vdef) = edef.variants.iter().find(|v| v.name == last && v.is_struct) {
                let subst = make_subst(&edef.type_params, args);
                for fp in fields {
                    let fty = vdef
                        .fields
                        .iter()
                        .find(|(n, _)| n == &fp.name)
                        .map(|(_, t)| t.subst(&subst));
                    match fty {
                        Some(fty) => self.check_pattern_mode(&fp.pat, &fty, mode),
                        None => {
                            self.error(err_span(
                                "E-RUST-TYPE",
                                "type_check",
                                format!("variant `{last}` has no field `{}`", fp.name),
                                &fp.span,
                                "remove the unknown field pattern",
                            ));
                        }
                    }
                }
                return;
            }
        }
        // Named struct.
        if let Ty::Struct { id, args } = scrut_ty {
            let sdef = &self.prog.structs[*id];
            let subst = make_subst(&sdef.type_params, args);
            for fp in fields {
                let finfo = sdef.fields.iter().find(|f| f.name == fp.name).cloned();
                match finfo {
                    Some(fi) => {
                        // Field visibility check.
                        self.check_field_vis(&fi, &sdef.module, &fp.span);
                        let fty = fi.ty.subst(&subst);
                        self.check_pattern_mode(&fp.pat, &fty, mode);
                    }
                    None => {
                        self.error(err_span(
                            "E-RUST-TYPE",
                            "type_check",
                            format!("struct `{}` has no field `{}`", sdef.name, fp.name),
                            &fp.span,
                            "remove the unknown field pattern",
                        ));
                    }
                }
            }
            return;
        }
        if !matches!(scrut_ty, Ty::Infer | Ty::Error) {
            self.error(err_span(
                "E-RUST-TYPE",
                "type_check",
                format!(
                    "mismatched types: struct pattern requires a struct or enum, found `{}`",
                    scrut_ty.display_in(self.prog)
                ),
                &pat.span,
                "match the scrutinee type",
            ));
        }
    }

    pub(super) fn check_field_vis(
        &mut self,
        fi: &StructFieldInfo,
        def_mod: &ModPath,
        span: &SourceSpan,
    ) {
        let is_local = self.module == *def_mod
            || (self.module.len() > def_mod.len() && self.module.starts_with(def_mod));
        if !is_local && !is_visible_from(def_mod, &fi.vis, &self.module) {
            let mut d = err_span(
                "E-RUST-VISIBILITY",
                "type_check",
                format!("field `{}` is private", fi.name),
                span,
                format!(
                    "mark the field `pub` to access it outside `{}`",
                    def_mod.join("::")
                ),
            );
            d.related.push(RelatedSpan::new(
                fi.span.file.clone(),
                fi.span.start,
                fi.span.end,
                format!("private field `{}` declared here", fi.name),
            ));
            self.error(d);
        }
    }

    // ------------------------------------------------------------------
    // Type compatibility / unification
    // ------------------------------------------------------------------

    pub fn types_compatible(&self, found: &Ty, expected: &Ty) -> bool {
        self.unify(found, expected).is_some()
    }

    /// Trait implementation check that understands fn-level generic bounds.
    pub fn ty_has_trait(&self, ty: &Ty, trait_name: &str) -> bool {
        let mut base = ty.resolve_defaults().strip_lifetimes();
        while let Ty::Ref { inner, .. } = base {
            base = (*inner).clone();
        }
        if let Ty::TypeParam(name) = &base {
            let fdef = self.fdef();
            let mut bounds: Vec<&TraitBoundInfo> = fdef.trait_bounds.iter().collect();
            if let Some(iid) = fdef.owner_impl {
                bounds.extend(self.prog.impls[iid].trait_bounds.iter());
            }
            // `Self` inside a trait: the trait itself is the bound.
            if name == "Self" {
                if let Some(tid) = fdef.owner_trait_id {
                    if self.prog.traits[tid].name == trait_name {
                        return true;
                    }
                }
                if let Some(st) = &self.self_ty {
                    return self.prog.implements_trait_name(st, trait_name);
                }
            }
            for b in bounds {
                if &b.type_param == name && b.trait_name == trait_name {
                    return true;
                }
                // Built-in marker implications (`Ord: Eq + PartialOrd`, `Eq: PartialEq`).
                if &b.type_param == name
                    && matches!(
                        (b.trait_name.as_str(), trait_name),
                        ("Ord", "PartialOrd")
                            | ("Ord", "Eq")
                            | ("Ord", "PartialEq")
                            | ("Eq", "PartialEq")
                    )
                {
                    return true;
                }
                // Supertrait transitively satisfies.
                if &b.type_param == name {
                    if let Some(tid) = b.trait_id.or_else(|| {
                        self.prog
                            .traits
                            .iter()
                            .find(|t| t.name == b.trait_name)
                            .map(|t| t.id)
                    }) {
                        if trait_is_super_of(self.prog, tid, trait_name) {
                            return true;
                        }
                    }
                }
            }
            // Built-in implied bounds on type params used with concrete semantics.
            return matches!(trait_name, "Sized");
        }
        self.prog.implements_trait_name(&base, trait_name)
    }
}

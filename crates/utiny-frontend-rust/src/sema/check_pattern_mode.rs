use super::*;

impl<'a> FnChecker<'a> {
    pub(super) fn check_pattern_mode(&mut self, pat: &Pattern, scrut_ty: &Ty, mode: BindMode) {
        let base_ty = scrut_ty.subst(&self.subst);
        match &pat.kind {
            PatternKind::Wildcard | PatternKind::Rest => {}
            PatternKind::Lit(lit) => {
                let lt = lit_type(lit);
                self.unify_or_report(&base_ty, &lt, &pat.span);
            }
            PatternKind::Range { start, end, .. } => {
                for l in [start, end].into_iter().flatten() {
                    let lt = lit_type(l);
                    self.unify_or_report(&base_ty, &lt, &pat.span);
                }
            }
            PatternKind::Ref { mutable, inner } => {
                let inner_ty = match &base_ty {
                    Ty::Ref { inner, .. } => (**inner).clone(),
                    _ => Ty::Infer,
                };
                let mode2 = if *mutable {
                    BindMode::RefMut
                } else {
                    BindMode::Ref
                };
                self.check_pattern_mode(inner, &inner_ty, mode2);
            }
            PatternKind::Binding {
                by_ref,
                mutable,
                mut_span,
                name,
                subpat,
            } => {
                if name != "_" {
                    let bind_ty = match (by_ref, &mode) {
                        (true, _) => Ty::Ref {
                            mutable: *mutable,
                            lifetime: None,
                            inner: Box::new(base_ty.clone()),
                        },
                        (_, BindMode::Ref) => Ty::Ref {
                            mutable: false,
                            lifetime: None,
                            inner: Box::new(base_ty.clone()),
                        },
                        (_, BindMode::RefMut) => Ty::Ref {
                            mutable: true,
                            lifetime: None,
                            inner: Box::new(base_ty.clone()),
                        },
                        (_, BindMode::Value) => base_ty.clone(),
                    };
                    self.out
                        .bind_types
                        .insert(span_key(&pat.span), bind_ty.clone());
                    let mutable_flag = *mutable || matches!(mode, BindMode::RefMut);
                    self.declare(
                        name,
                        LocalInfo {
                            ty: bind_ty,
                            mutable: mutable_flag,
                            decl_span: pat.span.clone(),
                            ever_read: false,
                            ever_mutated: false,
                            mut_span: mut_span.clone(),
                            init_span: None,
                        },
                    );
                }
                if let Some(sub) = subpat {
                    self.check_pattern_mode(sub, &base_ty, mode);
                }
            }
            PatternKind::Tuple(pats) => {
                let elem_tys = match &base_ty {
                    Ty::Tuple(ts) => ts.clone(),
                    _ => vec![Ty::Infer; pats.len()],
                };
                if elem_tys.len() != pats.len() && !matches!(base_ty, Ty::Infer | Ty::Error) {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!(
                            "tuple pattern arity mismatch: expected {} elements",
                            elem_tys.len()
                        ),
                        &pat.span,
                        "match the tuple arity in the pattern",
                    ));
                }
                for (i, sp) in pats.iter().enumerate() {
                    let ety = elem_tys.get(i).cloned().unwrap_or(Ty::Infer);
                    self.check_pattern_mode(sp, &ety, mode);
                }
            }
            PatternKind::Slice(pats) => {
                let elem = match &base_ty {
                    Ty::Slice(e) | Ty::Vec(e) => (**e).clone(),
                    Ty::Array { elem, .. } => (**elem).clone(),
                    _ => Ty::Infer,
                };
                for sp in pats {
                    self.check_pattern_mode(sp, &elem, mode);
                }
            }
            PatternKind::Or(alts) => {
                // Bindings must be consistent; check each alternative.
                for a in alts {
                    self.check_pattern_mode(a, &base_ty, mode);
                }
            }
            PatternKind::Path(segs) => {
                self.check_ctor_pattern(pat, segs, &base_ty, mode, &[], false);
            }
            PatternKind::TupleStruct { path, fields } => {
                self.check_ctor_pattern(pat, path, &base_ty, mode, fields, false);
            }
            PatternKind::Struct {
                path,
                fields,
                has_rest,
            } => {
                self.check_struct_pattern(pat, path, fields, *has_rest, &base_ty, mode);
            }
        }
    }

    fn check_ctor_pattern(
        &mut self,
        pat: &Pattern,
        segs: &[String],
        scrut_ty: &Ty,
        mode: BindMode,
        fields: &[Pattern],
        _is_struct: bool,
    ) {
        // Match ergonomics: peel reference layers off the scrutinee, downgrading
        // the default binding mode (value -> ref -> ref mut).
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
        let last = segs.last().map(String::as_str).unwrap_or("");
        // Option / Result prelude ctors.
        match (last, scrut_ty) {
            ("None", Ty::Option(_)) => return,
            ("Some", Ty::Option(inner)) => {
                if let Some(f) = fields.first() {
                    self.check_pattern_mode(f, inner, mode);
                }
                return;
            }
            ("Ok", Ty::Result(ok, _)) => {
                if let Some(f) = fields.first() {
                    self.check_pattern_mode(f, ok, mode);
                }
                return;
            }
            ("Err", Ty::Result(_, err)) => {
                if let Some(f) = fields.first() {
                    self.check_pattern_mode(f, err, mode);
                }
                return;
            }
            _ => {}
        }
        // Enum variant ctor.
        if let Ty::Enum { id, args } = scrut_ty {
            let edef = &self.prog.enums[*id];
            if let Some(vdef) = edef.variants.iter().find(|v| v.name == last) {
                let subst = make_subst(&edef.type_params, args);
                if vdef.is_struct {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!("`{last}` is a struct variant and must be matched with `{{ .. }}`"),
                        &pat.span,
                        "use a struct pattern for struct variants",
                    ));
                    return;
                }
                if vdef.fields.len() != fields.len() && !vdef.fields.is_empty() {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!(
                            "pattern has {} fields but variant `{last}` has {}",
                            fields.len(),
                            vdef.fields.len()
                        ),
                        &pat.span,
                        "match the variant field count",
                    ));
                }
                for (i, f) in fields.iter().enumerate() {
                    if let Some((_, fty)) = vdef.fields.get(i) {
                        let fty = fty.subst(&subst);
                        self.check_pattern_mode(f, &fty, mode);
                    }
                }
                return;
            }
        }
        // Tuple struct ctor / unit struct / const.
        let res = self.lookup_value_path(segs, &pat.span);
        match res {
            ValueRes::StructCtor(sid) => {
                let sdef = &self.prog.structs[sid];
                let subst = make_subst(&sdef.type_params, &generic_args_of(scrut_ty));
                for (i, f) in fields.iter().enumerate() {
                    if let Some(fi) = sdef.fields.get(i) {
                        let fty = fi.ty.subst(&subst);
                        self.check_pattern_mode(f, &fty, mode);
                    }
                }
            }
            ValueRes::UnitStruct(_) | ValueRes::Const(_) | ValueRes::OptionNone => {}
            _ => {
                // Single-segment lowercase paths are variable bindings in Rust patterns.
                if segs.len() == 1 {
                    let name = &segs[0];
                    if name.chars().next().is_some_and(|c| c.is_lowercase()) {
                        self.out
                            .bind_types
                            .insert(span_key(&pat.span), scrut_ty.clone());
                        self.declare(
                            name,
                            LocalInfo {
                                ty: scrut_ty.clone(),
                                mutable: matches!(mode, BindMode::RefMut),
                                decl_span: pat.span.clone(),
                                ever_read: false,
                                ever_mutated: false,
                                mut_span: None,
                                init_span: None,
                            },
                        );
                        return;
                    }
                }
                if !matches!(res, ValueRes::NotFound) {
                    return;
                }
                if segs.len() > 1 {
                    self.bind_err_here(&pat.span, &segs.join("::"));
                }
            }
        }
    }
}

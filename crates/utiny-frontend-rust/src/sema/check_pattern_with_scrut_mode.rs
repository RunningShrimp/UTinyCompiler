use super::*;

// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    /// Pattern check with match-ergonomics: scrutinee `&T` switches bindings to ref mode.
    pub(super) fn check_pattern_with_scrut_mode(&mut self, pat: &Pattern, scrut_ty: &Ty) {
        let (inner, mode) = match scrut_ty {
            Ty::Ref { inner, mutable, .. } => (
                (**inner).clone(),
                if *mutable {
                    BindMode::RefMut
                } else {
                    BindMode::Ref
                },
            ),
            _ => (scrut_ty.clone(), BindMode::Value),
        };
        self.check_pattern_mode(pat, &inner, mode);
    }

    pub(super) fn check_closure(
        &mut self,
        is_move: bool,
        params: &[(Pattern, Option<TypeExpr>, SourceSpan)],
        ret_ty: Option<&TypeExpr>,
        body: &Expr,
        span: &SourceSpan,
        expected: Option<&Ty>,
    ) -> Ty {
        // Expected closure signature from context (iterator adapters supply it).
        let (exp_params, exp_ret) = match expected {
            Some(Ty::Closure { params, ret, .. }) | Some(Ty::FnPtr { params, ret }) => {
                (params.clone(), Some((**ret).clone()))
            }
            _ => (Vec::new(), None),
        };
        self.push_scope();
        let mut param_tys = Vec::new();
        for (i, (pat, ann, pspan)) in params.iter().enumerate() {
            let ty = if let Some(ann) = ann {
                resolve_type_pub_of(self, ann)
            } else {
                exp_params.get(i).cloned().unwrap_or(Ty::Infer)
            };
            let _ = pspan;
            self.check_pattern_mode(pat, &ty, BindMode::Value);
            param_tys.push(ty);
        }
        let declared_ret = ret_ty.map(|t| resolve_type_pub_of(self, t));
        let body_ret_expected = declared_ret.clone().or(exp_ret);
        let bt = self.check_expr(body, body_ret_expected.as_ref());
        let ret = declared_ret.unwrap_or(bt);
        self.pop_scope();
        let _ = span;
        Ty::Closure {
            params: param_tys,
            ret: Box::new(ret),
            is_move,
        }
    }

    /// Iterator item type for `for` loops (IntoIterator on ranges, slices, vecs, iters).
    pub(super) fn iterator_item_ty(&mut self, it: &Ty, span: &SourceSpan) -> Ty {
        match it {
            Ty::Range { elem, .. } => (**elem).clone(),
            Ty::Iter { item, .. } => (**item).clone(),
            Ty::Vec(e) => (**e).clone(),
            Ty::Ref { inner, mutable, .. } => match inner.as_ref() {
                Ty::Vec(e) | Ty::Slice(e) => Ty::Ref {
                    mutable: *mutable,
                    lifetime: None,
                    inner: Box::new((**e).clone()),
                },
                Ty::Array { elem, .. } => Ty::Ref {
                    mutable: *mutable,
                    lifetime: None,
                    inner: Box::new((**elem).clone()),
                },
                _ => {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!("`{}` is not iterable", it.display_in(self.prog)),
                        span,
                        "iterate over ranges, slices, vectors, maps, or iterators",
                    ));
                    Ty::Error
                }
            },
            Ty::Array { elem, .. } => (**elem).clone(),
            _ => {
                if !matches!(it, Ty::Error | Ty::Infer) {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!("`{}` is not iterable", it.display_in(self.prog)),
                        span,
                        "iterate over ranges, slices, vectors, maps, or iterators",
                    ));
                }
                Ty::Error
            }
        }
    }

    // ------------------------------------------------------------------
    // Struct literals
    // ------------------------------------------------------------------

    pub(super) fn check_struct_lit(
        &mut self,
        path: &[String],
        fields: &[(String, Expr, SourceSpan)],
        base: Option<&Expr>,
        span: &SourceSpan,
        expected: Option<&Ty>,
    ) -> Ty {
        // Enum struct variant: `Expr::Scale { factor, inner }`.
        if path.len() >= 2 {
            let (type_segs, last) = (&path[..path.len() - 1], path.last().unwrap().as_str());
            if let TypeRes::Enum(eid) = self.lookup_type_path_pub(type_segs, span) {
                let edef = &self.prog.enums[eid];
                if let Some(vdef) = edef
                    .variants
                    .iter()
                    .find(|v| v.name == last && v.is_struct)
                    .cloned()
                {
                    let subst = make_subst(
                        &edef.type_params,
                        &match expected {
                            Some(Ty::Enum { args, .. }) => args.clone(),
                            _ => vec![Ty::Infer; edef.type_params.len()],
                        },
                    );
                    for (fname, fexpr, fspan) in fields {
                        let fty = vdef
                            .fields
                            .iter()
                            .find(|(n, _)| n == fname)
                            .map(|(_, t)| t.subst(&subst));
                        match fty {
                            Some(t) => {
                                self.check_expr(fexpr, Some(&t));
                            }
                            None => {
                                self.error(err_span(
                                    "E-RUST-TYPE",
                                    "type_check",
                                    format!("variant `{last}` has no field `{fname}`"),
                                    fspan,
                                    "remove the unknown field",
                                ));
                            }
                        }
                    }
                    self.record_call(
                        span,
                        Callee::VariantCtor {
                            enum_id: eid,
                            variant_idx: vdef.tag as usize,
                        },
                    );
                    return Ty::Enum {
                        id: eid,
                        args: edef
                            .type_params
                            .iter()
                            .map(|p| subst.get(p).cloned().unwrap_or(Ty::Infer))
                            .collect(),
                    };
                }
            }
        }
        let tres = if path == ["Self"] {
            match &self.self_ty {
                Some(Ty::Struct { id, .. }) => TypeRes::Struct(*id),
                Some(Ty::Enum { id, .. }) => TypeRes::Enum(*id),
                _ => self.lookup_type_path_pub(path, span),
            }
        } else {
            self.lookup_type_path_pub(path, span)
        };
        let TypeRes::Struct(sid) = tres else {
            self.bind_err_here(span, &path.join("::"));
            for (_, e, _) in fields {
                self.check_expr(e, None);
            }
            return Ty::Error;
        };
        let sdef = self.prog.structs[sid].clone();
        if sdef.is_tuple || sdef.is_unit {
            self.error(err_span(
                "E-RUST-TYPE",
                "type_check",
                format!("cannot construct `{}` with named fields", sdef.name),
                span,
                "use tuple-struct constructor syntax",
            ));
            return Ty::Error;
        }
        let mut subst_map: BTreeMap<String, Ty> = BTreeMap::new();
        if let Some(Ty::Struct { args, .. }) = expected {
            for (p, a) in sdef.type_params.iter().zip(args) {
                subst_map.insert(p.clone(), a.clone());
            }
        }
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        for (fname, fexpr, fspan) in fields {
            seen.insert(fname.as_str());
            let fi = sdef.fields.iter().find(|f| f.name == *fname).cloned();
            match fi {
                Some(fi) => {
                    self.check_field_vis(&fi, &sdef.module, fspan);
                    let fty = fi.ty.subst(&subst_map);
                    let got = self.check_expr(fexpr, Some(&fty));
                    collect_infer_bindings(&fty, &got, &sdef.type_params, &mut subst_map);
                }
                None => {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!("struct `{}` has no field `{fname}`", sdef.name),
                        fspan,
                        "remove the unknown field",
                    ));
                }
            }
        }
        if base.is_none() {
            for f in &sdef.fields {
                if !seen.contains(f.name.as_str()) {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!(
                            "missing field `{}` in struct literal of `{}`",
                            f.name, sdef.name
                        ),
                        span,
                        "provide every field or use `..base` functional update syntax",
                    ));
                    break;
                }
            }
        } else if let Some(b) = base {
            let bt = self.check_expr(b, expected);
            let _ = bt;
        }
        let final_args: Vec<Ty> = sdef
            .type_params
            .iter()
            .map(|p| subst_map.get(p).cloned().unwrap_or(Ty::Infer))
            .collect();
        Ty::Struct {
            id: sid,
            args: final_args,
        }
    }
}

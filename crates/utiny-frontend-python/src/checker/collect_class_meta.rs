use super::*;

impl<'a> ProjectChecker<'a> {
    pub(super) fn collect_class_meta(
        &self,
        module_id: &str,
        file: &str,
        cd: &ClassDef,
    ) -> ClassMeta {
        let mut bases = Vec::new();
        let mut is_protocol = false;
        for b in &cd.bases {
            let bname = base_expr_name(b);
            if bname == "Protocol" {
                is_protocol = true;
            }
            if !bname.is_empty() {
                bases.push(bname);
            }
        }
        if bases.is_empty() {
            bases.push("object".to_owned());
        }
        let mut tp_set: BTreeSet<String> = cd.type_params.iter().map(|t| t.name.clone()).collect();
        let mut fields = BTreeMap::new();
        let mut methods = BTreeMap::new();
        for stmt in &cd.body {
            match &stmt.kind {
                StmtKind::AnnAssign {
                    target, annotation, ..
                } => {
                    if let ExprKind::Name(fname) = &target.kind {
                        fields.insert(fname.clone(), self.parse_type_expr(annotation, &tp_set));
                    }
                }
                StmtKind::FunctionDef(fd) => {
                    for tp in &fd.type_params {
                        tp_set.insert(tp.name.clone());
                    }
                    let sig = self.build_func_sig(file, fd, &tp_set);
                    methods.insert(fd.name.clone(), sig);
                }
                _ => {}
            }
        }
        ClassMeta {
            qualname: cd.name.clone(),
            module_id: module_id.to_owned(),
            file: file.to_owned(),
            span: cd.name_span.clone(),
            bases,
            mro: Vec::new(),
            fields,
            methods,
            is_protocol,
        }
    }

    pub(super) fn solve_all_mros(&mut self) {
        let names: Vec<String> = self
            .classes
            .iter()
            .filter(|(_, c)| c.module_id != "builtins" && !c.qualname.contains('.'))
            .map(|(k, _)| k.clone())
            .collect();
        let mut resolved: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (k, c) in &self.classes {
            if !c.mro.is_empty() {
                resolved.insert(k.clone(), c.mro.clone());
            }
        }
        let mut visiting = BTreeSet::new();
        for name in &names {
            if !resolved.contains_key(name) {
                self.compute_c3_mro(name, &mut resolved, &mut visiting);
            }
        }
        for (name, mro) in resolved {
            if let Some(c) = self.classes.get_mut(&name) {
                c.mro = mro.clone();
                let full = format!("{}.{}", c.module_id, c.qualname);
                if let Some(fc) = self.classes.get_mut(&full) {
                    fc.mro = mro;
                }
            }
        }
    }

    fn compute_c3_mro(
        &mut self,
        name: &str,
        resolved: &mut BTreeMap<String, Vec<String>>,
        visiting: &mut BTreeSet<String>,
    ) -> Option<Vec<String>> {
        if let Some(existing) = resolved.get(name) {
            return Some(existing.clone());
        }
        let Some(cls) = self.classes.get(name).cloned() else {
            return Some(vec![name.to_owned(), "object".to_owned()]);
        };
        if !visiting.insert(name.to_owned()) {
            let diag = Diagnostic::user_source_with_span(
                "E-PY-MRO-INCONSISTENT",
                "type_check",
                format!("cyclic inheritance hierarchy involving class `{name}`"),
                SourceSpan {
                    file: cls.file.clone(),
                    start: cls.span.start,
                    end: cls.span.end,
                },
                "remove the circular base class inheritance",
            );
            self.bag.push_boxed(diag);
            return None;
        }

        let mut seqs: Vec<Vec<String>> = Vec::new();
        for base in &cls.bases {
            if let Some(bmro) = self.compute_c3_mro(base, resolved, visiting) {
                seqs.push(bmro);
            } else {
                visiting.remove(name);
                return None;
            }
        }
        seqs.push(cls.bases.clone());

        let mut out = vec![name.to_owned()];
        loop {
            seqs.retain(|s| !s.is_empty());
            if seqs.is_empty() {
                break;
            }
            let mut chosen: Option<String> = None;
            for seq in &seqs {
                let cand = &seq[0];
                let in_any_tail = seqs.iter().any(|s| s[1..].iter().any(|x| x == cand));
                if !in_any_tail {
                    chosen = Some(cand.clone());
                    break;
                }
            }
            if let Some(head) = chosen {
                if !out.contains(&head) {
                    out.push(head.clone());
                }
                for seq in &mut seqs {
                    if seq.first().is_some_and(|h| h == &head) {
                        seq.remove(0);
                    }
                }
            } else {
                let mut diag = Diagnostic::user_source_with_span(
                    "E-PY-MRO-INCONSISTENT",
                    "type_check",
                    format!(
                        "cannot create a consistent method resolution order (MRO) for class `{name}` with bases ({})",
                        cls.bases.join(", ")
                    ),
                    SourceSpan {
                        file: cls.file.clone(),
                        start: cls.span.start,
                        end: cls.span.end,
                    },
                    "reorder base classes so ancestor precedence is consistent across all parents",
                );
                for b in &cls.bases {
                    if let Some(bc) = self.classes.get(b) {
                        if bc.file != "<builtins>" {
                            diag.related.push(RelatedSpan::new(
                                bc.file.clone(),
                                bc.span.start,
                                bc.span.end,
                                format!("conflicting base class `{b}` defined here"),
                            ));
                        }
                    }
                }
                self.bag.push_boxed(diag);
                visiting.remove(name);
                return None;
            }
        }
        visiting.remove(name);
        resolved.insert(name.to_owned(), out.clone());
        Some(out)
    }

    pub(super) fn build_func_sig(
        &self,
        file: &str,
        fd: &FunctionDef,
        outer_tps: &BTreeSet<String>,
    ) -> FuncSig {
        let mut tps = outer_tps.clone();
        for tp in &fd.type_params {
            tps.insert(tp.name.clone());
        }
        let total_pos = fd.args.positional_count();
        let def_start = total_pos.saturating_sub(fd.args.defaults.len());
        let mut pos_params = Vec::new();
        for (idx, a) in fd.args.all_positional().enumerate() {
            let ty = a
                .annotation
                .as_ref()
                .map(|e| self.parse_type_expr(e, &tps))
                .unwrap_or(PyType::Any);
            pos_params.push((a.name.clone(), ty, idx >= def_start));
        }
        let mut kwonly_params = Vec::new();
        for (a, d) in fd.args.kwonlyargs.iter().zip(&fd.args.kw_defaults) {
            let ty = a
                .annotation
                .as_ref()
                .map(|e| self.parse_type_expr(e, &tps))
                .unwrap_or(PyType::Any);
            kwonly_params.push((a.name.clone(), ty, d.is_some()));
        }
        let return_type = fd
            .returns
            .as_ref()
            .map(|e| self.parse_type_expr(e, &tps))
            .unwrap_or(PyType::Any);
        FuncSig {
            name: fd.name.clone(),
            file: file.to_owned(),
            span: fd.name_span.clone(),
            posonly_count: fd.args.posonlyargs.len(),
            pos_params,
            kwonly_params,
            has_vararg: fd.args.vararg.is_some(),
            has_kwarg: fd.args.kwarg.is_some(),
            return_type,
            is_decorated: !fd.decorators.is_empty(),
            is_generator: stmts_contain_yield(&fd.body),
        }
    }
}

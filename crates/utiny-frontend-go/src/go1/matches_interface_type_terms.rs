use super::*;

impl GoTypeEnv {
    pub(super) fn matches_interface_type_terms(
        &self,
        iid: usize,
        arg_ty: &GoType,
        depth: usize,
    ) -> bool {
        if depth > 16 {
            return false;
        }
        let terms = &self.interfaces[iid].type_terms;
        if terms.is_empty() {
            return true;
        }
        terms.iter().any(|(tilde, term_ty)| {
            if let GoType::Interface(sub_id) = term_ty {
                return self.matches_interface_type_terms(*sub_id, arg_ty, depth + 1);
            }
            if *tilde {
                self.underlying(arg_ty) == self.underlying(term_ty)
            } else {
                arg_ty == term_ty
            }
        })
    }

    pub(crate) fn type_base_name(&self, ty: &GoType) -> Option<String> {
        match ty {
            GoType::Struct(id) => Some(self.structs[*id].name.clone()),
            GoType::Named(id) => Some(self.named[*id].name.clone()),
            _ => None,
        }
    }

    /// Resolves method `method_name` on `ty` (direct or promoted via anonymous struct embedding).
    /// Returns `(embed_path, method_info)`.
    pub(crate) fn resolve_method(
        &self,
        ty: &GoType,
        method_name: &str,
    ) -> Option<(Vec<(usize, usize)>, MethodSigInfo)> {
        let base_ty = match ty {
            GoType::Pointer(inner) => inner.as_ref(),
            other => other,
        };
        if let Some(tname) = self.type_base_name(base_ty) {
            if let Some(m) = self.methods.get(&(tname, method_name.to_owned())) {
                return Some((Vec::new(), m.clone()));
            }
        }
        // BFS over anonymous embedded fields if underlying is Struct
        let GoType::Struct(root_sid) = *self.underlying(base_ty) else {
            return None;
        };
        type EmbedPath = Vec<(usize, usize)>;
        let mut queue: VecDeque<(usize, EmbedPath, usize)> = VecDeque::new();
        queue.push_back((root_sid, Vec::new(), 0));
        let mut found_depth: Option<usize> = None;
        let mut matches: Vec<(EmbedPath, MethodSigInfo)> = Vec::new();
        while let Some((sid, path, depth)) = queue.pop_front() {
            if found_depth.is_some_and(|d| depth > d) {
                break;
            }
            for (fidx, f) in self.structs[sid].fields.iter().enumerate() {
                if !f.embedded {
                    continue;
                }
                let mut next_path = path.clone();
                next_path.push((sid, fidx));
                let fbase = match &f.ty {
                    GoType::Pointer(inner) => inner.as_ref(),
                    other => other,
                };
                if let Some(tname) = self.type_base_name(fbase) {
                    if let Some(m) = self.methods.get(&(tname, method_name.to_owned())) {
                        found_depth = Some(depth);
                        matches.push((next_path.clone(), m.clone()));
                        continue;
                    }
                }
                if let GoType::Struct(esid) = *self.underlying(fbase) {
                    queue.push_back((esid, next_path, depth + 1));
                }
            }
        }
        if matches.len() == 1 {
            matches.into_iter().next()
        } else {
            None
        }
    }

    /// Checks whether `concrete` implements interface `iface_id` and returns `Ok(itable_idx)`.
    pub(crate) fn check_interface_impl(
        &mut self,
        iface_id: usize,
        concrete: &GoType,
        file: &str,
        span: Range<usize>,
    ) -> Go1Result<Option<usize>> {
        let methods = self.interfaces[iface_id].methods.clone();
        if methods.is_empty() {
            return Ok(None);
        }
        let iface_ir = self.interfaces[iface_id].ir_id;
        let concrete_ir = self.intern_ir(concrete);
        if let Some(pos) = self
            .itables
            .iter()
            .position(|it| it.interface_ty == iface_ir && it.concrete_ty == concrete_ir)
        {
            return Ok(Some(pos));
        }
        let concrete_is_ptr = matches!(concrete, GoType::Pointer(_));
        let mut method_fns = Vec::with_capacity(methods.len());
        let mut issues: Vec<String> = Vec::new();
        for m in &methods {
            let fmt_sig = |env: &GoTypeEnv, name: &str, ps: &[GoType], rs: &[GoType]| -> String {
                let p_s: Vec<String> = ps.iter().map(|t| env.display_name(t)).collect();
                let r_s: Vec<String> = rs.iter().map(|t| env.display_name(t)).collect();
                match r_s.as_slice() {
                    [] => format!("{name}({})", p_s.join(", ")),
                    [one] => format!("{name}({}) {one}", p_s.join(", ")),
                    many => format!("{name}({}) ({})", p_s.join(", "), many.join(", ")),
                }
            };
            let Some((embed_path, info)) = self.resolve_method(concrete, &m.name) else {
                issues.push(format!(
                    "missing method `{}`",
                    fmt_sig(self, &m.name, &m.params, &m.results)
                ));
                continue;
            };
            if info.is_ptr_recv && !concrete_is_ptr {
                issues.push(format!(
                    "method `{}` has a pointer receiver (pass `&value` instead)",
                    m.name
                ));
                continue;
            }
            if info.params != m.params || info.results != m.results {
                issues.push(format!(
                    "wrong signature for method `{}`: expected `{}`, found `{}`",
                    m.name,
                    fmt_sig(self, &m.name, &m.params, &m.results),
                    fmt_sig(self, &m.name, &info.params, &info.results),
                ));
                continue;
            }
            let target_fn_idx = if embed_path.is_empty() && info.recv_ty == *concrete {
                info.fn_index
            } else {
                self.synthesize_method_wrapper(concrete, &embed_path, &info)
            };
            method_fns.push(target_fn_idx);
        }
        if !issues.is_empty() {
            let concrete_name = self.display_name(concrete);
            let iface_name = self.display_name(&GoType::Interface(iface_id));
            let mut err = go1_error(
                file,
                span,
                "E-TYPE-INTERFACE-IMPL",
                "type_check",
                format!(
                    "type `{concrete_name}` does not implement `{iface_name}`: {}",
                    issues.join("; ")
                ),
            );
            err.expected = Some(Box::new(iface_name.clone().into()));
            err.actual = Some(Box::new(concrete_name.clone().into()));
            for issue in &issues {
                err.note.push(issue.clone());
            }
            let iface_def = &self.interfaces[iface_id];
            if !iface_def.decl_file.is_empty() {
                err.related.push(
                    RelatedSpan::new(
                        &iface_def.decl_file,
                        iface_def.decl_span.start,
                        iface_def.decl_span.end,
                        format!("interface `{iface_name}` defined here"),
                    )
                    .with_kind("declaration"),
                );
            }
            let base = match concrete {
                GoType::Pointer(inner) => inner.as_ref(),
                other => other,
            };
            match *base {
                GoType::Struct(sid) => {
                    let sdef = &self.structs[sid];
                    if !sdef.file.is_empty() {
                        err.related.push(
                            RelatedSpan::new(
                                &sdef.file,
                                sdef.span.start,
                                sdef.span.end,
                                format!("type `{concrete_name}` declared here"),
                            )
                            .with_kind("declaration"),
                        );
                    }
                }
                GoType::Named(nid) => {
                    let ndef = &self.named[nid];
                    if !ndef.file.is_empty() {
                        err.related.push(
                            RelatedSpan::new(
                                &ndef.file,
                                ndef.span.start,
                                ndef.span.end,
                                format!("type `{concrete_name}` declared here"),
                            )
                            .with_kind("declaration"),
                        );
                    }
                }
                _ => {}
            }
            *err.help = vec![format!(
                "implement all required methods of `{iface_name}` on `{concrete_name}`"
            )];
            return Err(err);
        }
        let it_idx = self.itables.len();
        self.itables.push(ITableDef {
            interface_ty: iface_ir,
            concrete_ty: concrete_ir,
            methods: method_fns,
        });
        Ok(Some(it_idx))
    }
}

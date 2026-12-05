use super::*;

impl GoTypeEnv {
    /// Resolves a promoted embedded struct field path `[(struct_id, field_idx), ...]` for Go 1.27 struct literal keys.
    pub(crate) fn resolve_promoted_struct_field_path(
        &self,
        root_sid: usize,
        key: &str,
    ) -> Result<Option<Vec<(usize, usize)>>, &'static str> {
        let mut queue: VecDeque<(usize, Vec<(usize, usize)>)> = VecDeque::new();
        queue.push_back((root_sid, Vec::new()));
        let mut visited: BTreeSet<usize> = BTreeSet::new();
        let mut found_depth: Option<usize> = None;
        let mut matches: Vec<Vec<(usize, usize)>> = Vec::new();
        while let Some((sid, path)) = queue.pop_front() {
            let depth = path.len();
            if let Some(fd) = found_depth {
                if depth > fd {
                    break;
                }
            }
            if !visited.insert(sid) {
                continue;
            }
            let sdef = &self.structs[sid];
            for (idx, field) in sdef.fields.iter().enumerate() {
                if field.name == key {
                    let mut p = path.clone();
                    p.push((sid, idx));
                    found_depth = Some(depth);
                    matches.push(p);
                }
            }
            if found_depth.is_none() {
                for (idx, field) in sdef.fields.iter().enumerate() {
                    if !field.embedded {
                        continue;
                    }
                    let inner_sid = match self.underlying(&field.ty) {
                        GoType::Struct(id) => Some(*id),
                        GoType::Pointer(inner) => match self.underlying(inner) {
                            GoType::Struct(id) => Some(*id),
                            _ => None,
                        },
                        _ => None,
                    };
                    if let Some(sub_id) = inner_sid {
                        let mut p = path.clone();
                        p.push((sid, idx));
                        queue.push_back((sub_id, p));
                    }
                }
            }
        }
        match matches.len() {
            0 => Ok(None),
            1 => Ok(Some(matches.remove(0))),
            _ => Err("ambiguous promoted field"),
        }
    }

    #[allow(dead_code)]
    pub(crate) fn check_generic_constraint(
        &mut self,
        arg_ty: &GoType,
        constraint: &str,
        file: &str,
        span: Range<usize>,
    ) -> Go1Result<()> {
        self.check_generic_constraint_with_templates(arg_ty, constraint, None, file, span)
    }

    pub(crate) fn check_generic_constraint_with_templates(
        &mut self,
        arg_ty: &GoType,
        constraint: &str,
        templates: Option<&GenericTemplates<'_>>,
        file: &str,
        span: Range<usize>,
    ) -> Go1Result<()> {
        // Go 1.26: parameterized / self-referential generic interface constraint like `Adder[A]`
        if let Some(lb) = constraint.find('[') {
            if constraint.ends_with(']') {
                let base_name = constraint[..lb].trim();
                let args_str = &constraint[lb + 1..constraint.len() - 1];
                if let Some(tpls) = templates {
                    if let Some(tpl) = tpls.types.get(base_name) {
                        let mut resolved_args = Vec::new();
                        for piece in args_str.split(',') {
                            let piece = piece.trim();
                            if let Some(t) = self.lookup_type(piece) {
                                resolved_args.push(t);
                            } else {
                                return Err(go1_error(
                                    file,
                                    span,
                                    "E-TYPE-GENERIC-CONSTRAINT",
                                    "type_check",
                                    format!("unknown type {piece:?} in constraint {constraint}"),
                                ));
                            }
                        }
                        if resolved_args.len() != tpl.type_params.len() {
                            return Err(go1_error(
                                file,
                                span,
                                "E-TYPE-GENERIC-ARITY",
                                "type_check",
                                format!("constraint {constraint} has wrong type argument count"),
                            ));
                        }
                        let mangled = format!(
                            "{base_name}${}",
                            resolved_args
                                .iter()
                                .map(|t| self.display_name(t))
                                .collect::<Vec<_>>()
                                .join("$")
                        );
                        let iface_ty =
                            if let Some(ex) = self.instantiated_types.get(&mangled).cloned() {
                                ex
                            } else {
                                let mut saved = Vec::new();
                                for (tp, arg) in tpl.type_params.iter().zip(&resolved_args) {
                                    let prev = self.by_name.insert(tp.name.clone(), arg.clone());
                                    saved.push((tp.name.clone(), prev));
                                }
                                let built = instantiate_generic_type_struct_with_templates(
                                    &mangled,
                                    tpl,
                                    self,
                                    Some(tpls),
                                );
                                for (pname, prev) in saved {
                                    if let Some(p) = prev {
                                        self.by_name.insert(pname, p);
                                    } else {
                                        self.by_name.remove(&pname);
                                    }
                                }
                                let built = built?;
                                self.instantiated_types.insert(mangled, built.clone());
                                built
                            };
                        if let GoType::Interface(iid) = iface_ty {
                            if !self.interfaces[iid].type_terms.is_empty()
                                && !self.matches_interface_type_terms(iid, arg_ty, 0)
                            {
                                return Err(go1_error(
                                    file,
                                    span,
                                    "E-TYPE-GENERIC-CONSTRAINT",
                                    "type_check",
                                    format!(
                                        "type {} does not satisfy constraint {constraint}",
                                        self.display_name(arg_ty)
                                    ),
                                ));
                            }
                            if !self.interfaces[iid].methods.is_empty() {
                                self.check_interface_impl(iid, arg_ty, file, span.clone())
                                    .map_err(|mut err| {
                                        err.code = "E-TYPE-GENERIC-CONSTRAINT".to_owned();
                                        err
                                    })?;
                            }
                            return Ok(());
                        }
                    }
                }
            }
        }
        if constraint == "any" {
            return Ok(());
        }
        if constraint == "comparable" {
            if self.is_comparable(arg_ty) {
                return Ok(());
            }
            return Err(go1_error(
                file,
                span,
                "E-TYPE-GENERIC-CONSTRAINT",
                "type_check",
                format!(
                    "type {} does not satisfy comparable constraint",
                    self.display_name(arg_ty)
                ),
            ));
        }
        if constraint.contains('|') || constraint.starts_with('~') || constraint.starts_with('[') {
            let mut matched = false;
            for raw_term in constraint.split('|') {
                let (tilde, name) = if let Some(rest) = raw_term.strip_prefix('~') {
                    (true, rest.trim())
                } else {
                    (false, raw_term.trim())
                };
                let term_opt = if let Some(rest) = name.strip_prefix('[') {
                    if let Some(rb) = rest.find(']') {
                        let len_s = rest[..rb].trim();
                        let elem_s = rest[rb + 1..].trim();
                        if len_s.is_empty() {
                            self.lookup_type(elem_s).map(|e| GoType::Slice(Box::new(e)))
                        } else if let Ok(n) = len_s.parse::<u64>() {
                            self.lookup_type(elem_s)
                                .map(|e| GoType::Array(Box::new(e), n))
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                } else {
                    self.lookup_type(name)
                };
                if let Some(term_ty) = term_opt {
                    let ok = if tilde {
                        self.underlying(arg_ty) == self.underlying(&term_ty)
                    } else {
                        arg_ty == &term_ty
                    };
                    if ok {
                        matched = true;
                        break;
                    }
                }
            }
            if matched {
                return Ok(());
            }
            return Err(go1_error(
                file,
                span,
                "E-TYPE-GENERIC-CONSTRAINT",
                "type_check",
                format!(
                    "type {} does not satisfy constraint {constraint}",
                    self.display_name(arg_ty)
                ),
            ));
        }
        let Some(GoType::Interface(iid)) = self.lookup_type(constraint) else {
            return Err(go1_error(
                file,
                span,
                "E-TYPE-GENERIC-CONSTRAINT",
                "type_check",
                format!("unknown generic constraint {constraint:?}"),
            ));
        };
        if !self.interfaces[iid].type_terms.is_empty()
            && !self.matches_interface_type_terms(iid, arg_ty, 0)
        {
            return Err(go1_error(
                file,
                span,
                "E-TYPE-GENERIC-CONSTRAINT",
                "type_check",
                format!(
                    "type {} does not satisfy constraint {constraint}",
                    self.display_name(arg_ty)
                ),
            ));
        }
        if !self.interfaces[iid].methods.is_empty() {
            self.check_interface_impl(iid, arg_ty, file, span.clone())
                .map_err(|mut err| {
                    err.code = "E-TYPE-GENERIC-CONSTRAINT".to_owned();
                    err
                })?;
        }
        Ok(())
    }
}

use super::*;

impl<'a> Sema<'a> {
    pub fn instantiate_class_or_alias_template(
        &mut self,
        base_name: &str,
        args: &[TemplateArgVal],
        call_span: &Span,
    ) -> CppType {
        // Decision 27 stopgap (r2 action 11, R2-03): the bundled virtual
        // <type_traits> carries deliberately wrong placeholder bodies for
        // conditional (always selects T), make_unsigned(_t) (always
        // unsigned long), remove_reference (identity) and is_unsigned
        // (always true). Instantiating any of them would silently produce
        // a wrong value, so reject at the instantiation point instead.
        // is_same / is_pointer are real partial specializations and stay
        // usable. Bare-name match also rejects unqualified spellings; a
        // user-defined template sharing one of these names is rejected
        // too, accepted as part of the stopgap.
        const APPROX_TYPE_TRAITS: [&str; 5] = [
            "conditional",
            "make_unsigned",
            "make_unsigned_t",
            "remove_reference",
            "is_unsigned",
        ];
        let bare = base_name.rsplit("::").next().unwrap_or(base_name);
        if APPROX_TYPE_TRAITS.contains(&bare) {
            self.bag.push_boxed(utiny_frontend_spi::unsupported_feature(
                self.file,
                call_span.clone(),
                "cpp.type-traits",
                &format!("std::{bare} from <type_traits> is not implemented; the bundled header only carries a placeholder body that would silently produce a wrong value"),
                "avoid this type trait or track its real implementation",
            ));
            return CppType::Error;
        }

        // 1. Built-in STL templates
        if let Some(stl_ty) = self.try_instantiate_stl_template(base_name, args, call_span) {
            return stl_ty;
        }

        // 2. Alias template
        if let Some(at) = self.alias_templates.get(base_name).cloned() {
            let mut subst = BTreeMap::new();
            for (i, p) in at.params.iter().enumerate() {
                match p {
                    TemplateParam::Type { name, default, .. } => {
                        // Defaults may reference earlier parameter names
                        // ([temp.param]): resolve under the prefix mapping.
                        let val = match args.get(i).cloned() {
                            Some(v) => Some(v),
                            None => default.as_ref().map(|d| {
                                let prev =
                                    std::mem::replace(&mut self.current_tsubst, subst.clone());
                                let tv = TemplateArgVal::Type(self.resolve_type(d));
                                self.current_tsubst = prev;
                                tv
                            }),
                        };
                        if let Some(v) = val {
                            subst.insert(name.clone(), v);
                        }
                    }
                    TemplateParam::NonType { name, default, .. } => {
                        let val = args.get(i).cloned().or_else(|| {
                            default
                                .as_ref()
                                .and_then(|e| self.eval_const_expr(e))
                                .and_then(|c| c.as_i64())
                                .map(TemplateArgVal::Int)
                        });
                        if let Some(v) = val {
                            subst.insert(name.clone(), v);
                        }
                    }
                }
            }
            let prev = std::mem::replace(&mut self.current_tsubst, subst);
            let res = self.resolve_type(&at.target);
            self.current_tsubst = prev;
            return res;
        }

        // 3. User class template (primary + explicit full + partial specializations!)
        let Some(defs) = self.class_templates.get(base_name).cloned() else {
            self.emit_error(
                "E-CPP-BIND",
                call_span.clone(),
                format!("undeclared class template '{base_name}'"),
                "define or #include the template before instantiating it",
            );
            return CppType::Error;
        };

        // Depth check (SPEC-CPP-001: hard cap 64 -> E-CPP-TEMPLATE-DEPTH!)
        if self.inst_stack.len() >= MAX_TEMPLATE_DEPTH {
            self.template_depth_hit = true;
            self.emit_error(
                "E-CPP-TEMPLATE-DEPTH",
                call_span.clone(),
                format!(
                    "template instantiation depth exceeded limit ({MAX_TEMPLATE_DEPTH}) while instantiating '{base_name}<{}>'",
                    args.iter().map(TemplateArgVal::display).collect::<Vec<_>>().join(", ")
                ),
                "add a base specialization or reduce recursive template depth",
            );
            return CppType::Error;
        }

        // Fill trailing defaults from primary template so canonical instantiated name is normalized
        let primary = defs
            .iter()
            .find(|d| d.decl.partial_spec_args.is_none())
            .or_else(|| defs.first())
            .expect("template def");
        let mut full_args = args.to_vec();
        if full_args.len() < primary.decl.template_params.len() {
            // Defaults may reference earlier parameter names ([temp.param]):
            // seed the substitution map with the explicit prefix, extending it
            // as each defaulted parameter is resolved.
            let mut prefix: BTreeMap<String, TemplateArgVal> = BTreeMap::new();
            for (i, p) in primary.decl.template_params.iter().enumerate() {
                if i >= full_args.len() {
                    break;
                }
                let name = match p {
                    TemplateParam::Type { name, .. } => name.clone(),
                    TemplateParam::NonType { name, .. } => name.clone(),
                };
                prefix.insert(name, full_args[i].clone());
            }
            let prev = std::mem::replace(&mut self.current_tsubst, prefix);
            for p in &primary.decl.template_params[full_args.len()..] {
                match p {
                    TemplateParam::Type {
                        name,
                        default: Some(dty),
                        ..
                    } => {
                        let v = TemplateArgVal::Type(self.resolve_type(dty));
                        self.current_tsubst.insert(name.clone(), v.clone());
                        full_args.push(v);
                    }
                    TemplateParam::NonType {
                        name,
                        default: Some(de),
                        ..
                    } => {
                        let v = self
                            .eval_const_expr(de)
                            .and_then(|c| c.as_i64())
                            .unwrap_or(0);
                        self.current_tsubst
                            .insert(name.clone(), TemplateArgVal::Int(v));
                        full_args.push(TemplateArgVal::Int(v));
                    }
                    _ => break,
                }
            }
            self.current_tsubst = prev;
        }

        let args_disp = full_args
            .iter()
            .map(TemplateArgVal::display)
            .collect::<Vec<_>>()
            .join(", ");
        let inst_name = format!("{base_name}<{args_disp}>");
        if self.instantiated_classes.contains(&inst_name) {
            return CppType::Class(inst_name);
        }

        // Select best matching template: (1) explicit full spec, (2) most-specific partial spec, (3) primary!
        let mut chosen: Option<(usize, &ClassTemplateDef, BTreeMap<String, TemplateArgVal>)> = None;
        for def in &defs {
            if let Some(ref pat_args) = def.decl.partial_spec_args {
                if let Some((score, bindings)) =
                    self.match_template_spec(&def.decl.template_params, pat_args, &full_args)
                {
                    let is_full = def.decl.template_params.is_empty();
                    let rank = if is_full { usize::MAX } else { score + 1 };
                    if chosen.as_ref().is_none_or(|(best_r, _, _)| rank > *best_r) {
                        chosen = Some((rank, def, bindings));
                    }
                }
            } else if chosen.is_none() {
                let mut bindings = BTreeMap::new();
                for (i, p) in def.decl.template_params.iter().enumerate() {
                    if let Some(val) = full_args.get(i) {
                        let pname = match p {
                            TemplateParam::Type { name, .. }
                            | TemplateParam::NonType { name, .. } => name.clone(),
                        };
                        bindings.insert(pname, val.clone());
                    }
                }
                chosen = Some((0, def, bindings));
            }
        }

        let Some((_, chosen_def, mut bindings)) = chosen else {
            self.emit_error(
                "E-CPP-TEMPLATE-INST",
                call_span.clone(),
                format!("no matching template specialization for '{inst_name}'"),
                "check template argument count and types",
            );
            return CppType::Error;
        };

        // C++ [temp.local]: the injected-class-name — a bare `S` inside the
        // definition of `S<T>` itself — names the current specialization.
        // Seed the binding map so member signatures resolve `S&` to
        // `S<int>&` at registration time instead of falling to E-CPP-BIND.
        let simple = base_name.rsplit("::").next().unwrap_or(base_name);
        bindings
            .entry(simple.to_owned())
            .or_insert_with(|| TemplateArgVal::Type(CppType::Class(inst_name.clone())));

        self.instantiated_classes.insert(inst_name.clone());
        self.inst_stack.push(InstFrame {
            label: inst_name.clone(),
            call_span: call_span.clone(),
            def_span: chosen_def.decl.span.clone(),
        });
        let prev_ns = std::mem::replace(&mut self.current_ns, chosen_def.namespace.clone());
        let mut concrete_decl = chosen_def.decl.clone();
        concrete_decl.template_params.clear();
        concrete_decl.partial_spec_args = None;
        self.register_concrete_class(&inst_name, &concrete_decl, &bindings);
        self.current_ns = prev_ns;
        self.inst_stack.pop();

        CppType::Class(inst_name)
    }

    fn match_template_spec(
        &mut self,
        tparams: &[TemplateParam],
        pat_args: &[TemplateArg],
        concrete_args: &[TemplateArgVal],
    ) -> Option<(usize, BTreeMap<String, TemplateArgVal>)> {
        if pat_args.len() != concrete_args.len() {
            return None;
        }
        let param_names: BTreeSet<&str> = tparams
            .iter()
            .map(|p| match p {
                TemplateParam::Type { name, .. } | TemplateParam::NonType { name, .. } => {
                    name.as_str()
                }
            })
            .collect();
        let mut bindings = BTreeMap::new();
        let mut score = 0_usize;
        for (pat, conc) in pat_args.iter().zip(concrete_args) {
            score += self.match_single_template_arg(&param_names, pat, conc, &mut bindings)?;
        }
        Some((score, bindings))
    }

    fn match_single_template_arg(
        &mut self,
        param_names: &BTreeSet<&str>,
        pat: &TemplateArg,
        conc: &TemplateArgVal,
        bindings: &mut BTreeMap<String, TemplateArgVal>,
    ) -> Option<usize> {
        match (pat, conc) {
            (TemplateArg::Type(pte), TemplateArgVal::Type(cty)) => {
                self.match_type_pattern(param_names, pte, cty, bindings)
            }
            (TemplateArg::Expr(pe), TemplateArgVal::Int(cv)) => {
                if let ExprKind::Ident(qn) = &pe.kind {
                    if !qn.global && qn.segments.len() == 1 {
                        let nm = &qn.segments[0].name;
                        if param_names.contains(nm.as_str()) {
                            if let Some(prev) = bindings.get(nm) {
                                return match prev {
                                    TemplateArgVal::Int(pv) if pv == cv => Some(2),
                                    _ => None,
                                };
                            }
                            bindings.insert(nm.clone(), TemplateArgVal::Int(*cv));
                            return Some(0);
                        }
                    }
                }
                let pval = self.eval_const_expr(pe)?.as_i64()?;
                if pval == *cv { Some(3) } else { None }
            }
            _ => None,
        }
    }
}

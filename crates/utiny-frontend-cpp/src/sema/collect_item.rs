use super::*;

impl<'a> Sema<'a> {
    pub fn collect_item(&mut self, item: &Item) {
        match item {
            Item::Unsupported { feature, msg, span } => {
                self.emit_unsupported(span.clone(), feature, msg.clone());
            }
            Item::Namespace { name, items, .. } => {
                let prev_anon = self.in_anon_ns;
                let seg = match name {
                    Some(n) => n.clone(),
                    None => {
                        self.in_anon_ns = true;
                        let id = self.next_anon_ns_id;
                        self.next_anon_ns_id += 1;
                        format!("__anon_ns_{id}")
                    }
                };
                self.current_ns.push(seg.clone());
                if name.is_none() {
                    self.using_namespaces.push(self.current_ns.clone());
                }
                self.collect_items(items);
                self.current_ns.pop();
                self.in_anon_ns = prev_anon;
            }
            Item::UsingNamespace { path, .. } => {
                self.using_namespaces.push(path.clone());
            }
            Item::UsingDecl { path, .. } => {
                if let Some(last) = path.last() {
                    self.using_decls.insert(last.clone(), path.join("::"));
                }
            }
            Item::UsingAlias {
                name,
                template_params,
                target,
                ..
            } => {
                let qn = self.qualify(name);
                if !template_params.is_empty() {
                    self.alias_templates.insert(
                        qn,
                        AliasTemplateDef {
                            namespace: self.current_ns.clone(),
                            name: name.clone(),
                            params: template_params.clone(),
                            target: target.clone(),
                        },
                    );
                } else {
                    let ty = self.resolve_type(target);
                    self.type_aliases.insert(qn, ty);
                }
            }
            Item::Typedef { name, target, .. } => {
                let qn = self.qualify(name);
                let ty = self.resolve_type(target);
                self.type_aliases.insert(qn, ty);
            }
            Item::Enum {
                name,
                is_class,
                underlying,
                variants,
                span,
            } => {
                let qn = self.qualify(name);
                let u_ty = underlying
                    .as_ref()
                    .map(|t| self.resolve_type(t))
                    .unwrap_or(CppType::Int);
                let mut map = BTreeMap::new();
                let mut next_val = 0_i64;
                for v in variants {
                    let val = if let Some(ref expr) = v.value {
                        self.eval_const_expr(expr)
                            .and_then(|c| c.as_i64())
                            .unwrap_or(next_val)
                    } else {
                        next_val
                    };
                    map.insert(v.name.clone(), val);
                    self.enum_consts
                        .insert(format!("{qn}::{}", v.name), (qn.clone(), val));
                    if !is_class {
                        let unscoped = self.qualify(&v.name);
                        self.enum_consts.insert(unscoped, (qn.clone(), val));
                    }
                    next_val = val.wrapping_add(1);
                }
                self.enums.insert(
                    qn.clone(),
                    EnumInfo {
                        qualified_name: qn,
                        is_class: *is_class,
                        underlying: u_ty,
                        variants: map,
                        span: span.clone(),
                    },
                );
            }
            Item::Class(cd) => {
                let qn = self.qualify(&cd.name);
                if !cd.template_params.is_empty() || cd.partial_spec_args.is_some() {
                    self.class_templates
                        .entry(qn)
                        .or_default()
                        .push(ClassTemplateDef {
                            namespace: self.current_ns.clone(),
                            decl: cd.clone(),
                        });
                } else {
                    self.register_concrete_class(&qn, cd, &BTreeMap::new());
                }
            }
            Item::Function(fd) => {
                if !fd.template_params.is_empty() {
                    let base_name = match &fd.name {
                        FuncName::Ident(n) => self.qualify(n),
                        _ => self.qualify("__op"),
                    };
                    let owner = if !fd.qualifier_path.is_empty() {
                        Some(self.qualify_segments(&fd.qualifier_path))
                    } else {
                        None
                    };
                    self.func_templates
                        .entry(base_name)
                        .or_default()
                        .push(FuncTemplateDef {
                            namespace: self.current_ns.clone(),
                            owner_class: owner,
                            decl: fd.clone(),
                        });
                } else if !fd.qualifier_path.is_empty() {
                    self.register_out_of_line_method(fd);
                } else {
                    self.register_free_function(fd);
                }
            }
            Item::GlobalVar(vars) => {
                for v in vars {
                    let qn = self.qualify(&v.name);
                    let mut ty = self.resolve_type(&v.ty);
                    let const_val = match &v.init {
                        Some(VarInit::Assign(e)) => self.eval_const_expr(e),
                        Some(VarInit::Direct(es)) | Some(VarInit::Brace(es)) if es.len() == 1 => {
                            self.eval_const_expr(&es[0])
                        }
                        _ => None,
                    };
                    if ty == CppType::Error {
                        if let Some(ref cv) = const_val {
                            ty = match cv {
                                ConstVal::Int(_) => CppType::Int,
                                ConstVal::UInt(_) => CppType::ULong,
                                ConstVal::Float(_) => CppType::Double,
                                ConstVal::Bool(_) => CppType::Bool,
                            };
                        }
                    }
                    if v.is_constexpr && const_val.is_none() {
                        self.emit_error(
                            "E-CPP-CONSTEXPR",
                            v.span.clone(),
                            format!("constexpr variable '{}' requires a constant initializer", v.name),
                            "initialize constexpr variables with a compile-time constant expression",
                        );
                    }
                    self.global_vars.insert(
                        qn.clone(),
                        GlobalVarInfo {
                            qualified_name: qn,
                            ty,
                            is_const: v.ty.is_const || v.is_constexpr,
                            is_constexpr: v.is_constexpr,
                            const_val,
                            span: v.span.clone(),
                        },
                    );
                }
            }
            Item::StaticAssert { cond, msg, span } => match self.eval_const_expr(cond) {
                Some(cv) if cv.as_bool() => {}
                Some(_) => {
                    let m = msg
                        .as_deref()
                        .unwrap_or("static_assert condition evaluated to false");
                    self.emit_error(
                        "E-CPP-CONSTEXPR",
                        span.clone(),
                        format!("static_assert failed: {m}"),
                        "ensure the compile-time assertion condition evaluates to true",
                    );
                }
                None => {
                    self.emit_error(
                        "E-CPP-CONSTEXPR",
                        span.clone(),
                        "static_assert condition is not a constant expression",
                        "use a compile-time constant expression in static_assert",
                    );
                }
            },
            Item::ExternBlock { items, .. } => {
                self.collect_items(items);
            }
        }
    }

    pub(super) fn qualify_segments(&self, segs: &[QualifiedSeg]) -> String {
        let joined: Vec<String> = segs.iter().map(|s| s.name.clone()).collect();
        let raw = joined.join("::");
        if self.classes.contains_key(&raw) {
            return raw;
        }
        let q = self.qualify(&raw);
        if self.classes.contains_key(&q) {
            return q;
        }
        q
    }
}

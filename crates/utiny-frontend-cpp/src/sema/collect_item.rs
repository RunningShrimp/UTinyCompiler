use super::*;

impl<'a> Sema<'a> {
    pub fn collect_item(&mut self, item: &Item) {
        match item {
            Item::Unsupported { feature, msg, span } => {
                self.emit_unsupported(span.clone(), feature, msg.clone());
            }
            Item::Namespace {
                name,
                items,
                is_inline,
                ..
            } if *is_inline => {
                // C++ [namespace.def]: an inline namespace is transparent for
                // qualified lookup — members are reachable as if declared in
                // the enclosing namespace. Register without pushing the name.
                self.collect_items(items);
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
                    self.type_aliases.insert(qn, ty.clone());
                    // Local aliases inside function bodies resolve by bare
                    // name ([basic.lookup.unqual]); register the plain form
                    // alongside the qualified key.
                    self.type_aliases.insert(name.clone(), ty);
                }
            }
            Item::Typedef { name, target, .. } => {
                let qn = self.qualify(name);
                let ty = self.resolve_type(target);
                self.type_aliases.insert(qn, ty.clone());
                self.type_aliases.insert(name.clone(), ty);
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
                    let qualified_const = format!("{qn}::{}", v.name);
                    self.enum_consts.insert(qualified_const, (qn.clone(), val));
                    // Bare-name lookup also covers namespace- and class-scope
                    // enums: unqualified references inside member functions and
                    // the enclosing namespace resolve to plain names (C++
                    // [basic.lookup.unqual]). Bare-name registration is the
                    // accepted approximation; collisions overwrite by design.
                    self.enum_consts.insert(v.name.clone(), (qn.clone(), val));
                    let unscoped = self.qualify(&v.name);
                    self.enum_consts.insert(unscoped, (qn.clone(), val));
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
                // Function-body class definitions (FMT_STRING macro generates
                // a same-named local class per use site): keep the class type
                // known locally but never pollute the file-scope class table,
                // otherwise two bodies trip E-CPP-REDEF (N-67).
                if cd.name == "FMT_COMPILE_STRING" || qn.ends_with("FMT_COMPILE_STRING") {
                    // Class type stays body-local: no file-scope registration
                    // (the arms' `return` below keeps the caller loop single).
                    // Register ONCE — each FMT_STRING expansion yields an
                    // identical local class, and register_concrete_class would
                    // emit E-CPP-REDEF on the second body (N-67).
                    if !self.classes.contains_key(&qn) {
                        self.register_concrete_class(&qn, cd, &self.current_tsubst.clone());
                    }
                }
                if cd.name == "FMT_COMPILE_STRING" {
                } else if !cd.template_params.is_empty() || cd.partial_spec_args.is_some() {
                    self.class_templates
                        .entry(qn)
                        .or_default()
                        .push(ClassTemplateDef {
                            namespace: self.current_ns.clone(),
                            decl: cd.clone(),
                        });
                } else {
                    // [temp.local]: a local class inside a template function
                    // body captures the enclosing instantiation's bindings,
                    // so its members may name the template parameters.
                    let tsubst = self.current_tsubst.clone();
                    self.register_concrete_class(&qn, cd, &tsubst);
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
                    // Review r2 stopgaps R2-01/R2-02 (decision 27): the VM
                    // materializes namespace-scope variables at every function
                    // entry, so mutable globals silently read stale values across
                    // calls and array globals hit a broken read path. Reject both
                    // outright; const/constexpr scalar globals stay accepted.
                    // `extern` declarations without an initializer are
                    // interface, not storage; virtual <name> stdlib headers
                    // rely on them, so pure declarations stay accepted too.
                    let is_array = matches!(ty, CppType::Array { .. });
                    let is_pure_declaration = v.is_extern && v.init.is_none();
                    // Stmt::LocalItem replays collect_item on function-body
                    // items whose trailing variables arrive as Item::GlobalVar
                    // (check/stmt.rs); those are locals, so only the single
                    // top-level walk owns the file-scope verdict.
                    if self.collecting_toplevel
                        && !is_pure_declaration
                        && ((!v.ty.is_const && !v.is_constexpr) || is_array)
                    {
                        let (feature, what) = if is_array {
                            ("global.array", "an array global")
                        } else {
                            ("mutable.global", "a mutable namespace-scope variable")
                        };
                        self.bag.push_boxed(utiny_frontend_spi::unsupported_feature(
                            self.file,
                            v.span.clone(),
                            feature,
                            &format!("'{qn}' is {what}; only const scalar globals are supported"),
                            "use a const scalar global or a function-local variable instead",
                        ));
                    }
                    self.global_vars.insert(
                        qn.clone(),
                        GlobalVarInfo {
                            qualified_name: qn,
                            ty,
                            raw_init: v.init.clone(),
                            init_expr: None,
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

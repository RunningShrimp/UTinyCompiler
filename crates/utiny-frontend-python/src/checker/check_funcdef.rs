use super::*;

impl<'a, 'b> ModuleChecker<'a, 'b> {
    pub(super) fn check_funcdef(&mut self, fd: &FunctionDef) {
        // Check decorators in enclosing scope
        let mut is_overload = false;
        for dec in &fd.decorators {
            self.check_expr(dec);
            if matches!(&dec.kind, ExprKind::Name(n) if n == "overload") {
                is_overload = true;
            }
        }
        // Check default expressions in enclosing scope + warn on mutable default literals
        for d in &fd.args.defaults {
            self.check_expr(d);
            self.check_mutable_default(d);
        }
        for d in fd.args.kw_defaults.iter().flatten() {
            self.check_expr(d);
            self.check_mutable_default(d);
        }

        // Bind function name in enclosing scope
        self.bind_var(
            &fd.name,
            PyType::Callable,
            false,
            fd.name_span.clone(),
            None,
            false,
            false,
            None,
        );
        // Mark nested functions as read if decorated or at module/class scope
        if self.scopes.len() <= 2 || !fd.decorators.is_empty() {
            if let Some(b) = self.cur_scope_mut().bindings.get_mut(&fd.name) {
                b.reads += 1;
            }
        }

        let mut tp_set = self.current_type_params();
        for tp in &fd.type_params {
            tp_set.insert(tp.name.clone());
        }
        let return_type = fd
            .returns
            .as_ref()
            .map(|e| self.proj.parse_type_expr(e, &tp_set))
            .unwrap_or(PyType::Any);
        let is_gen = stmts_contain_yield(&fd.body);

        let mut fn_scope = Scope {
            kind: ScopeKind::Function,
            bindings: BTreeMap::new(),
            globals: BTreeSet::new(),
            nonlocals: BTreeSet::new(),
            all_assigned: collect_assigned_in_func(&fd.body),
            type_params: fd.type_params.iter().map(|t| t.name.clone()).collect(),
        };

        let all_args: Vec<&super::super::ast::Arg> = fd
            .args
            .posonlyargs
            .iter()
            .chain(&fd.args.args)
            .chain(fd.args.vararg.iter())
            .chain(&fd.args.kwonlyargs)
            .chain(fd.args.kwarg.iter())
            .collect();

        for arg in all_args {
            if arg.name.is_empty() {
                continue;
            }
            let (ty, annotated, ann_span) = if let Some(ann) = &arg.annotation {
                (
                    self.proj.parse_type_expr(ann, &tp_set),
                    true,
                    Some(ann.span.clone()),
                )
            } else {
                (PyType::Any, false, None)
            };
            fn_scope.bindings.insert(
                arg.name.clone(),
                VarBinding {
                    ty,
                    annotated,
                    decl_span: arg.span.clone(),
                    ann_span,
                    reads: 0,
                    is_param: true,
                    is_import: false,
                    const_seq_len: None,
                    mutated: false,
                },
            );
        }

        self.scopes.push(fn_scope);
        self.func_stack.push(FuncContext {
            return_type: return_type.clone(),
            return_span: fd.returns.as_ref().map(|e| e.span.clone()),
            is_generator: is_gen,
            in_try_catches: Vec::new(),
        });

        self.check_stmt_list(&fd.body);

        // Missing return path check on annotated non-None, non-Any, non-generator, non-stub functions
        let is_stub = is_overload || self.in_class_protocol || is_stub_body(&fd.body);
        if !is_stub && !is_gen && !return_type.allows_none() && !stmts_always_terminate(&fd.body) {
            let end_pos = fd.body.last().map_or(fd.name_span.end, |s| s.span.end);
            let mut diag = Diagnostic::user_source_with_span(
                "E-PY-MISSING-RETURN",
                "type_check",
                format!(
                    "function `{}` declares return type `{}` but may exit without returning a value",
                    fd.name,
                    return_type.display()
                ),
                SourceSpan {
                    file: self.pm.file.clone(),
                    start: fd.name_span.start,
                    end: end_pos.max(fd.name_span.end),
                },
                "add a fallback `return` statement on all paths or widen the return annotation with `| None`",
            );
            if let Some(ret_e) = &fd.returns {
                diag.related.push(RelatedSpan::new(
                    self.pm.file.clone(),
                    ret_e.span.start,
                    ret_e.span.end,
                    format!("return type `{}` declared here", return_type.display()),
                ));
            }
            self.proj.bag.push_boxed(diag);
        }

        self.func_stack.pop();
        let finished = self.scopes.pop().expect("fn scope");

        if !is_stub {
            for (name, binding) in finished.bindings {
                if name.starts_with('_') || binding.reads > 0 {
                    continue;
                }
                if binding.is_param {
                    if name == "self" || name == "cls" {
                        continue;
                    }
                    // Exempt dunder method params like `__exit__(self, exc_type, exc_val, tb)`
                    if fd.name.starts_with("__") && fd.name.ends_with("__") {
                        continue;
                    }
                    self.proj.bag.push_boxed(Diagnostic::warning_with_span(
                        "W-PY-UNUSED-PARAM",
                        "type_check",
                        format!("unused parameter `{name}` in function `{}`", fd.name),
                        SourceSpan {
                            file: self.pm.file.clone(),
                            start: binding.decl_span.start,
                            end: binding.decl_span.end,
                        },
                        format!("prefix intentionally unused parameter with `_`: `_{name}`"),
                    ));
                } else if !binding.is_import {
                    self.proj.bag.push_boxed(Diagnostic::warning_with_span(
                        "W-PY-UNUSED-LOCAL",
                        "type_check",
                        format!("local variable `{name}` is assigned but never used"),
                        SourceSpan {
                            file: self.pm.file.clone(),
                            start: binding.decl_span.start,
                            end: binding.decl_span.end,
                        },
                        format!("remove the unused variable or rename it to `_{name}`"),
                    ));
                }
            }
        }
    }

    fn check_mutable_default(&mut self, expr: &Expr) {
        let is_mutable = match &expr.kind {
            ExprKind::List(_) | ExprKind::Dict { .. } | ExprKind::Set(_) => true,
            ExprKind::Call { func, .. } => matches!(
                &func.kind,
                ExprKind::Name(n) if matches!(n.as_str(), "list" | "dict" | "set")
            ),
            _ => false,
        };
        if is_mutable {
            self.proj.bag.push_boxed(Diagnostic::warning_with_span(
                "W-PY-DEFAULT-MUTABLE",
                "type_check",
                "mutable default argument literal is shared across calls",
                SourceSpan {
                    file: self.pm.file.clone(),
                    start: expr.span.start,
                    end: expr.span.end,
                },
                "use `None` as default and initialize a fresh container inside the function body",
            ));
        }
    }

    pub(super) fn check_classdef(&mut self, cd: &ClassDef) {
        for dec in &cd.decorators {
            self.check_expr(dec);
        }
        for b in &cd.bases {
            self.check_expr(b);
        }
        for kw in &cd.keywords {
            if kw.name.as_deref() == Some("metaclass") {
                self.proj.push_unsupported(
                    &self.pm.file,
                    kw.span.clone(),
                    "custom `metaclass=` is outside deterministic `py3/0.1`",
                    "use standard class inheritance or `@dataclass` instead of custom metaclasses",
                );
            }
            self.check_expr(&kw.value);
        }
        self.bind_var(
            &cd.name,
            PyType::Class(cd.name.clone()),
            false,
            cd.name_span.clone(),
            None,
            false,
            false,
            None,
        );
        if let Some(b) = self.cur_scope_mut().bindings.get_mut(&cd.name) {
            b.reads += 1;
        }
        let prev_proto = self.in_class_protocol;
        self.in_class_protocol = cd.bases.iter().any(|b| base_expr_name(b) == "Protocol");

        let cls_scope = Scope {
            kind: ScopeKind::Class,
            bindings: BTreeMap::new(),
            globals: BTreeSet::new(),
            nonlocals: BTreeSet::new(),
            all_assigned: BTreeSet::new(),
            type_params: cd.type_params.iter().map(|t| t.name.clone()).collect(),
        };
        self.scopes.push(cls_scope);
        self.check_stmt_list(&cd.body);
        self.scopes.pop();
        self.in_class_protocol = prev_proto;
    }
}

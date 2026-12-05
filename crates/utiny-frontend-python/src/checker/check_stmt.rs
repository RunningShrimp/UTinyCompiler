use super::*;

impl<'a, 'b> ModuleChecker<'a, 'b> {
    pub(super) fn check_stmt(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::Pass | StmtKind::Break | StmtKind::Continue => {}
            StmtKind::Expr(e) => {
                self.check_expr(e);
            }
            StmtKind::Global(names) => {
                for (n, _) in names {
                    self.cur_scope_mut().globals.insert(n.clone());
                }
            }
            StmtKind::Nonlocal(names) => {
                for (n, sp) in names {
                    let is_param = self.cur_scope().bindings.get(n).is_some_and(|b| b.is_param);
                    if is_param {
                        self.proj.bag.push_boxed(Diagnostic::user_source_with_span(
                            "E-PY-NONLOCAL",
                            "type_check",
                            format!("name `{n}` is a parameter and cannot be declared `nonlocal`"),
                            SourceSpan {
                                file: self.pm.file.clone(),
                                start: sp.start,
                                end: sp.end,
                            },
                            "rename either the parameter or the outer variable",
                        ));
                        continue;
                    }
                    let mut found_enclosing = false;
                    // Search enclosing function scopes (excluding module scope index 0 and current scope)
                    for idx in (1..self.scopes.len().saturating_sub(1)).rev() {
                        if self.scopes[idx].kind == ScopeKind::Function
                            && (self.scopes[idx].bindings.contains_key(n)
                                || self.scopes[idx].all_assigned.contains(n))
                        {
                            found_enclosing = true;
                            if let Some(b) = self.scopes[idx].bindings.get_mut(n) {
                                b.reads += 1;
                            }
                            break;
                        }
                    }
                    if !found_enclosing {
                        self.proj.bag.push_boxed(Diagnostic::user_source_with_span(
                            "E-PY-NONLOCAL",
                            "type_check",
                            format!("no binding for nonlocal `{n}` found in any enclosing function scope"),
                            SourceSpan {
                                file: self.pm.file.clone(),
                                start: sp.start,
                                end: sp.end,
                            },
                            "bind the variable in an enclosing `def` or use `global` for module-level state",
                        ));
                    } else {
                        self.cur_scope_mut().nonlocals.insert(n.clone());
                    }
                }
            }
            StmtKind::Import(aliases) => {
                for a in aliases {
                    let bound = a
                        .asname
                        .clone()
                        .unwrap_or_else(|| a.name.split('.').next().unwrap_or(&a.name).to_owned());
                    let is_exempt = a.name == "__future__"
                        || self.pm.is_pkg_init
                        || self.all_exports.contains(&bound);
                    self.bind_var(
                        &bound,
                        PyType::Any,
                        false,
                        a.span.clone(),
                        None,
                        false,
                        !is_exempt,
                        None,
                    );
                }
            }
            StmtKind::ImportFrom {
                level,
                module,
                names,
            } => {
                let is_future = *level == 0 && module.as_deref() == Some("__future__");
                let resolved_mod = resolve_relative_module(
                    &self.pm.module_id,
                    self.pm.is_pkg_init,
                    *level,
                    module.as_deref(),
                );
                for a in names {
                    if a.name == "*" {
                        if let Some(ref target) = resolved_mod {
                            if let Some(exps) = self.proj.mod_exports.get(target).cloned() {
                                for sym in exps {
                                    if !sym.starts_with('_') {
                                        self.bind_var(
                                            &sym,
                                            PyType::Any,
                                            false,
                                            a.span.clone(),
                                            None,
                                            false,
                                            false,
                                            None,
                                        );
                                    }
                                }
                            }
                        }
                        continue;
                    }
                    let bound = a.asname.clone().unwrap_or_else(|| a.name.clone());
                    let is_exempt =
                        is_future || self.pm.is_pkg_init || self.all_exports.contains(&bound);
                    let mut sym_ty = PyType::Any;
                    if let Some(ref target) = resolved_mod {
                        if let Some(sig) = self
                            .proj
                            .mod_funcs
                            .get(target)
                            .and_then(|m| m.get(&a.name))
                            .cloned()
                        {
                            self.imported_funcs.insert(bound.clone(), sig);
                            sym_ty = PyType::Callable;
                        }
                    }
                    self.bind_var(
                        &bound,
                        sym_ty,
                        false,
                        a.span.clone(),
                        None,
                        false,
                        !is_exempt,
                        None,
                    );
                }
            }
            StmtKind::TypeAlias {
                name, name_span, ..
            } => {
                self.bind_var(
                    name,
                    PyType::Any,
                    false,
                    name_span.clone(),
                    None,
                    false,
                    false,
                    None,
                );
            }
            StmtKind::Assign { targets, value } => {
                let val_ty = self.check_expr(value);
                let seq_len = literal_seq_len(value);
                for t in targets {
                    self.check_assign_target(t, &val_ty, &value.span, seq_len.clone());
                }
            }
            StmtKind::AnnAssign {
                target,
                annotation,
                value,
            } => {
                let tps = self.current_type_params();
                let ann_ty = self.proj.parse_type_expr(annotation, &tps);
                if let Some(val) = value {
                    let val_ty = self.check_expr(val);
                    self.check_annotated_value(&val_ty, val, &ann_ty, &annotation.span);
                    let seq_len = literal_seq_len(val);
                    if let ExprKind::Name(name) = &target.kind {
                        self.bind_var(
                            name,
                            ann_ty,
                            true,
                            target.span.clone(),
                            Some(annotation.span.clone()),
                            false,
                            false,
                            seq_len,
                        );
                    } else {
                        self.check_assign_target(target, &ann_ty, &val.span, seq_len);
                    }
                } else if let ExprKind::Name(name) = &target.kind {
                    self.bind_var(
                        name,
                        ann_ty,
                        true,
                        target.span.clone(),
                        Some(annotation.span.clone()),
                        false,
                        false,
                        None,
                    );
                }
            }
            StmtKind::AugAssign { target, op, value } => {
                let lhs_ty = self.check_expr(target);
                let rhs_ty = self.check_expr(value);
                let _ = self.check_binop_types(*op, &lhs_ty, &rhs_ty, &stmt.span, value);
                if let ExprKind::Name(n) = &target.kind {
                    self.mark_var_mutated(n);
                }
            }
            StmtKind::Delete(targets) => {
                for t in targets {
                    match &t.kind {
                        ExprKind::Subscript { value, slice } => {
                            self.check_expr(value);
                            self.check_expr(slice);
                            if let ExprKind::Name(n) = &value.kind {
                                self.mark_var_mutated(n);
                            }
                        }
                        ExprKind::Attribute { value, .. } => {
                            self.check_expr(value);
                        }
                        ExprKind::Name(_) => {}
                        _ => {
                            self.check_expr(t);
                        }
                    }
                }
            }
            StmtKind::Return(opt_val) => {
                let val_ty = match opt_val {
                    Some(e) => self.check_expr(e),
                    None => PyType::None,
                };
                if let Some(fc) = self.func_stack.last().cloned() {
                    if !fc.is_generator && !self.proj.is_compatible(&val_ty, &fc.return_type) {
                        let sp = opt_val
                            .as_ref()
                            .map_or_else(|| stmt.span.clone(), |e| e.span.clone());
                        let mut diag = Diagnostic::user_source_with_span(
                            "E-PY-RETURN-TYPE",
                            "type_check",
                            format!(
                                "incompatible return type: expected `{}`, found `{}`",
                                fc.return_type.display(),
                                val_ty.display()
                            ),
                            SourceSpan {
                                file: self.pm.file.clone(),
                                start: sp.start,
                                end: sp.end,
                            },
                            format!(
                                "return a value of type `{}` or update the function return annotation",
                                fc.return_type.display()
                            ),
                        );
                        diag.expected = Some(Box::new(fc.return_type.display().into()));
                        diag.actual = Some(Box::new(val_ty.display().into()));
                        if let Some(rsp) = fc.return_span {
                            diag.related.push(RelatedSpan::new(
                                self.pm.file.clone(),
                                rsp.start,
                                rsp.end,
                                format!("return type `{}` declared here", fc.return_type.display()),
                            ));
                        }
                        self.proj.bag.push_boxed(diag);
                    }
                }
            }
            StmtKind::Raise { exc, cause } => {
                if let Some(e) = exc {
                    self.check_expr(e);
                }
                if let Some(c) = cause {
                    self.check_expr(c);
                }
            }
            StmtKind::Assert { test, msg } => {
                self.check_expr(test);
                if let Some(m) = msg {
                    self.check_expr(m);
                }
            }
            StmtKind::If { test, body, orelse } => {
                if is_type_checking_guard(test) {
                    // Only check runtime else branch; TYPE_CHECKING is False at runtime
                    self.check_stmt_list(orelse);
                    return;
                }
                if !self.is_entry && is_main_name_guard(test) {
                    self.check_stmt_list(orelse);
                    return;
                }
                self.check_expr(test);
                if let Some(c) = eval_const_bool(test) {
                    self.proj.bag.push_boxed(Diagnostic::warning_with_span(
                        "W-PY-CONST-CONDITION",
                        "type_check",
                        format!(
                            "`if` condition is always `{}`",
                            if c { "True" } else { "False" }
                        ),
                        SourceSpan {
                            file: self.pm.file.clone(),
                            start: test.span.start,
                            end: test.span.end,
                        },
                        "simplify or remove the constant branch condition",
                    ));
                }
                self.check_stmt_list(body);
                self.check_stmt_list(orelse);
            }
            StmtKind::While { test, body, orelse } => {
                self.check_expr(test);
                if let Some(false) = eval_const_bool(test) {
                    self.proj.bag.push_boxed(Diagnostic::warning_with_span(
                        "W-PY-CONST-CONDITION",
                        "type_check",
                        "`while` condition is always `False`",
                        SourceSpan {
                            file: self.pm.file.clone(),
                            start: test.span.start,
                            end: test.span.end,
                        },
                        "remove the dead `while False:` loop",
                    ));
                }
                self.check_stmt_list(body);
                self.check_stmt_list(orelse);
            }
            StmtKind::For {
                target,
                iter,
                body,
                orelse,
            } => {
                let iter_ty = self.check_expr(iter);
                let elem_ty = iter_elem_type(&iter_ty);
                self.check_assign_target(target, &elem_ty, &iter.span, None);
                self.check_stmt_list(body);
                self.check_stmt_list(orelse);
            }
            StmtKind::With { items, body } => {
                for item in items {
                    self.check_expr(&item.context_expr);
                    if let Some(var) = &item.optional_vars {
                        self.check_assign_target(var, &PyType::Any, &item.context_expr.span, None);
                    }
                }
                self.check_stmt_list(body);
            }
            StmtKind::Try {
                body,
                handlers,
                orelse,
                finalbody,
            } => {
                let mut caught = BTreeSet::new();
                for h in handlers {
                    match &h.typ {
                        None => {
                            caught.insert("*".to_owned());
                        }
                        Some(t) => collect_exc_names(t, &mut caught),
                    }
                }
                let pushed = if let Some(fc) = self.func_stack.last_mut() {
                    fc.in_try_catches.push(caught.clone());
                    true
                } else {
                    // Module-level try
                    self.func_stack.push(FuncContext {
                        return_type: PyType::Any,
                        return_span: None,
                        is_generator: false,
                        in_try_catches: vec![caught],
                    });
                    false
                };
                self.check_stmt_list(body);
                if pushed {
                    if let Some(fc) = self.func_stack.last_mut() {
                        fc.in_try_catches.pop();
                    }
                } else {
                    self.func_stack.pop();
                }
                for h in handlers {
                    if let Some(t) = &h.typ {
                        self.check_expr(t);
                    }
                    if let Some((ename, esp)) = &h.name {
                        self.bind_var(
                            ename,
                            PyType::Any,
                            false,
                            esp.clone(),
                            None,
                            false,
                            false,
                            None,
                        );
                        // Exception variable binding may be intentionally unused in logging/rethrow
                        if let Some(b) = self.cur_scope_mut().bindings.get_mut(ename) {
                            b.reads += 1;
                        }
                    }
                    self.check_stmt_list(&h.body);
                }
                self.check_stmt_list(orelse);
                self.check_stmt_list(finalbody);
            }
            StmtKind::FunctionDef(fd) => self.check_funcdef(fd),
            StmtKind::ClassDef(cd) => self.check_classdef(cd),
        }
    }
}

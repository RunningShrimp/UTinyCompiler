use super::*;

pub(super) fn collect_stmt_facts(stmts: &[Stmt], facts: &mut FuncFacts, in_class_body: bool) {
    for s in stmts {
        match &s.kind {
            StmtKind::FunctionDef(fd) => {
                if !in_class_body {
                    facts.assigned.insert(fd.name.clone());
                }
                // Decorators and defaults evaluate in the CURRENT scope.
                for d in &fd.decorators {
                    collect_expr_reads(d, &mut facts.reads);
                }
                for d in &fd.args.defaults {
                    collect_expr_reads(d, &mut facts.reads);
                }
                for d in fd.args.kw_defaults.iter().flatten() {
                    collect_expr_reads(d, &mut facts.reads);
                }
                // Nested function body has its own scope: skip.
            }
            StmtKind::ClassDef(cd) => {
                if !in_class_body {
                    facts.assigned.insert(cd.name.clone());
                }
                for d in &cd.decorators {
                    collect_expr_reads(d, &mut facts.reads);
                }
                for b in &cd.bases {
                    collect_expr_reads(b, &mut facts.reads);
                }
                for k in &cd.keywords {
                    collect_expr_reads(&k.value, &mut facts.reads);
                }
                // Class body reads count as enclosing reads (they execute eagerly here),
                // but class-body assignments land in the class namespace, not locals.
                collect_stmt_facts(&cd.body, facts, true);
            }
            StmtKind::Assign { targets, value } => {
                collect_expr_reads(value, &mut facts.reads);
                for t in targets {
                    if !in_class_body {
                        collect_target_names(t, &mut facts.assigned);
                    }
                    collect_expr_reads(t, &mut facts.reads);
                }
            }
            StmtKind::AugAssign { target, value, .. } => {
                collect_expr_reads(value, &mut facts.reads);
                collect_expr_reads(target, &mut facts.reads);
                if !in_class_body {
                    collect_target_names(target, &mut facts.assigned);
                }
            }
            StmtKind::AnnAssign {
                target,
                annotation: _,
                value,
            } => {
                if let Some(v) = value {
                    collect_expr_reads(v, &mut facts.reads);
                }
                if !in_class_body {
                    collect_target_names(target, &mut facts.assigned);
                }
            }
            StmtKind::TypeAlias { name, value, .. } => {
                if !in_class_body {
                    facts.assigned.insert(name.clone());
                }
                collect_expr_reads(value, &mut facts.reads);
            }
            StmtKind::For {
                target,
                iter,
                body,
                orelse,
            } => {
                collect_expr_reads(iter, &mut facts.reads);
                if !in_class_body {
                    collect_target_names(target, &mut facts.assigned);
                }
                collect_stmt_facts(body, facts, in_class_body);
                collect_stmt_facts(orelse, facts, in_class_body);
            }
            StmtKind::While { test, body, orelse } => {
                collect_expr_reads(test, &mut facts.reads);
                collect_stmt_facts(body, facts, in_class_body);
                collect_stmt_facts(orelse, facts, in_class_body);
            }
            StmtKind::If { test, body, orelse } => {
                collect_expr_reads(test, &mut facts.reads);
                collect_stmt_facts(body, facts, in_class_body);
                collect_stmt_facts(orelse, facts, in_class_body);
            }
            StmtKind::With { items, body } => {
                for it in items {
                    collect_expr_reads(&it.context_expr, &mut facts.reads);
                    if !in_class_body {
                        if let Some(v) = &it.optional_vars {
                            collect_target_names(v, &mut facts.assigned);
                        }
                    }
                }
                collect_stmt_facts(body, facts, in_class_body);
            }
            StmtKind::Try {
                body,
                handlers,
                orelse,
                finalbody,
            } => {
                collect_stmt_facts(body, facts, in_class_body);
                for h in handlers {
                    if let Some(t) = &h.typ {
                        collect_expr_reads(t, &mut facts.reads);
                    }
                    if !in_class_body {
                        if let Some((n, _)) = &h.name {
                            facts.assigned.insert(n.clone());
                        }
                    }
                    collect_stmt_facts(&h.body, facts, in_class_body);
                }
                collect_stmt_facts(orelse, facts, in_class_body);
                collect_stmt_facts(finalbody, facts, in_class_body);
            }
            StmtKind::Raise { exc, cause } => {
                if let Some(e) = exc {
                    collect_expr_reads(e, &mut facts.reads);
                }
                if let Some(c) = cause {
                    collect_expr_reads(c, &mut facts.reads);
                }
            }
            StmtKind::Assert { test, msg } => {
                collect_expr_reads(test, &mut facts.reads);
                if let Some(m) = msg {
                    collect_expr_reads(m, &mut facts.reads);
                }
            }
            StmtKind::Import(aliases) => {
                if !in_class_body {
                    for a in aliases {
                        if a.name != "__future__" {
                            facts.assigned.insert(
                                a.asname.clone().unwrap_or_else(|| {
                                    a.name.split('.').next().unwrap().to_owned()
                                }),
                            );
                        }
                    }
                }
            }
            StmtKind::ImportFrom {
                level: _,
                module,
                names,
            } => {
                if !in_class_body && module.as_deref() != Some("__future__") {
                    for a in names {
                        if a.name != "*" {
                            facts
                                .assigned
                                .insert(a.asname.clone().unwrap_or_else(|| a.name.clone()));
                        }
                    }
                }
            }
            StmtKind::Global(names) => {
                for (n, _) in names {
                    facts.globals.insert(n.clone());
                }
            }
            StmtKind::Nonlocal(names) => {
                for (n, _) in names {
                    facts.nonlocals.insert(n.clone());
                }
            }
            StmtKind::Delete(targets) => {
                for t in targets {
                    collect_expr_reads(t, &mut facts.reads);
                }
            }
            StmtKind::Return(Some(e)) | StmtKind::Expr(e) => {
                collect_expr_reads(e, &mut facts.reads);
            }
            StmtKind::Return(None) | StmtKind::Pass | StmtKind::Break | StmtKind::Continue => {}
        }
    }
}

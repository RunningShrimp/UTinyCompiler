use super::*;

pub(super) fn collect_assigned_in_func(stmts: &[Stmt]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for s in stmts {
        match &s.kind {
            StmtKind::Assign { targets, .. } => {
                for t in targets {
                    collect_target_names(t, &mut out);
                }
            }
            StmtKind::AnnAssign { target, .. } | StmtKind::AugAssign { target, .. } => {
                collect_target_names(target, &mut out);
            }
            StmtKind::FunctionDef(fd) => {
                out.insert(fd.name.clone());
            }
            StmtKind::ClassDef(cd) => {
                out.insert(cd.name.clone());
            }
            StmtKind::Import(aliases) => {
                for a in aliases {
                    out.insert(
                        a.asname.clone().unwrap_or_else(|| {
                            a.name.split('.').next().unwrap_or(&a.name).to_owned()
                        }),
                    );
                }
            }
            StmtKind::ImportFrom { names, .. } => {
                for a in names {
                    if a.name != "*" {
                        out.insert(a.asname.clone().unwrap_or_else(|| a.name.clone()));
                    }
                }
            }
            StmtKind::For {
                target,
                body,
                orelse,
                ..
            } => {
                collect_target_names(target, &mut out);
                out.extend(collect_assigned_in_func(body));
                out.extend(collect_assigned_in_func(orelse));
            }
            StmtKind::If { body, orelse, .. } | StmtKind::While { body, orelse, .. } => {
                out.extend(collect_assigned_in_func(body));
                out.extend(collect_assigned_in_func(orelse));
            }
            StmtKind::With { items, body } => {
                for it in items {
                    if let Some(v) = &it.optional_vars {
                        collect_target_names(v, &mut out);
                    }
                }
                out.extend(collect_assigned_in_func(body));
            }
            StmtKind::Try {
                body,
                handlers,
                orelse,
                finalbody,
            } => {
                out.extend(collect_assigned_in_func(body));
                for h in handlers {
                    if let Some((n, _)) = &h.name {
                        out.insert(n.clone());
                    }
                    out.extend(collect_assigned_in_func(&h.body));
                }
                out.extend(collect_assigned_in_func(orelse));
                out.extend(collect_assigned_in_func(finalbody));
            }
            _ => {}
        }
    }
    out
}

pub fn stmts_contain_yield(stmts: &[Stmt]) -> bool {
    for s in stmts {
        match &s.kind {
            StmtKind::FunctionDef(_) | StmtKind::ClassDef(_) => {}
            StmtKind::Expr(e) | StmtKind::Return(Some(e)) => {
                if expr_contains_yield(e) {
                    return true;
                }
            }
            StmtKind::Assign { value, .. } | StmtKind::AugAssign { value, .. } => {
                if expr_contains_yield(value) {
                    return true;
                }
            }
            StmtKind::AnnAssign { value: Some(v), .. } => {
                if expr_contains_yield(v) {
                    return true;
                }
            }
            StmtKind::If { test, body, orelse } | StmtKind::While { test, body, orelse } => {
                if expr_contains_yield(test)
                    || stmts_contain_yield(body)
                    || stmts_contain_yield(orelse)
                {
                    return true;
                }
            }
            StmtKind::For {
                iter, body, orelse, ..
            } => {
                if expr_contains_yield(iter)
                    || stmts_contain_yield(body)
                    || stmts_contain_yield(orelse)
                {
                    return true;
                }
            }
            StmtKind::With { items, body } => {
                if items.iter().any(|i| expr_contains_yield(&i.context_expr))
                    || stmts_contain_yield(body)
                {
                    return true;
                }
            }
            StmtKind::Try {
                body,
                handlers,
                orelse,
                finalbody,
            } if (stmts_contain_yield(body)
                || handlers.iter().any(|h| stmts_contain_yield(&h.body))
                || stmts_contain_yield(orelse)
                || stmts_contain_yield(finalbody)) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

pub(super) fn expr_contains_yield(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Yield(_) | ExprKind::YieldFrom(_) => true,
        ExprKind::Lambda { .. }
        | ExprKind::GeneratorExp { .. }
        | ExprKind::ListComp { .. }
        | ExprKind::SetComp { .. }
        | ExprKind::DictComp { .. } => false,
        ExprKind::BoolOp { values, .. } => values.iter().any(expr_contains_yield),
        ExprKind::NamedExpr { value, .. }
        | ExprKind::UnaryOp { operand: value, .. }
        | ExprKind::Starred(value)
        | ExprKind::Attribute { value, .. } => expr_contains_yield(value),
        ExprKind::BinOp { left, right, .. } => {
            expr_contains_yield(left) || expr_contains_yield(right)
        }
        ExprKind::IfExp { test, body, orelse } => {
            expr_contains_yield(test) || expr_contains_yield(body) || expr_contains_yield(orelse)
        }
        ExprKind::Compare {
            left, comparators, ..
        } => expr_contains_yield(left) || comparators.iter().any(expr_contains_yield),
        ExprKind::Call {
            func,
            args,
            keywords,
        } => {
            expr_contains_yield(func)
                || args.iter().any(expr_contains_yield)
                || keywords.iter().any(|k| expr_contains_yield(&k.value))
        }
        ExprKind::List(es) | ExprKind::Tuple(es) | ExprKind::Set(es) => {
            es.iter().any(expr_contains_yield)
        }
        ExprKind::Dict { keys, values } => {
            keys.iter().flatten().any(expr_contains_yield) || values.iter().any(expr_contains_yield)
        }
        ExprKind::Subscript { value, slice } => {
            expr_contains_yield(value) || expr_contains_yield(slice)
        }
        _ => false,
    }
}

pub(super) fn is_stub_body(stmts: &[Stmt]) -> bool {
    if stmts.is_empty() {
        return true;
    }
    stmts.iter().all(|s| match &s.kind {
        StmtKind::Pass => true,
        StmtKind::Expr(e) => matches!(
            e.kind,
            ExprKind::Constant(Constant::Ellipsis | Constant::Str(_))
        ),
        StmtKind::Raise { exc: Some(e), .. } => matches!(
            &e.kind,
            ExprKind::Name(n) if n == "NotImplementedError"
        ) || matches!(
            &e.kind,
            ExprKind::Call { func, .. } if matches!(&func.kind, ExprKind::Name(n) if n == "NotImplementedError")
        ),
        _ => false,
    })
}

pub(super) fn stmts_always_terminate(stmts: &[Stmt]) -> bool {
    stmts.iter().any(stmt_always_terminates)
}

pub(super) fn stmt_always_terminates(stmt: &Stmt) -> bool {
    match &stmt.kind {
        StmtKind::Return(_) | StmtKind::Raise { .. } | StmtKind::Break | StmtKind::Continue => true,
        StmtKind::If { test, body, orelse } => match eval_const_bool(test) {
            Some(true) => stmts_always_terminate(body),
            Some(false) => stmts_always_terminate(orelse),
            None => {
                !orelse.is_empty() && stmts_always_terminate(body) && stmts_always_terminate(orelse)
            }
        },
        StmtKind::While { test, body, .. } => {
            eval_const_bool(test) == Some(true) && !stmts_contain_break(body)
        }
        StmtKind::With { body, .. } => stmts_always_terminate(body),
        StmtKind::Try {
            body,
            handlers,
            orelse,
            finalbody,
        } => {
            if stmts_always_terminate(finalbody) {
                return true;
            }
            let body_or_else = stmts_always_terminate(body) || stmts_always_terminate(orelse);
            body_or_else && handlers.iter().all(|h| stmts_always_terminate(&h.body))
        }
        _ => false,
    }
}

pub(super) fn stmts_contain_break(stmts: &[Stmt]) -> bool {
    for s in stmts {
        match &s.kind {
            StmtKind::Break => return true,
            StmtKind::For { .. }
            | StmtKind::While { .. }
            | StmtKind::FunctionDef(_)
            | StmtKind::ClassDef(_) => {}
            StmtKind::If { body, orelse, .. } => {
                if stmts_contain_break(body) || stmts_contain_break(orelse) {
                    return true;
                }
            }
            StmtKind::With { body, .. } => {
                if stmts_contain_break(body) {
                    return true;
                }
            }
            StmtKind::Try {
                body,
                handlers,
                orelse,
                finalbody,
            } if (stmts_contain_break(body)
                || handlers.iter().any(|h| stmts_contain_break(&h.body))
                || stmts_contain_break(orelse)
                || stmts_contain_break(finalbody)) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

use super::*;

// ============================================================================
// Site discovery
// ============================================================================

pub(super) fn discover_sites_in_stmts<'a>(
    stmts: &'a [Stmt],
    module_idx: usize,
    parent: Option<usize>,
    prefix: &str,
    class_ctx: Option<&str>,
    sites: &mut Vec<FnSite<'a>>,
) {
    let mut lambda_n = 0usize;
    let mut genexp_n = 0usize;
    for s in stmts {
        discover_sites_in_stmt(
            s,
            module_idx,
            parent,
            prefix,
            class_ctx,
            &mut lambda_n,
            &mut genexp_n,
            sites,
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn discover_sites_in_stmt<'a>(
    s: &'a Stmt,
    module_idx: usize,
    parent: Option<usize>,
    prefix: &str,
    class_ctx: Option<&str>,
    lambda_n: &mut usize,
    genexp_n: &mut usize,
    sites: &mut Vec<FnSite<'a>>,
) {
    match &s.kind {
        StmtKind::FunctionDef(fd) => {
            let ir_name = format!("{prefix}{}", fd.name);
            let idx = sites.len();
            sites.push(FnSite {
                ir_name: ir_name.clone(),
                module_idx,
                parent,
                body: FnBody::Def(fd),
                is_generator: stmts_contain_yield(&fd.body),
                span: fd.name_span.clone(),
                enclosing_class: class_ctx.map(str::to_owned),
                scope: ScopeInfo::default(),
                fn_index: 0,
                step_index: 0,
            });
            let child_prefix = format!("{ir_name}.");
            discover_sites_in_stmts(&fd.body, module_idx, Some(idx), &child_prefix, None, sites);
        }
        StmtKind::ClassDef(cd) => {
            let class_prefix = format!("{prefix}{}.", cd.name);
            discover_sites_in_stmts(
                &cd.body,
                module_idx,
                parent,
                &class_prefix,
                Some(cd.name.as_str()),
                sites,
            );
        }
        StmtKind::For {
            body,
            orelse,
            iter,
            target,
        } => {
            discover_sites_in_expr(
                iter, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            discover_sites_in_expr(
                target, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            discover_sites_in_stmts(body, module_idx, parent, prefix, class_ctx, sites);
            discover_sites_in_stmts(orelse, module_idx, parent, prefix, class_ctx, sites);
        }
        StmtKind::While { test, body, orelse } => {
            discover_sites_in_expr(
                test, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            discover_sites_in_stmts(body, module_idx, parent, prefix, class_ctx, sites);
            discover_sites_in_stmts(orelse, module_idx, parent, prefix, class_ctx, sites);
        }
        StmtKind::If { test, body, orelse } => {
            discover_sites_in_expr(
                test, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            discover_sites_in_stmts(body, module_idx, parent, prefix, class_ctx, sites);
            discover_sites_in_stmts(orelse, module_idx, parent, prefix, class_ctx, sites);
        }
        StmtKind::With { items, body } => {
            for it in items {
                discover_sites_in_expr(
                    &it.context_expr,
                    module_idx,
                    parent,
                    prefix,
                    class_ctx,
                    lambda_n,
                    genexp_n,
                    sites,
                );
            }
            discover_sites_in_stmts(body, module_idx, parent, prefix, class_ctx, sites);
        }
        StmtKind::Try {
            body,
            handlers,
            orelse,
            finalbody,
        } => {
            discover_sites_in_stmts(body, module_idx, parent, prefix, class_ctx, sites);
            for h in handlers {
                if let Some(t) = &h.typ {
                    discover_sites_in_expr(
                        t, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                    );
                }
                discover_sites_in_stmts(&h.body, module_idx, parent, prefix, class_ctx, sites);
            }
            discover_sites_in_stmts(orelse, module_idx, parent, prefix, class_ctx, sites);
            discover_sites_in_stmts(finalbody, module_idx, parent, prefix, class_ctx, sites);
        }
        StmtKind::Assign { targets, value } => {
            discover_sites_in_expr(
                value, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            for t in targets {
                discover_sites_in_expr(
                    t, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
        }
        StmtKind::AugAssign { target, value, .. } => {
            discover_sites_in_expr(
                value, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            discover_sites_in_expr(
                target, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
        }
        StmtKind::AnnAssign { target, value, .. } => {
            if let Some(v) = value {
                discover_sites_in_expr(
                    v, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
            discover_sites_in_expr(
                target, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
        }
        StmtKind::TypeAlias { value, .. } => {
            discover_sites_in_expr(
                value, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
        }
        StmtKind::Raise { exc, cause } => {
            if let Some(e) = exc {
                discover_sites_in_expr(
                    e, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
            if let Some(c) = cause {
                discover_sites_in_expr(
                    c, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
        }
        StmtKind::Assert { test, msg } => {
            discover_sites_in_expr(
                test, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            if let Some(m) = msg {
                discover_sites_in_expr(
                    m, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
        }
        StmtKind::Return(Some(e)) | StmtKind::Expr(e) => {
            discover_sites_in_expr(
                e, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
        }
        StmtKind::Delete(targets) => {
            for t in targets {
                discover_sites_in_expr(
                    t, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
        }
        _ => {}
    }
}

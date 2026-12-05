use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn discover_sites_in_expr<'a>(
    e: &'a Expr,
    module_idx: usize,
    parent: Option<usize>,
    prefix: &str,
    class_ctx: Option<&str>,
    lambda_n: &mut usize,
    genexp_n: &mut usize,
    sites: &mut Vec<FnSite<'a>>,
) {
    match &e.kind {
        ExprKind::Lambda { args, body } => {
            let ir_name = format!("{prefix}<lambda{lambda_n}>");
            *lambda_n += 1;
            let idx = sites.len();
            sites.push(FnSite {
                ir_name: ir_name.clone(),
                module_idx,
                parent,
                body: FnBody::Lambda(args, body),
                is_generator: false,
                span: e.span.clone(),
                enclosing_class: class_ctx.map(str::to_owned),
                scope: ScopeInfo::default(),
                fn_index: 0,
                step_index: 0,
            });
            let child_prefix = format!("{ir_name}.");
            discover_sites_in_expr(
                body,
                module_idx,
                Some(idx),
                &child_prefix,
                None,
                &mut 0,
                &mut 0,
                sites,
            );
        }
        ExprKind::GeneratorExp { elt, generators } => {
            let ir_name = format!("{prefix}<genexp{genexp_n}>");
            *genexp_n += 1;
            let idx = sites.len();
            sites.push(FnSite {
                ir_name: ir_name.clone(),
                module_idx,
                parent,
                body: FnBody::GenExp(elt, generators),
                is_generator: true,
                span: e.span.clone(),
                enclosing_class: class_ctx.map(str::to_owned),
                scope: ScopeInfo::default(),
                fn_index: 0,
                step_index: 0,
            });
            let child_prefix = format!("{ir_name}.");
            discover_sites_in_expr(
                elt,
                module_idx,
                Some(idx),
                &child_prefix,
                None,
                &mut 0,
                &mut 0,
                sites,
            );
        }
        ExprKind::BoolOp { values, .. } => {
            for v in values {
                discover_sites_in_expr(
                    v, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
        }
        ExprKind::NamedExpr { value, .. } => discover_sites_in_expr(
            value, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
        ),
        ExprKind::BinOp { left, right, .. } => {
            discover_sites_in_expr(
                left, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            discover_sites_in_expr(
                right, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
        }
        ExprKind::UnaryOp { operand, .. } => discover_sites_in_expr(
            operand, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
        ),
        ExprKind::IfExp { test, body, orelse } => {
            discover_sites_in_expr(
                test, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            discover_sites_in_expr(
                body, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            discover_sites_in_expr(
                orelse, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
        }
        ExprKind::Dict { keys, values } => {
            for k in keys.iter().flatten() {
                discover_sites_in_expr(
                    k, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
            for v in values {
                discover_sites_in_expr(
                    v, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
        }
        ExprKind::Set(elts) | ExprKind::List(elts) | ExprKind::Tuple(elts) => {
            for x in elts {
                discover_sites_in_expr(
                    x, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
        }
        ExprKind::ListComp { elt, generators } | ExprKind::SetComp { elt, generators } => {
            discover_sites_in_expr(
                elt, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            for g in generators {
                discover_sites_in_expr(
                    &g.iter, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
                for c in &g.ifs {
                    discover_sites_in_expr(
                        c, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                    );
                }
            }
        }
        ExprKind::DictComp {
            key,
            value,
            generators,
        } => {
            discover_sites_in_expr(
                key, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            discover_sites_in_expr(
                value, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            for g in generators {
                discover_sites_in_expr(
                    &g.iter, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
                for c in &g.ifs {
                    discover_sites_in_expr(
                        c, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                    );
                }
            }
        }
        ExprKind::Yield(Some(x)) | ExprKind::YieldFrom(x) => discover_sites_in_expr(
            x, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
        ),
        ExprKind::Yield(None) => {}
        ExprKind::Compare {
            left, comparators, ..
        } => {
            discover_sites_in_expr(
                left, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            for c in comparators {
                discover_sites_in_expr(
                    c, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
        }
        ExprKind::Call {
            func,
            args,
            keywords,
        } => {
            discover_sites_in_expr(
                func, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            for a in args {
                discover_sites_in_expr(
                    a, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
            for k in keywords {
                discover_sites_in_expr(
                    &k.value, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
        }
        ExprKind::JoinedStr(parts) => {
            for p in parts {
                if let FStringPart::FormattedValue {
                    expr, format_spec, ..
                } = p
                {
                    discover_sites_in_expr(
                        expr, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                    );
                    if let Some(spec) = format_spec {
                        for sp in spec {
                            if let FStringPart::FormattedValue { expr, .. } = sp {
                                discover_sites_in_expr(
                                    expr, module_idx, parent, prefix, class_ctx, lambda_n,
                                    genexp_n, sites,
                                );
                            }
                        }
                    }
                }
            }
        }
        ExprKind::Attribute { value, .. } => discover_sites_in_expr(
            value, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
        ),
        ExprKind::Subscript { value, slice } => {
            discover_sites_in_expr(
                value, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
            discover_sites_in_expr(
                slice, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
            );
        }
        ExprKind::Slice { lower, upper, step } => {
            for x in [lower, upper, step].into_iter().flatten() {
                discover_sites_in_expr(
                    x, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
                );
            }
        }
        ExprKind::Starred(inner) => discover_sites_in_expr(
            inner, module_idx, parent, prefix, class_ctx, lambda_n, genexp_n, sites,
        ),
        ExprKind::Constant(_) | ExprKind::Name(_) => {}
    }
}

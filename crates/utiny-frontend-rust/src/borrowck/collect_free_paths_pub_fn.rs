use super::*;

/// Public capture analysis for lowering (closure env construction).
pub fn collect_free_paths_pub(expr: &Expr, bound: &BTreeSet<String>, out: &mut BTreeSet<String>) {
    collect_free_paths(expr, bound, out);
}

/// Collects free variable names referenced inside a closure body (approximate capture set).
pub(super) fn collect_free_paths(
    expr: &Expr,
    bound: &BTreeSet<String>,
    out: &mut BTreeSet<String>,
) {
    match &expr.kind {
        ExprKind::Path { segments } if segments.len() == 1 => {
            let name = &segments[0].name;
            if bound.contains(name) {
                out.insert(name.clone());
            }
        }
        ExprKind::Binary { lhs, rhs, .. } | ExprKind::Assign { lhs, rhs, .. } => {
            collect_free_paths(lhs, bound, out);
            collect_free_paths(rhs, bound, out);
        }
        ExprKind::Unary { expr, .. }
        | ExprKind::Ref { expr, .. }
        | ExprKind::Cast { expr, .. }
        | ExprKind::Try(expr)
        | ExprKind::Field { receiver: expr, .. }
        | ExprKind::TupleIndex { receiver: expr, .. } => collect_free_paths(expr, bound, out),
        ExprKind::Call { callee, args } => {
            collect_free_paths(callee, bound, out);
            for a in args {
                collect_free_paths(a, bound, out);
            }
        }
        ExprKind::MethodCall { receiver, args, .. } => {
            collect_free_paths(receiver, bound, out);
            for a in args {
                collect_free_paths(a, bound, out);
            }
        }
        ExprKind::Index { receiver, index } => {
            collect_free_paths(receiver, bound, out);
            collect_free_paths(index, bound, out);
        }
        ExprKind::Tuple(es) | ExprKind::Array(es) => {
            for e in es {
                collect_free_paths(e, bound, out);
            }
        }
        ExprKind::If {
            cond,
            then_block,
            else_branch,
        } => {
            collect_free_paths(cond, bound, out);
            collect_free_paths_block(then_block, bound, out);
            if let Some(e) = else_branch {
                collect_free_paths(e, bound, out);
            }
        }
        ExprKind::Match { scrutinee, arms } => {
            collect_free_paths(scrutinee, bound, out);
            for a in arms {
                if let Some(g) = &a.guard {
                    collect_free_paths(g, bound, out);
                }
                collect_free_paths(&a.body, bound, out);
            }
        }
        ExprKind::Block { block, .. } => collect_free_paths_block(block, bound, out),
        _ => {}
    }
}

pub(super) fn collect_free_paths_block(
    block: &Block,
    bound: &BTreeSet<String>,
    out: &mut BTreeSet<String>,
) {
    for stmt in &block.stmts {
        if let StmtKind::Expr { expr, .. } = &stmt.kind {
            collect_free_paths(expr, bound, out);
        }
        if let StmtKind::Let { init: Some(e), .. } = &stmt.kind {
            collect_free_paths(e, bound, out);
        }
    }
    if let Some(t) = &block.tail {
        collect_free_paths(t, bound, out);
    }
}

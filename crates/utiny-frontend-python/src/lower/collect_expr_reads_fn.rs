use super::*;

pub(super) fn collect_expr_reads(e: &Expr, out: &mut BTreeSet<String>) {
    match &e.kind {
        ExprKind::Name(n) => {
            out.insert(n.clone());
        }
        ExprKind::BoolOp { values, .. } => {
            for v in values {
                collect_expr_reads(v, out);
            }
        }
        ExprKind::NamedExpr { value, .. } => collect_expr_reads(value, out),
        ExprKind::BinOp { left, right, .. } => {
            collect_expr_reads(left, out);
            collect_expr_reads(right, out);
        }
        ExprKind::UnaryOp { operand, .. } => collect_expr_reads(operand, out),
        ExprKind::Lambda { .. } => {}
        ExprKind::IfExp { test, body, orelse } => {
            collect_expr_reads(test, out);
            collect_expr_reads(body, out);
            collect_expr_reads(orelse, out);
        }
        ExprKind::Dict { keys, values } => {
            for k in keys.iter().flatten() {
                collect_expr_reads(k, out);
            }
            for v in values {
                collect_expr_reads(v, out);
            }
        }
        ExprKind::Set(elts) | ExprKind::List(elts) | ExprKind::Tuple(elts) => {
            for x in elts {
                collect_expr_reads(x, out);
            }
        }
        ExprKind::ListComp { elt, generators }
        | ExprKind::SetComp { elt, generators }
        | ExprKind::GeneratorExp { elt, generators } => {
            for g in generators {
                collect_expr_reads(&g.iter, out);
                for c in &g.ifs {
                    collect_expr_reads(c, out);
                }
                collect_target_names(&g.target, out);
            }
            collect_expr_reads(elt, out);
        }
        ExprKind::DictComp {
            key,
            value,
            generators,
        } => {
            for g in generators {
                collect_expr_reads(&g.iter, out);
                for c in &g.ifs {
                    collect_expr_reads(c, out);
                }
                collect_target_names(&g.target, out);
            }
            collect_expr_reads(key, out);
            collect_expr_reads(value, out);
        }
        ExprKind::Yield(inner) => {
            if let Some(x) = inner {
                collect_expr_reads(x, out);
            }
        }
        ExprKind::YieldFrom(inner) => collect_expr_reads(inner, out),
        ExprKind::Compare {
            left, comparators, ..
        } => {
            collect_expr_reads(left, out);
            for c in comparators {
                collect_expr_reads(c, out);
            }
        }
        ExprKind::Call {
            func,
            args,
            keywords,
        } => {
            collect_expr_reads(func, out);
            for a in args {
                collect_expr_reads(a, out);
            }
            for k in keywords {
                collect_expr_reads(&k.value, out);
            }
        }
        ExprKind::JoinedStr(parts) => {
            for p in parts {
                if let FStringPart::FormattedValue {
                    expr, format_spec, ..
                } = p
                {
                    collect_expr_reads(expr, out);
                    if let Some(spec) = format_spec {
                        for sp in spec {
                            if let FStringPart::FormattedValue { expr, .. } = sp {
                                collect_expr_reads(expr, out);
                            }
                        }
                    }
                }
            }
        }
        ExprKind::Constant(_) => {}
        ExprKind::Attribute { value, .. } => collect_expr_reads(value, out),
        ExprKind::Subscript { value, slice } => {
            collect_expr_reads(value, out);
            collect_expr_reads(slice, out);
        }
        ExprKind::Slice { lower, upper, step } => {
            for x in [lower, upper, step].into_iter().flatten() {
                collect_expr_reads(x, out);
            }
        }
        ExprKind::Starred(inner) => collect_expr_reads(inner, out),
    }
}

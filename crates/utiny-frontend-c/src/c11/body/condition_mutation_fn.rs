use super::*;

/// Locals whose value can change while `expr` is evaluated: direct writes
/// (`=`, compound `=`, `++`/`--`) or address taken (`&p`, including passing
/// `&p` to a call that may write through the pointer). Truthiness facts for
/// these names are stale once the condition finishes evaluating.
pub(super) fn mutated_or_escaped_locals(expr: &Expr, tokens: &[Token]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    visit_expr(expr, tokens, &mut out);
    out
}

fn mark_direct_var(expr: &Expr, out: &mut BTreeSet<String>) {
    if let Expr::Var(name, _) = expr {
        out.insert(name.clone());
    }
}

fn visit_expr(expr: &Expr, tokens: &[Token], out: &mut BTreeSet<String>) {
    match expr {
        Expr::IntLit(..)
        | Expr::FloatLit(..)
        | Expr::BoolLit(..)
        | Expr::StringLit(..)
        | Expr::WideStringLit(..)
        | Expr::Null(..)
        | Expr::Nullptr(..)
        | Expr::Var(..)
        | Expr::SizeofType(..)
        | Expr::SizeofValue(..)
        | Expr::AlignofType(..)
        | Expr::AlignofValue(..) => {}
        Expr::Field(base, _, _)
        | Expr::Arrow(base, _, _)
        | Expr::Deref(base, _)
        | Expr::Cast(_, base, _)
        | Expr::Unary(_, base, _)
        | Expr::VaArg(base, _, _) => visit_expr(base, tokens, out),
        Expr::AddrOf(inner, _) => {
            mark_direct_var(inner, out);
            visit_expr(inner, tokens, out);
        }
        Expr::Index(base, idx, _) => {
            visit_expr(base, tokens, out);
            visit_expr(idx, tokens, out);
        }
        Expr::Binary(_, l, r, _) | Expr::Comma(l, r, _) | Expr::CondOmitted(l, r, _) => {
            visit_expr(l, tokens, out);
            visit_expr(r, tokens, out);
        }
        Expr::PostIncDec(target, _, _) => {
            mark_direct_var(target, out);
            visit_expr(target, tokens, out);
        }
        Expr::Ternary(cond, yes, no, _) => {
            visit_expr(cond, tokens, out);
            visit_expr(yes, tokens, out);
            visit_expr(no, tokens, out);
        }
        Expr::Assign(lhs, _, rhs, _) => {
            mark_direct_var(lhs, out);
            visit_expr(lhs, tokens, out);
            visit_expr(rhs, tokens, out);
        }
        Expr::Call(callee, args, _) => {
            visit_expr(callee, tokens, out);
            for arg in args {
                visit_expr(arg, tokens, out);
            }
        }
        Expr::Generic { ctrl, assocs, .. } => {
            visit_expr(ctrl, tokens, out);
            for (_, e) in assocs {
                visit_expr(e, tokens, out);
            }
        }
        Expr::CompoundLiteral(_, init, _) => visit_init(init, tokens, out),
        Expr::StatementExpression { body, .. } => visit_statement_body(body, tokens, out),
    }
}

fn visit_init(init: &InitItem, tokens: &[Token], out: &mut BTreeSet<String>) {
    match init {
        InitItem::Expr(e) => visit_expr(e, tokens, out),
        InitItem::List(items, _) => {
            for (_, item) in items {
                visit_init(item, tokens, out);
            }
        }
    }
}

fn visit_statement_body(body: &Range<usize>, tokens: &[Token], out: &mut BTreeSet<String>) {
    // `StatementExpression::body` is a half-open token-index range recorded by
    // `parse_postfix` (`start..end` over `self.tokens`), not a source byte
    // span. Slice by index so all statements, parenthesized writes and nested
    // statement expressions inside the braces are scanned; ignore malformed
    // ranges instead of panicking or matching unrelated tokens.
    let Some(inner) = tokens.get(body.start..body.end) else {
        return;
    };
    let writes = |tok: Option<&Token>| {
        matches!(
            tok.map(|t| &t.kind),
            Some(TokenKind::Symbol(s))
                if matches!(
                    s.as_str(),
                    "=" | "+="
                        | "-="
                        | "*="
                        | "/="
                        | "%="
                        | "<<="
                        | ">>="
                        | "&="
                        | "^="
                        | "|="
                        | "++"
                        | "--"
                )
        )
    };
    for (i, tok) in inner.iter().enumerate() {
        let TokenKind::Ident(name) = &tok.kind else {
            continue;
        };
        let prev = i.checked_sub(1).and_then(|j| inner.get(j));
        let next = inner.get(i + 1);
        if matches!(
            prev.map(|t| &t.kind),
            Some(TokenKind::Symbol(s)) if s == "." || s == "->"
        ) {
            continue;
        }
        let is_inc_dec = matches!(
            prev.map(|t| &t.kind),
            Some(TokenKind::Symbol(s)) if s == "++" || s == "--"
        );
        let is_addr = matches!(
            prev.map(|t| &t.kind),
            Some(TokenKind::Symbol(s)) if s == "&"
        );
        if is_inc_dec || is_addr || writes(next) {
            out.insert(name.clone());
        }
    }
}

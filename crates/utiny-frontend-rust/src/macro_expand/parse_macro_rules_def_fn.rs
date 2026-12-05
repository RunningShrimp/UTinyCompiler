use super::*;

pub(super) fn parse_macro_rules_def(
    trees: &[TokenTree],
    start: usize,
    bag: &mut DiagnosticBag,
) -> Option<(MacroDef, usize)> {
    let kw_span = trees[start].span();
    let TokenTree::Leaf(Token {
        kind: TokenKind::Ident(name),
        ..
    }) = &trees[start + 2]
    else {
        return None;
    };
    let TokenTree::Group {
        delim,
        inner,
        close,
        ..
    } = &trees[start + 3]
    else {
        return None;
    };
    let def_span = SourceSpan {
        file: kw_span.file.clone(),
        start: kw_span.start,
        end: close.span.end.max(kw_span.end),
    };

    let mut arms = Vec::new();
    let mut k = 0;
    while k < inner.len() {
        let TokenTree::Group {
            inner: pat_trees, ..
        } = &inner[k]
        else {
            bag.push_boxed(Diagnostic::user_source_with_span(
                "E-RUST-MACRO-EXPAND",
                "preprocess",
                format!("invalid rule matcher in `macro_rules! {name}`"),
                inner[k].span(),
                "each `macro_rules!` arm must start with a delimited matcher `( ... ) => { ... };`",
            ));
            break;
        };
        k += 1;
        if !matches!(
            inner.get(k),
            Some(TokenTree::Leaf(Token {
                kind: TokenKind::FatArrow,
                ..
            }))
        ) {
            bag.push_boxed(Diagnostic::user_source_with_span(
                "E-RUST-MACRO-EXPAND",
                "preprocess",
                format!("expected `=>` in `macro_rules! {name}` arm"),
                inner
                    .get(k)
                    .map_or_else(|| def_span.clone(), TokenTree::span),
                "separate macro matcher and expansion template with `=>`",
            ));
            break;
        }
        k += 1;
        let Some(TokenTree::Group {
            inner: tmpl_trees, ..
        }) = inner.get(k)
        else {
            bag.push_boxed(Diagnostic::user_source_with_span(
                "E-RUST-MACRO-EXPAND",
                "preprocess",
                format!("expected delimited expansion body in `macro_rules! {name}` arm"),
                def_span.clone(),
                "wrap the macro expansion template in `{ ... }`, `( ... )`, or `[ ... ]`",
            ));
            break;
        };
        k += 1;
        if matches!(
            inner.get(k),
            Some(TokenTree::Leaf(Token {
                kind: TokenKind::Semi,
                ..
            }))
        ) {
            k += 1;
        }
        let pattern = parse_pattern_items(pat_trees, bag);
        let template = parse_template_items(tmpl_trees);
        arms.push(MacroArm { pattern, template });
    }

    let mut next = start + 4;
    if *delim != Delim::Brace
        && matches!(
            trees.get(next),
            Some(TokenTree::Leaf(Token {
                kind: TokenKind::Semi,
                ..
            }))
        )
    {
        next += 1;
    }

    Some((
        MacroDef {
            name: name.clone(),
            def_span,
            arms,
        },
        next,
    ))
}

pub(super) fn parse_pattern_items(trees: &[TokenTree], bag: &mut DiagnosticBag) -> Vec<PatItem> {
    let mut items = Vec::new();
    let mut i = 0;
    while i < trees.len() {
        match &trees[i] {
            TokenTree::Leaf(Token {
                kind: TokenKind::Dollar,
                span,
                ..
            }) => {
                // Repetition `$( ... ) sep? (* | + | ?)`
                if let Some(TokenTree::Group {
                    delim: Delim::Paren,
                    inner,
                    ..
                }) = trees.get(i + 1)
                {
                    let sub = parse_pattern_items(inner, bag);
                    i += 2;
                    let mut sep = None;
                    let op = if let Some(op_kind) = trees.get(i).and_then(as_rep_op) {
                        i += 1;
                        op_kind
                    } else if let Some(TokenTree::Leaf(sep_tok)) = trees.get(i) {
                        sep = Some(sep_tok.kind.clone());
                        i += 1;
                        if let Some(op_kind) = trees.get(i).and_then(as_rep_op) {
                            i += 1;
                            op_kind
                        } else {
                            bag.push_boxed(Diagnostic::user_source_with_span(
                                "E-RUST-MACRO-EXPAND",
                                "preprocess",
                                "expected repetition operator `*`, `+`, or `?` in `macro_rules!` pattern",
                                span.clone(),
                                "terminate `$(...)` repetition with `*`, `+`, or `?`",
                            ));
                            RepOp::Star
                        }
                    } else {
                        RepOp::Star
                    };
                    items.push(PatItem::Repeat {
                        items: sub,
                        sep,
                        op,
                    });
                    continue;
                }
                // Metavariable `$name:frag`
                if let (
                    Some(TokenTree::Leaf(Token {
                        kind: TokenKind::Ident(vname),
                        ..
                    })),
                    Some(TokenTree::Leaf(Token {
                        kind: TokenKind::Colon,
                        ..
                    })),
                    Some(TokenTree::Leaf(Token {
                        kind: TokenKind::Ident(frag_str),
                        span: fspan,
                        ..
                    })),
                ) = (trees.get(i + 1), trees.get(i + 2), trees.get(i + 3))
                {
                    let frag = match frag_str.as_str() {
                        "expr" => FragKind::Expr,
                        "ident" => FragKind::Ident,
                        "ty" => FragKind::Ty,
                        "pat" | "pat_param" => FragKind::Pat,
                        "stmt" => FragKind::Stmt,
                        "block" => FragKind::Block,
                        "item" => FragKind::Item,
                        "literal" => FragKind::Literal,
                        "tt" => FragKind::Tt,
                        "meta" => FragKind::Meta,
                        "path" => FragKind::Path,
                        "vis" => FragKind::Vis,
                        other => {
                            bag.push_boxed(Diagnostic::user_source_with_span(
                                "E-RUST-MACRO-EXPAND",
                                "preprocess",
                                format!("unknown macro fragment specifier `{other}`"),
                                fspan.clone(),
                                "use a standard fragment specifier: expr, ident, ty, pat, stmt, block, item, literal, tt, meta, path, or vis",
                            ));
                            FragKind::Tt
                        }
                    };
                    items.push(PatItem::MetaVar {
                        name: vname.clone(),
                        frag,
                    });
                    i += 4;
                    continue;
                }
                items.push(PatItem::Literal(TokenKind::Dollar));
                i += 1;
            }
            TokenTree::Group { delim, inner, .. } => {
                items.push(PatItem::Group(*delim, parse_pattern_items(inner, bag)));
                i += 1;
            }
            TokenTree::Leaf(tok) => {
                items.push(PatItem::Literal(tok.kind.clone()));
                i += 1;
            }
        }
    }
    items
}

pub(super) fn as_rep_op(tt: &TokenTree) -> Option<RepOp> {
    let TokenTree::Leaf(tok) = tt else {
        return None;
    };
    match tok.kind {
        TokenKind::Star => Some(RepOp::Star),
        TokenKind::Plus => Some(RepOp::Plus),
        TokenKind::Question => Some(RepOp::Opt),
        _ => None,
    }
}

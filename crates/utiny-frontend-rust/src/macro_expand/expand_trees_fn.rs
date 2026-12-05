use super::*;

pub(super) fn expand_trees(
    trees: &[TokenTree],
    macros: &mut BTreeMap<String, MacroDef>,
    depth: usize,
    bag: &mut DiagnosticBag,
) -> Vec<TokenTree> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < trees.len() {
        // Check `macro_rules ! name { ... }`
        if is_macro_rules_def(trees, i) {
            if let Some((def, next_i)) = parse_macro_rules_def(trees, i, bag) {
                macros.insert(def.name.clone(), def);
                i = next_i;
                continue;
            }
        }

        // Check `#[cfg(test)] macro_rules! ...` — skip definition inside `#[cfg(test)]`
        // (attributes preceding `macro_rules!` like `#[macro_export]` are simply skipped cleanly)
        if i + 2 < trees.len() {
            if let (
                TokenTree::Leaf(name_tok),
                TokenTree::Leaf(bang_tok),
                TokenTree::Group {
                    delim,
                    inner: arg_trees,
                    close,
                    ..
                },
            ) = (&trees[i], &trees[i + 1], &trees[i + 2])
            {
                if bang_tok.kind == TokenKind::Bang {
                    if let TokenKind::Ident(ref name) = name_tok.kind {
                        if let Some(mdef) = macros.get(name).cloned() {
                            let call_span = SourceSpan {
                                file: name_tok.span.file.clone(),
                                start: name_tok.span.start,
                                end: close.span.end.max(name_tok.span.end),
                            };
                            if depth >= MAX_MACRO_DEPTH {
                                let mut d = Diagnostic::user_source_with_span(
                                    "E-RUST-MACRO-DEPTH",
                                    "preprocess",
                                    format!(
                                        "recursion limit reached while expanding macro `{name}!` (max depth {MAX_MACRO_DEPTH})"
                                    ),
                                    call_span,
                                    "add a base case or reduce recursive macro expansion depth below 64",
                                );
                                d.related.push(
                                    RelatedSpan::new(
                                        mdef.def_span.file.clone(),
                                        mdef.def_span.start,
                                        mdef.def_span.end,
                                        format!("macro `{name}!` defined here"),
                                    )
                                    .with_kind("macro_expansion"),
                                );
                                bag.push_boxed(d);
                                i += 3;
                                continue;
                            }

                            if let Some(mut substituted) =
                                try_expand_macro_def(&mdef, arg_trees, &call_span)
                            {
                                let expanded_more =
                                    expand_trees(&substituted, macros, depth + 1, bag);
                                let item_like = looks_like_item_expansion(&expanded_more);
                                substituted = expanded_more;
                                out.extend(substituted);
                                i += 3;
                                // Consume trailing `;` for item-level `mac!(...);` invocations
                                if item_like
                                    && *delim != Delim::Brace
                                    && matches!(
                                        trees.get(i),
                                        Some(TokenTree::Leaf(Token {
                                            kind: TokenKind::Semi,
                                            ..
                                        }))
                                    )
                                {
                                    i += 1;
                                }
                                continue;
                            } else {
                                let mut d = Diagnostic::user_source_with_span(
                                    "E-RUST-MACRO-EXPAND",
                                    "preprocess",
                                    format!(
                                        "no rules expected the tokens passed to macro `{name}!`"
                                    ),
                                    call_span,
                                    "check the macro invocation arguments against its `macro_rules!` arms",
                                );
                                d.related.push(
                                    RelatedSpan::new(
                                        mdef.def_span.file.clone(),
                                        mdef.def_span.start,
                                        mdef.def_span.end,
                                        format!("in expansion of macro `{name}!` defined here"),
                                    )
                                    .with_kind("macro_expansion"),
                                );
                                bag.push_boxed(d);
                                i += 3;
                                continue;
                            }
                        } else if name == "stringify" {
                            let mut text = String::new();
                            let mut flat = Vec::new();
                            flatten_trees(arg_trees, &mut flat);
                            for (idx, t) in flat.iter().enumerate() {
                                if idx > 0 {
                                    text.push(' ');
                                }
                                text.push_str(&t.display_text());
                            }
                            out.push(TokenTree::Leaf(Token {
                                kind: TokenKind::StrLit(text),
                                span: SourceSpan {
                                    file: name_tok.span.file.clone(),
                                    start: name_tok.span.start,
                                    end: close.span.end,
                                },
                                origin: name_tok.origin.clone(),
                            }));
                            i += 3;
                            continue;
                        } else if name == "concat" {
                            let mut combined = String::new();
                            for tt in arg_trees {
                                if let TokenTree::Leaf(tok) = tt {
                                    match &tok.kind {
                                        TokenKind::StrLit(s) => combined.push_str(s),
                                        TokenKind::IntLit { raw, .. }
                                        | TokenKind::FloatLit { raw, .. } => combined.push_str(raw),
                                        TokenKind::CharLit(c) => combined.push(*c),
                                        TokenKind::Ident(s) if s == "true" || s == "false" => {
                                            combined.push_str(s);
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            out.push(TokenTree::Leaf(Token {
                                kind: TokenKind::StrLit(combined),
                                span: SourceSpan {
                                    file: name_tok.span.file.clone(),
                                    start: name_tok.span.start,
                                    end: close.span.end,
                                },
                                origin: name_tok.origin.clone(),
                            }));
                            i += 3;
                            continue;
                        }
                    }
                }
            }
        }

        // Recurse into groups so macros inside functions, `impl` blocks, and inline `mod`s expand!
        match &trees[i] {
            TokenTree::Group {
                delim,
                open,
                inner,
                close,
            } => {
                // Save macro table around blocks so inner `macro_rules!` don't leak unexpectedly,
                // except keep `macro_rules!` visible in subsequent items at the same level.
                let mut child_macros = macros.clone();
                let new_inner = expand_trees(inner, &mut child_macros, depth, bag);
                out.push(TokenTree::Group {
                    delim: *delim,
                    open: open.clone(),
                    inner: new_inner,
                    close: close.clone(),
                });
            }
            leaf => out.push(leaf.clone()),
        }
        i += 1;
    }
    out
}

pub(super) fn looks_like_item_expansion(trees: &[TokenTree]) -> bool {
    let mut i = 0;
    // Skip leading outer attributes `#[...]`
    while i + 1 < trees.len() {
        if matches!(
            (&trees[i], &trees[i + 1]),
            (
                TokenTree::Leaf(Token {
                    kind: TokenKind::Pound,
                    ..
                }),
                TokenTree::Group {
                    delim: Delim::Bracket,
                    ..
                }
            )
        ) {
            i += 2;
        } else {
            break;
        }
    }
    let Some(TokenTree::Leaf(tok)) = trees.get(i) else {
        return false;
    };
    matches!(
        &tok.kind,
        TokenKind::Ident(s)
            if matches!(
                s.as_str(),
                "pub"
                    | "fn"
                    | "struct"
                    | "enum"
                    | "trait"
                    | "impl"
                    | "type"
                    | "const"
                    | "static"
                    | "mod"
                    | "use"
                    | "extern"
            )
    )
}

pub(super) fn is_macro_rules_def(trees: &[TokenTree], i: usize) -> bool {
    if i + 3 >= trees.len() {
        return false;
    }
    matches!(
        (&trees[i], &trees[i + 1], &trees[i + 2], &trees[i + 3]),
        (
            TokenTree::Leaf(t0),
            TokenTree::Leaf(Token {
                kind: TokenKind::Bang,
                ..
            }),
            TokenTree::Leaf(Token {
                kind: TokenKind::Ident(_),
                ..
            }),
            TokenTree::Group { .. }
        ) if t0.is_kw("macro_rules")
    )
}

use super::*;

pub(super) fn parse_template_items(trees: &[TokenTree]) -> Vec<TmplItem> {
    let mut items = Vec::new();
    let mut i = 0;
    while i < trees.len() {
        match &trees[i] {
            TokenTree::Leaf(Token {
                kind: TokenKind::Dollar,
                ..
            }) => {
                if let Some(TokenTree::Group {
                    delim: Delim::Paren,
                    inner,
                    ..
                }) = trees.get(i + 1)
                {
                    let sub = parse_template_items(inner);
                    i += 2;
                    let mut sep = None;
                    if trees.get(i).and_then(as_rep_op).is_some() {
                        i += 1;
                    } else if let Some(TokenTree::Leaf(sep_tok)) = trees.get(i) {
                        sep = Some(sep_tok.clone());
                        i += 1;
                        if trees.get(i).and_then(as_rep_op).is_some() {
                            i += 1;
                        }
                    }
                    items.push(TmplItem::Repeat { items: sub, sep });
                    continue;
                }
                if let Some(TokenTree::Leaf(Token {
                    kind: TokenKind::Ident(vname),
                    ..
                })) = trees.get(i + 1)
                {
                    items.push(TmplItem::Var(vname.clone()));
                    i += 2;
                    continue;
                }
                if let TokenTree::Leaf(tok) = &trees[i] {
                    items.push(TmplItem::Token(tok.clone()));
                }
                i += 1;
            }
            TokenTree::Group {
                delim,
                open,
                inner,
                close,
            } => {
                items.push(TmplItem::Group {
                    delim: *delim,
                    open: open.clone(),
                    inner: parse_template_items(inner),
                    close: close.clone(),
                });
                i += 1;
            }
            TokenTree::Leaf(tok) => {
                items.push(TmplItem::Token(tok.clone()));
                i += 1;
            }
        }
    }
    items
}

pub(super) fn try_expand_macro_def(
    def: &MacroDef,
    input: &[TokenTree],
    call_span: &SourceSpan,
) -> Option<Vec<TokenTree>> {
    for arm in &def.arms {
        let mut env = BTreeMap::new();
        if let Some(consumed) = match_pattern(&arm.pattern, input, 0, &mut env) {
            if consumed == input.len() {
                let origin = Arc::new(MacroOrigin {
                    macro_name: def.name.clone(),
                    call_span: call_span.clone(),
                    def_span: def.def_span.clone(),
                });
                let mut out = Vec::new();
                expand_template(&arm.template, &env, call_span, &origin, &mut out);
                return Some(out);
            }
        }
    }
    None
}

pub(super) fn match_pattern(
    pat: &[PatItem],
    input: &[TokenTree],
    start: usize,
    env: &mut BTreeMap<String, Capture>,
) -> Option<usize> {
    match_pat_rec(pat, 0, input, start, env)
}

pub(super) fn match_pat_rec(
    pat: &[PatItem],
    pi: usize,
    input: &[TokenTree],
    ii: usize,
    env: &mut BTreeMap<String, Capture>,
) -> Option<usize> {
    if pi >= pat.len() {
        return Some(ii);
    }
    match &pat[pi] {
        PatItem::Literal(expected) => {
            let TokenTree::Leaf(tok) = input.get(ii)? else {
                return None;
            };
            if &tok.kind == expected {
                match_pat_rec(pat, pi + 1, input, ii + 1, env)
            } else {
                None
            }
        }
        PatItem::Group(expected_delim, subpat) => {
            let TokenTree::Group { delim, inner, .. } = input.get(ii)? else {
                return None;
            };
            if delim != expected_delim {
                return None;
            }
            let mut sub_env = env.clone();
            let consumed = match_pattern(subpat, inner, 0, &mut sub_env)?;
            if consumed != inner.len() {
                return None;
            }
            *env = sub_env;
            match_pat_rec(pat, pi + 1, input, ii + 1, env)
        }
        PatItem::MetaVar { name, frag } => {
            let follow = next_literal_follow(pat, pi + 1);
            let end = match_fragment(*frag, input, ii, follow.as_ref())?;
            let mut next_env = env.clone();
            next_env.insert(name.clone(), Capture::Single(input[ii..end].to_vec()));
            if let Some(final_pos) = match_pat_rec(pat, pi + 1, input, end, &mut next_env) {
                *env = next_env;
                Some(final_pos)
            } else {
                None
            }
        }
        PatItem::Repeat { items, sep, op } => {
            let mut reps: Vec<BTreeMap<String, Capture>> = Vec::new();
            let mut cur = ii;
            let mut checkpoints: Vec<(usize, Vec<BTreeMap<String, Capture>>)> = Vec::new();
            if *op != RepOp::Plus {
                checkpoints.push((cur, reps.clone()));
            }
            let max_reps = match op {
                RepOp::Opt => 1,
                RepOp::Star | RepOp::Plus => 4096,
            };
            for rep_idx in 0..max_reps {
                let mut iter_pos = cur;
                if rep_idx > 0 {
                    if let Some(sep_kind) = sep {
                        if matches!(
                            input.get(iter_pos),
                            Some(TokenTree::Leaf(tok)) if &tok.kind == sep_kind
                        ) {
                            iter_pos += 1;
                        } else {
                            break;
                        }
                    }
                }
                let mut iter_env = BTreeMap::new();
                if let Some(next_pos) = match_pattern(items, input, iter_pos, &mut iter_env) {
                    if next_pos == iter_pos && rep_idx > 0 {
                        break;
                    }
                    cur = next_pos;
                    reps.push(iter_env);
                    checkpoints.push((cur, reps.clone()));
                } else {
                    break;
                }
            }

            // Try greedy (longest repetition match first), backtracking if trailing pattern fails
            for (cand_pos, cand_reps) in checkpoints.into_iter().rev() {
                if *op == RepOp::Plus && cand_reps.is_empty() {
                    continue;
                }
                let mut next_env = env.clone();
                let mut var_names = Vec::new();
                collect_pat_var_names(items, &mut var_names);
                for vn in var_names {
                    next_env.insert(vn, Capture::Repeated(cand_reps.clone()));
                }
                if let Some(final_pos) = match_pat_rec(pat, pi + 1, input, cand_pos, &mut next_env)
                {
                    *env = next_env;
                    return Some(final_pos);
                }
            }
            None
        }
    }
}

pub(super) fn collect_pat_var_names(pat: &[PatItem], out: &mut Vec<String>) {
    for p in pat {
        match p {
            PatItem::MetaVar { name, .. } => out.push(name.clone()),
            PatItem::Group(_, inner) | PatItem::Repeat { items: inner, .. } => {
                collect_pat_var_names(inner, out);
            }
            PatItem::Literal(_) => {}
        }
    }
}

pub(super) fn next_literal_follow(pat: &[PatItem], pi: usize) -> Option<TokenKind> {
    match pat.get(pi) {
        Some(PatItem::Literal(k)) => Some(k.clone()),
        Some(PatItem::Repeat {
            sep: Some(k),
            items,
            ..
        }) => {
            if let Some(PatItem::Literal(first)) = items.first() {
                Some(first.clone())
            } else {
                Some(k.clone())
            }
        }
        Some(PatItem::Repeat { items, .. }) => {
            if let Some(PatItem::Literal(first)) = items.first() {
                Some(first.clone())
            } else {
                None
            }
        }
        _ => None,
    }
}

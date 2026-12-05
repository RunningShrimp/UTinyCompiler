use super::*;

pub(super) fn expand_template(
    tmpl: &[TmplItem],
    env: &BTreeMap<String, Capture>,
    call_span: &SourceSpan,
    origin: &Arc<MacroOrigin>,
    out: &mut Vec<TokenTree>,
) {
    for item in tmpl {
        match item {
            TmplItem::Token(tok) => {
                let mut t = tok.clone();
                t.span = call_span.clone();
                t.origin = Some(Arc::clone(origin));
                out.push(TokenTree::Leaf(t));
            }
            TmplItem::Group {
                delim,
                open,
                inner,
                close,
            } => {
                let mut new_inner = Vec::new();
                expand_template(inner, env, call_span, origin, &mut new_inner);
                let mut o = open.clone();
                o.span = call_span.clone();
                o.origin = Some(Arc::clone(origin));
                let mut c = close.clone();
                c.span = call_span.clone();
                c.origin = Some(Arc::clone(origin));
                out.push(TokenTree::Group {
                    delim: *delim,
                    open: o,
                    inner: new_inner,
                    close: c,
                });
            }
            TmplItem::Var(name) => {
                if let Some(Capture::Single(captured)) = env.get(name) {
                    for tt in captured {
                        out.push(stamp_origin(tt, origin));
                    }
                }
            }
            TmplItem::Repeat { items, sep } => {
                let mut vars = Vec::new();
                collect_tmpl_vars(items, &mut vars);
                let count = vars
                    .iter()
                    .find_map(|v| match env.get(v) {
                        Some(Capture::Repeated(r)) => Some(r.len()),
                        _ => None,
                    })
                    .unwrap_or(0);
                for idx in 0..count {
                    if idx > 0 {
                        if let Some(sep_tok) = sep {
                            let mut st = sep_tok.clone();
                            st.span = call_span.clone();
                            st.origin = Some(Arc::clone(origin));
                            out.push(TokenTree::Leaf(st));
                        }
                    }
                    let mut iter_env = env.clone();
                    for v in &vars {
                        if let Some(Capture::Repeated(r)) = env.get(v) {
                            if let Some(frame) = r.get(idx) {
                                for (k, val) in frame {
                                    iter_env.insert(k.clone(), val.clone());
                                }
                            }
                        }
                    }
                    expand_template(items, &iter_env, call_span, origin, out);
                }
            }
        }
    }
}

pub(super) fn collect_tmpl_vars(items: &[TmplItem], out: &mut Vec<String>) {
    for item in items {
        match item {
            TmplItem::Var(n) => out.push(n.clone()),
            TmplItem::Group { inner, .. } | TmplItem::Repeat { items: inner, .. } => {
                collect_tmpl_vars(inner, out);
            }
            TmplItem::Token(_) => {}
        }
    }
}

pub(super) fn stamp_origin(tt: &TokenTree, origin: &Arc<MacroOrigin>) -> TokenTree {
    match tt {
        TokenTree::Leaf(t) => {
            let mut copy = t.clone();
            if copy.origin.is_none() {
                copy.origin = Some(Arc::clone(origin));
            }
            TokenTree::Leaf(copy)
        }
        TokenTree::Group {
            delim,
            open,
            inner,
            close,
        } => {
            let mut o = open.clone();
            if o.origin.is_none() {
                o.origin = Some(Arc::clone(origin));
            }
            let mut c = close.clone();
            if c.origin.is_none() {
                c.origin = Some(Arc::clone(origin));
            }
            TokenTree::Group {
                delim: *delim,
                open: o,
                inner: inner.iter().map(|ch| stamp_origin(ch, origin)).collect(),
                close: c,
            }
        }
    }
}

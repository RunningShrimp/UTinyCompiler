//! Guard-token dependency matching and address-escape detection shared by
//! branch-merge and flag-implication analysis.

use super::*;

fn sym(tok: Option<&Token>, what: &str) -> bool {
    matches!(tok, Some(Token { kind: TokenKind::Symbol(s), .. }) if s == what)
}

fn ident(tok: Option<&Token>) -> Option<&str> {
    match tok.map(|t| &t.kind) {
        Some(TokenKind::Ident(name)) => Some(name),
        _ => None,
    }
}

/// A guard token is either a bare local name (label merges) or a
/// `$cond:<key>:<T|F>` condition tag whose key nests `v:<name>` for each
/// referenced local. Invalidating `name` drops every token that depends on it.
pub(super) fn guard_mentions(guard: &str, name: &str) -> bool {
    if guard == name {
        return true;
    }
    let Some(rest) = guard.strip_prefix("$cond:") else {
        return false;
    };
    rest.split(':')
        .collect::<Vec<_>>()
        .windows(2)
        .any(|pair| pair[0] == "v" && pair[1] == name)
}

/// Escape/write summary for guard tokens: locals whose address escapes or that
/// are written, plus normalized field paths (`root:field:...`) whose address
/// can be written through or that are assigned directly.
#[derive(Clone, Default)]
pub(super) struct GuardEscapes {
    names: BTreeSet<String>,
    paths: BTreeSet<String>,
}

impl GuardEscapes {
    pub(super) fn contains_name(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    pub(super) fn with_writes(&self, writes: &BTreeSet<String>) -> Self {
        let mut out = self.clone();
        out.names.extend(writes.iter().cloned());
        out
    }

    pub(super) fn union(&self, other: &Self) -> Self {
        let mut out = self.clone();
        out.names.extend(other.names.iter().cloned());
        out.paths.extend(other.paths.iter().cloned());
        out
    }

    pub(super) fn blocks_guard(&self, guard: &str) -> bool {
        self.names.iter().any(|name| guard_mentions(guard, name))
            || guard_field_path(guard)
                .is_some_and(|g| self.paths.iter().any(|p| paths_overlap(&g, p)))
    }
}

/// Extracts the normalized field path of a `$cond:` guard token, or `None`
/// when the guard does not test a member chain (`v:x` / `d:v:x`).
fn guard_field_path(guard: &str) -> Option<String> {
    let rest = guard.strip_prefix("$cond:")?;
    let mut toks: Vec<&str> = rest.split(':').collect();
    toks.pop()?;
    let vpos = toks.iter().position(|t| *t == "v")?;
    let root = *toks.get(vpos + 1)?;
    let fields = toks.get(vpos + 2..)?;
    if fields.is_empty() {
        return None;
    }
    Some(
        std::iter::once(root)
            .chain(fields.iter().copied())
            .collect::<Vec<_>>()
            .join(":"),
    )
}

fn paths_overlap(a: &str, b: &str) -> bool {
    let (mut ai, mut bi) = (a.split(':'), b.split(':'));
    ai.next() == bi.next() && std::iter::zip(ai, bi).all(|(x, y)| x == y)
}

/// Scans function tokens for guard-invalidating events: asm operand storage,
/// escaped local names, address-taken field paths that can be written (direct
/// or via a non-dead local pointer alias), and direct field assignments.
pub(super) fn guard_escapes(tokens: &[Token]) -> GuardEscapes {
    let mut out = GuardEscapes::default();
    let mut aliases: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut lhs_indices = BTreeSet::new();
    for i in 0..tokens.len() {
        if !sym(tokens.get(i), "=") {
            continue;
        }
        let Some(q_idx) = i.checked_sub(1) else {
            continue;
        };
        let Some(name) = ident(tokens.get(q_idx)) else {
            continue;
        };
        if !simple_alias_lhs(tokens, q_idx) || !sym(tokens.get(i + 1), "&") {
            continue;
        }
        let Some((path, _)) = parse_path(tokens, i + 2) else {
            continue;
        };
        if path.contains(':') {
            aliases.entry(name.to_owned()).or_default().push(i + 1);
            lhs_indices.insert(q_idx);
        }
    }
    let mut used_aliases = BTreeSet::new();
    for (i, tok) in tokens.iter().enumerate() {
        let Some(name) = ident(Some(tok)) else {
            continue;
        };
        if aliases.contains_key(name) && !lhs_indices.contains(&i) && !is_void_use(tokens, i) {
            used_aliases.insert(name.to_owned());
        }
    }
    let benign_amps: BTreeSet<usize> = aliases
        .iter()
        .filter(|(name, _)| !used_aliases.contains(*name))
        .flat_map(|(_, amps)| amps.iter().copied())
        .collect();
    for (i, tok) in tokens.iter().enumerate() {
        if i > 0
            && sym(tokens.get(i), "(")
            && matches!(tokens[i - 1].kind, TokenKind::StringLit(_))
            && let Some(name) = ident(tokens.get(i + 1))
        {
            out.names.insert(name.to_owned());
        }
        if sym(Some(tok), "&") {
            if !benign_amps.contains(&i)
                && let Some((path, _)) = parse_path(tokens, i + 1)
                && path.contains(':')
            {
                out.paths.insert(path);
            }
            // Conservatively treat every `&` followed by optional `(` and an
            // identifier as address-of, matching `collect_addressed_names`.
            // `&ptr->field` does not expose the pointer variable's own storage
            // (dmaengine.h:1125), so the pointer name stays unescaped; field
            // aliasing is tracked through `paths` above.
            let mut j = i + 1;
            while sym(tokens.get(j), "(") {
                j += 1;
            }
            let followed_by_arrow = sym(tokens.get(j + 1), "->");
            if !followed_by_arrow && let Some(name) = ident(tokens.get(j)) {
                out.names.insert(name.to_owned());
            }
            continue;
        }
        let candidate = match &tok.kind {
            TokenKind::Ident(_) => sym(tokens.get(i + 1), ".") || sym(tokens.get(i + 1), "->"),
            TokenKind::Symbol(s) => s == "(" || s == "*",
            _ => false,
        };
        if !candidate {
            continue;
        }
        if let Some((path, end)) = parse_path(tokens, i)
            && path.contains(':')
            && path_written(tokens, i, end)
        {
            out.paths.insert(path);
        }
    }
    out
}

fn path_written(tokens: &[Token], start: usize, end: usize) -> bool {
    let prefix =
        start > 0 && (sym(tokens.get(start - 1), "++") || sym(tokens.get(start - 1), "--"));
    let Some(TokenKind::Symbol(s)) = tokens.get(end).map(|t| &t.kind) else {
        return prefix;
    };
    let ops = [
        "=", "+=", "-=", "*=", "/=", "%=", "<<=", ">>=", "&=", "^=", "|=", "++", "--",
    ];
    prefix || ops.contains(&s.as_str())
}

fn simple_alias_lhs(tokens: &[Token], q_idx: usize) -> bool {
    if q_idx > 0
        && (sym(tokens.get(q_idx - 1), ".")
            || sym(tokens.get(q_idx - 1), "->")
            || sym(tokens.get(q_idx - 1), "["))
    {
        return false;
    }
    let mut k = q_idx;
    while k > 0 && sym(tokens.get(k - 1), "*") {
        k -= 1;
    }
    if k == q_idx {
        return true;
    }
    k > 0
        && match &tokens[k - 1].kind {
            TokenKind::Ident(_) => true,
            TokenKind::Keyword(kw) => ![
                "return", "if", "else", "while", "for", "do", "switch", "case", "goto", "sizeof",
                "break", "continue",
            ]
            .contains(&kw.as_str()),
            _ => false,
        }
}

fn is_void_use(tokens: &[Token], i: usize) -> bool {
    i >= 3
        && sym(tokens.get(i - 1), ")")
        && sym(tokens.get(i - 3), "(")
        && match &tokens[i - 2].kind {
            TokenKind::Keyword(k) | TokenKind::Ident(k) => k == "void",
            _ => false,
        }
}

/// Parses an lvalue/operand path (`p->a->b`, `(*p).b`, `(p->a)`, `s.f`) into
/// `root:field:...`; returns the path and the token index just past it.
fn parse_path(tokens: &[Token], idx: usize) -> Option<(String, usize)> {
    let (mut path, mut j) = match &tokens.get(idx)?.kind {
        TokenKind::Ident(name) => (name.clone(), idx + 1),
        TokenKind::Symbol(s) if s == "(" => {
            let (inner, after) = parse_path(tokens, idx + 1)?;
            if !sym(tokens.get(after), ")") {
                return None;
            }
            (inner, after + 1)
        }
        TokenKind::Symbol(s) if s == "*" || s == "&" => parse_path(tokens, idx + 1)?,
        _ => return None,
    };
    loop {
        if !(sym(tokens.get(j), ".") || sym(tokens.get(j), "->")) {
            break;
        }
        let Some(TokenKind::Ident(field)) = tokens.get(j + 1).map(|t| &t.kind) else {
            break;
        };
        path.push(':');
        path.push_str(field);
        j += 2;
    }
    Some((path, j))
}

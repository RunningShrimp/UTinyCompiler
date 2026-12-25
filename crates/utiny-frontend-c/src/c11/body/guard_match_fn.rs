//! Guard-token dependency matching and address-escape detection shared by
//! branch-merge and flag-implication analysis.

use super::guard_alias_fn::{AliasInfo, GuardTarget, collect_aliases, resolve_guard_target};
use super::guard_scan_fn::{ident, is_decl_lvalue, parse_path, path_written, sym};
use super::*;

pub(super) mod guard_lvalue_cast_fn;
mod guard_lvalue_decl_fn;
mod guard_lvalue_fn;

/// A guard token is either a bare local name (label merges) or a
/// `$cond:<key>:<T|F>` condition tag whose key nests `v:<name>` for each
/// referenced local. Invalidating `name` drops every token that depends on it.
pub(super) fn guard_mentions(guard: &str, name: &str) -> bool {
    guard_segments(guard).any(|part| guard_mentions_part(part, name))
}

fn guard_mentions_part(guard: &str, name: &str) -> bool {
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
/// can be written through or that are assigned directly. Local pointer aliases
/// map to their target paths so deref guards can be normalized and matched.
#[derive(Clone, Default)]
pub(super) struct GuardEscapes {
    names: BTreeSet<String>,
    paths: BTreeSet<String>,
    aliases: BTreeMap<String, BTreeSet<String>>,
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

    pub(super) fn blocks_guard(&self, guard: &str) -> bool {
        guard_segments(guard).any(|part| self.blocks_guard_part(part))
    }

    fn blocks_guard_part(&self, guard: &str) -> bool {
        if self
            .names
            .iter()
            .any(|name| guard_mentions_part(guard, name))
        {
            return true;
        }
        let target = match resolve_guard_target(guard, &self.aliases) {
            GuardTarget::Path(g) => g,
            GuardTarget::Unresolved => return true,
            GuardTarget::Bare => return false,
        };
        let Some(targets) = expand_alias_paths(&target, &self.aliases) else {
            return true;
        };
        self.paths
            .iter()
            .any(|p| match expand_alias_paths(p, &self.aliases) {
                Some(written) => written
                    .iter()
                    .any(|w| targets.iter().any(|t| paths_overlap(t, w))),
                None => true,
            })
    }
}

fn expand_alias_paths(
    path: &str,
    aliases: &BTreeMap<String, BTreeSet<String>>,
) -> Option<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    let mut work = vec![path.to_owned()];
    let mut steps = 0usize;
    while let Some(cur) = work.pop() {
        steps += 1;
        if steps > 256 {
            return None;
        }
        if !out.insert(cur.clone()) {
            continue;
        }
        let (root, rest) = match cur.split_once(':') {
            Some((root, rest)) => (root, Some(rest)),
            None => (cur.as_str(), None),
        };
        if let Some(targets) = aliases.get(root) {
            for target in targets {
                let next = match rest {
                    Some(rest) => format!("{target}:{rest}"),
                    None => target.clone(),
                };
                if !out.contains(&next) {
                    work.push(next);
                }
            }
        }
    }
    Some(out)
}

fn paths_overlap(a: &str, b: &str) -> bool {
    let (mut ai, mut bi) = (a.split(':'), b.split(':'));
    ai.next() == bi.next() && std::iter::zip(ai, bi).all(|(x, y)| x == y)
}

/// Scans function tokens for guard-invalidating events: asm operand storage,
/// escaped local names, address-taken field paths that can be written (direct
/// or via a non-dead local pointer alias), direct field assignments, and root
/// object writes (`*p =`, `(*p) =`, subscript/root assignments).
pub(super) fn guard_escapes(tokens: &[Token]) -> GuardEscapes {
    let AliasInfo { by_name, safe_amps } = collect_aliases(tokens);
    let mut out = GuardEscapes {
        aliases: by_name,
        ..GuardEscapes::default()
    };
    for (i, tok) in tokens.iter().enumerate() {
        if i > 0
            && sym(tokens.get(i), "(")
            && matches!(tokens[i - 1].kind, TokenKind::StringLit(_))
            && let Some(name) = ident(tokens.get(i + 1))
        {
            out.names.insert(name.to_owned());
        }
        if sym(Some(tok), "&") && is_unary_amp(tokens, i) {
            if let Some((path, _)) = parse_path(tokens, i + 1) {
                if path.contains(':') {
                    // `&ptr->field` / `&obj.field` (including the parenthesized
                    // kernel form `&(pdev)->dev` from `dev_err`) takes the
                    // field's address and never exposes the root variable's
                    // own storage; field aliasing is tracked through `paths`.
                    if !safe_amps.contains(&i) {
                        out.paths.insert(path);
                    }
                    continue;
                }
            }
            // Conservatively treat every `&` followed by optional `(` and an
            // identifier as address-of, matching `collect_addressed_names`.
            let mut j = i + 1;
            while sym(tokens.get(j), "(") {
                j += 1;
            }
            if let Some(name) = ident(tokens.get(j)) {
                out.names.insert(name.to_owned());
            }
            continue;
        }
        if i > 0
            && matches!(tok.kind, TokenKind::Ident(_))
            && (sym(tokens.get(i - 1), ".") || sym(tokens.get(i - 1), "->"))
        {
            continue;
        }
        let candidate = match &tok.kind {
            TokenKind::Ident(_) => true,
            TokenKind::Symbol(s) => s == "(" || s == "*",
            _ => false,
        };
        if !candidate {
            continue;
        }
        if let Some((path, end)) = parse_path(tokens, i)
            && path_written(tokens, i, end)
            && (path.contains(':') || !is_decl_lvalue(tokens, i))
        {
            out.paths.insert(path);
        }
    }
    out.paths.extend(guard_lvalue_fn::fallback_paths(tokens));
    out
}

/// Distinguishes unary address-of `&x` from binary bitwise-and `x & y`
/// (where the operand after `&` can also be an identifier).
fn is_unary_amp(tokens: &[Token], i: usize) -> bool {
    match i
        .checked_sub(1)
        .and_then(|p| tokens.get(p))
        .map(|t| &t.kind)
    {
        None => true,
        Some(TokenKind::Ident(_)) => false,
        // `)` may close a cast before a unary `&flag`, so keep it conservative;
        // `]`/`++`/`--` can only end the left operand of a binary `&`.
        Some(TokenKind::Symbol(s)) => !matches!(s.as_str(), "]" | "++" | "--"),
        Some(TokenKind::Keyword(_)) => true,
        Some(_) => false,
    }
}

//! r18-c85: scope-aware loop-written name collection.
//!
//! A loop body or header can shadow an outer local in an inner block or a
//! nested `for` header.  Writes to the inner binding must not mark the outer
//! same-named binding as loop-written.  Collect declaration intervals inside
//! each loop range and attribute every direct write to the innermost visible
//! binding; declarations outside the loop (parameters, enclosing locals, and
//! globals) are intentionally not recorded, so writes that resolve to them
//! are still reported.

use super::loop_decl_names_fn::{collect_shadow_decl_names, is_loop_decl_start};
use super::loop_first_iter_fn::for_each_direct_write_at;
use super::loop_syntax_scan_fn::{
    matching_brace, skip_parens, skip_stmt, skip_to_semi, tok_kw, tok_sym,
};
use super::*;

struct DeclInterval {
    name: String,
    start: usize,
    end: usize,
}

pub(super) fn loop_carry_written_names(
    tokens: &[Token],
    carry: &LoopCarry,
    env: &C11TypeEnv,
) -> BTreeSet<String> {
    let header_shadow = loop_header_decl_names(tokens, carry, env);
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for range in [
        carry.scan_range,
        carry.body_token_range,
        carry.control_token_range,
    ]
    .into_iter()
    .flatten()
    {
        if !ranges.contains(&range) {
            ranges.push(range);
        }
    }
    let mut out = BTreeSet::new();
    for range in ranges {
        scan_outer_writes(tokens, range, env, &header_shadow, &mut out);
    }
    out
}

/// Declarations in the loop's own `for` header shadow outer names for the
/// whole loop (header, body, and post expression).
fn loop_header_decl_names(
    tokens: &[Token],
    carry: &LoopCarry,
    env: &C11TypeEnv,
) -> BTreeSet<String> {
    let Some((lo, hi)) = carry.control_token_range else {
        return BTreeSet::new();
    };
    let Some((init, _cond)) = super::loop_first_iter_fn::for_header_ranges(tokens, lo, hi) else {
        return BTreeSet::new();
    };
    if init.is_empty() || !is_loop_decl_start(tokens, init.start, init.end, env) {
        return BTreeSet::new();
    }
    let mut names = BTreeSet::new();
    collect_shadow_decl_names(tokens, init.start, init.end, &mut names);
    names
}

fn scan_outer_writes(
    tokens: &[Token],
    range: (usize, usize),
    env: &C11TypeEnv,
    header_shadow: &BTreeSet<String>,
    out: &mut BTreeSet<String>,
) {
    let lo = range.0;
    let hi = range.1.min(tokens.len());
    if lo >= hi {
        return;
    }
    let mut decls = Vec::new();
    collect_decl_intervals(tokens, lo, hi, env, &mut decls);
    for_each_direct_write_at(tokens, lo, hi, |idx, name| {
        if header_shadow.contains(name) {
            return;
        }
        if decls
            .iter()
            .any(|d| d.name == name && d.start <= idx && idx < d.end)
        {
            return;
        }
        out.insert(name.to_owned());
    });
}

fn collect_decl_intervals(
    tokens: &[Token],
    lo: usize,
    hi: usize,
    env: &C11TypeEnv,
    out: &mut Vec<DeclInterval>,
) {
    let mut blocks: Vec<(usize, usize, usize)> = vec![(hi, 0, 0)];
    let mut par = 0usize;
    let mut brk = 0usize;
    let mut item_start = true;
    let mut i = lo;
    while i < hi {
        let tok = &tokens[i];
        if tok_kw(tok, "for")
            && tokens.get(i + 1).is_some_and(|t| tok_sym(t, "("))
            && let Some(after) = skip_parens(tokens, i + 1, hi)
            && let Some((init, _cond)) =
                super::loop_first_iter_fn::for_header_ranges(tokens, i + 1, after)
            && !init.is_empty()
            && is_loop_decl_start(tokens, init.start, init.end, env)
        {
            let body_end = skip_stmt(tokens, after, hi).unwrap_or(hi);
            let mut names = BTreeSet::new();
            collect_shadow_decl_names(tokens, init.start, init.end, &mut names);
            for name in names {
                out.push(DeclInterval {
                    name,
                    start: i,
                    end: body_end,
                });
            }
        }
        if item_start && is_loop_decl_start(tokens, i, hi, env) {
            if let Some(end) = skip_to_semi(tokens, i, hi) {
                let mut names = BTreeSet::new();
                collect_shadow_decl_names(tokens, i, end, &mut names);
                let block_end = blocks.last().map_or(hi, |b| b.0);
                for name in names {
                    out.push(DeclInterval {
                        name,
                        start: i,
                        end: block_end,
                    });
                }
                i = end;
                item_start = true;
                continue;
            }
        }
        match &tok.kind {
            TokenKind::Symbol(s) if s == "(" => {
                par += 1;
                item_start = false;
            }
            TokenKind::Symbol(s) if s == ")" => {
                par = par.saturating_sub(1);
                item_start = false;
            }
            TokenKind::Symbol(s) if s == "[" => {
                brk += 1;
                item_start = false;
            }
            TokenKind::Symbol(s) if s == "]" => {
                brk = brk.saturating_sub(1);
                item_start = false;
            }
            TokenKind::Symbol(s) if s == "{" => {
                let close = matching_brace(tokens, i, hi).unwrap_or(hi.saturating_sub(1));
                blocks.push((close, par, brk));
                item_start = true;
            }
            TokenKind::Symbol(s) if s == "}" => {
                if blocks.len() > 1 {
                    blocks.pop();
                }
                item_start = true;
            }
            TokenKind::Symbol(s) if s == ";" => {
                let (_, entry_par, entry_brk) = blocks.last().copied().unwrap_or((hi, 0, 0));
                item_start = par == entry_par && brk == entry_brk;
            }
            _ => {
                item_start = false;
            }
        }
        i += 1;
    }
}

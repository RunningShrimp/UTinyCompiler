//! `( ... )` operands of `typeof(...)`: parenthesized expressions, cast
//! expressions, compound literals and `( type-name )`. Split out of
//! `parse_typeof_expr_fn.rs` to stay within the 300-line file budget.

use super::*;

pub(super) fn typeof_expr_paren(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
    depth: usize,
) -> C11Result<SynthTy> {
    *index += 1; // opening paren
    if sym_at(tokens, *index) == Some("{") {
        // GNU statement expression `({ ... })` (W9L-A2): typed from its last
        // expression statement, the block itself is not lowered.
        let ty = typeof_stmt_expr(tokens, index, file, source_len, env, depth)?;
        if sym_at(tokens, *index) == Some(")") {
            *index += 1;
        }
        return Ok(ty);
    }
    let save = *index;
    if is_type_specifier_start(tokens.get(*index), env) {
        let parsed = parse_type_specifier_with_quals(tokens, index, file, source_len, env)
            .ok()
            .and_then(|(base, quals)| {
                let base_fn = env.specifier_is_fn_type;
                let before = *index;
                let (ty, _) = parse_pointer_stars(base, quals, tokens, index, file, env).ok()?;
                let ty = parse_array_suffixes(ty, tokens, index, file, source_len, env).ok()?;
                // A function type only while no `*` or array suffix turned
                // the type-name into an object type.
                Some((ty, base_fn && *index == before))
            });
        match parsed {
            Some((ty, fn_type)) if sym_at(tokens, *index) == Some(")") => {
                *index += 1; // cast close paren
                if sym_at(tokens, *index) == Some("{") {
                    // Compound literal `( type-name ){ ... }` (C11 6.5.2.5;
                    // kernel kzalloc(): `((kmalloc_token_t){})`, W9L-A1): the
                    // operand is that object, so its type is the type name.
                    // The initializer is skipped balanced; a length completed
                    // from it (`(int[]){1, 2}`) is not synthesized here.
                    *index += 1;
                    skip_balanced(tokens, index, "{", "}");
                    return Ok(SynthTy::object(ty));
                }
                if starts_expr(tokens.get(*index)) {
                    let _ = typeof_expr_typed(tokens, index, file, source_len, env, depth + 1)?;
                }
                return Ok(SynthTy::typed(ty, fn_type));
            }
            _ => *index = save, // not a cast after all: rewind and parse as expression
        }
    }
    let mut inner = typeof_expr_typed(tokens, index, file, source_len, env, depth + 1)?;
    // Parenthesized C comma expressions `(a, b)`: the result type is the
    // right operand's. Without this the call-argument loop in typeof_expr_call
    // mistook the comma for an argument separator and ended the call at the
    // next `)` (kernel kmalloc_node's `((void)(cpu), 0)` argument).
    while sym_at(tokens, *index) == Some(",") {
        *index += 1;
        inner = typeof_expr_typed(tokens, index, file, source_len, env, depth + 1)?;
    }
    if sym_at(tokens, *index) == Some(")") {
        *index += 1;
    }
    Ok(inner)
}

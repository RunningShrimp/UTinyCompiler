use super::*;

/// True when `tokens[index]` starts a declaration attribute that the
/// declaration-specifier loop must consume: a GNU `__attribute__((...))`
/// prefix or a C23 `[[...]]` specifier sequence. Both appear wherever a
/// storage-class specifier is legal, and real-world headers (lz4.h,
/// xxhash.c) expand visibility macros to exactly these forms.
pub(super) fn is_declaration_attribute_start(tokens: &[Token], index: usize) -> bool {
    match tokens.get(index).map(|t| &t.kind) {
        Some(TokenKind::Ident(name)) => {
            // gcc/clang spell the GNU keyword both ways: `__attribute__`
            // and `__attribute` (no trailing `__`, compiler_types.h
            // `__noinstr_section`). Both are implementation-reserved
            // identifiers, so both follow the established `__attribute__`
            // acceptance behavior.
            (name == "__attribute__" || name == "__attribute")
                && matches!(
                    tokens.get(index + 1).map(|t| &t.kind),
                    Some(TokenKind::Symbol(s)) if s == "("
                )
        }
        Some(TokenKind::Symbol(s)) if s == "[" => matches!(
            tokens.get(index + 1).map(|t| &t.kind),
            Some(TokenKind::Symbol(s2)) if s2 == "["
        ),
        _ => false,
    }
}

/// Consumes `__attribute__((...))` or `[[...]]` with balanced nesting.
/// Attribute contents never affect C11 layout or lowering here, so the
/// tokens inside are skipped without interpretation.
pub(super) fn consume_declaration_attribute(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
) -> C11Result<()> {
    match tokens.get(*index).map(|t| &t.kind) {
        Some(TokenKind::Ident(name)) if name == "__attribute__" || name == "__attribute" => {
            *index += 1;
            let mut depth = 0usize;
            while let Some(tok) = tokens.get(*index) {
                if let TokenKind::Symbol(s) = &tok.kind {
                    match s.as_str() {
                        "(" => depth += 1,
                        ")" => {
                            depth -= 1;
                            if depth == 0 {
                                *index += 1;
                                return Ok(());
                            }
                        }
                        _ => {}
                    }
                }
                *index += 1;
            }
            Err(c11_error(
                file,
                source_len..source_len,
                "E-C11-SYNTAX",
                "parse",
                "unterminated __attribute__",
            ))
        }
        _ => {
            // `[[ ... ]]` C23 attribute specifier sequence.
            *index += 2;
            while let Some(tok) = tokens.get(*index) {
                if let TokenKind::Symbol(s) = &tok.kind {
                    if s == "]"
                        && matches!(
                            tokens.get(*index + 1).map(|t| &t.kind),
                            Some(TokenKind::Symbol(s2)) if s2 == "]"
                        )
                    {
                        *index += 2;
                        return Ok(());
                    }
                }
                *index += 1;
            }
            Err(c11_error(
                file,
                source_len..source_len,
                "E-C11-SYNTAX",
                "parse",
                "unterminated [[...]] attribute",
            ))
        }
    }
}

/// Lookahead for `skip_reserved_gap_ident`: starting at an attribute-group
/// position, do the groups still lead to a pointer star? Only that shape
/// (`note_buf_t __percpu __attribute__((x)) *crash_notes`) proves the
/// reserved identifier was a qualifier-style gap token. When the tokens
/// after the attribute groups end a declarator or name the entity
/// (`typedef unsigned long __u64 __attribute__((aligned(8)));`,
/// uapi/linux/types.h `__s128`/`__u128`), the identifier is the declarator
/// *name* and must stay in place for the name parser.
pub(super) fn attr_groups_then_pointer_star(tokens: &[Token], mut i: usize) -> bool {
    loop {
        if matches!(
            tokens.get(i).map(|t| &t.kind),
            Some(TokenKind::Ident(n)) if n == "__attribute__" || n == "__attribute"
        ) {
            i += 1;
            let mut depth = 0usize;
            while let Some(tok) = tokens.get(i) {
                if let TokenKind::Symbol(s) = &tok.kind {
                    match s.as_str() {
                        "(" => depth += 1,
                        ")" => {
                            depth = depth.saturating_sub(1);
                            if depth == 0 {
                                i += 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                i += 1;
            }
            continue;
        }
        if matches!(
            tokens.get(i).map(|t| &t.kind),
            Some(TokenKind::Symbol(s)) if s == "["
        ) && matches!(
            tokens.get(i + 1).map(|t| &t.kind),
            Some(TokenKind::Symbol(s2)) if s2 == "["
        ) {
            // C23 `[[ ... ]]` group: skip to the closing `]]`.
            i += 2;
            while let Some(tok) = tokens.get(i) {
                if let TokenKind::Symbol(s) = &tok.kind {
                    if s == "]"
                        && matches!(
                            tokens.get(i + 1).map(|t| &t.kind),
                            Some(TokenKind::Symbol(s2)) if s2 == "]"
                        )
                    {
                        i += 2;
                        break;
                    }
                }
                i += 1;
            }
            continue;
        }
        break;
    }
    matches!(
        tokens.get(i).map(|t| &t.kind),
        Some(TokenKind::Symbol(s)) if s == "*"
    )
}

/// W5-K1 (B, AC-STD-NATIVE-18): does the declarator `(` at `index` start the
/// `(*name)(params)` function-pointer branch — either `(` + `*`, or `(` +
/// attribute groups that lead to a `*` (`efi_status_t (__efiapi
/// *handler_addr)(u64, void *)`, include/linux/efi.h:1210)?
pub(super) fn paren_declarator_starts_fn_ptr(tokens: &[Token], index: usize) -> bool {
    let paren = matches!(
        tokens.get(index),
        Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "("
    );
    let star = matches!(
        tokens.get(index + 1),
        Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "*"
    );
    paren && (star || attr_groups_then_pointer_star(tokens, index + 1))
}

/// Skips a reserved-namespace identifier in the gap between the declaration
/// specifiers and the declarator (`note_buf_t __percpu *crash_notes;`,
/// mm/percpu.c: the kernel `__percpu_qual` macro chain leaves such a token
/// after macro painting). Only `__`-prefixed identifiers immediately
/// followed by a pointer star, or by attribute groups that themselves lead
/// to a pointer star, are skipped; when the attribute groups end the
/// declarator the identifier is the declarator name (`typedef ... __u64
/// __attribute__((aligned(8)));`) and stays, so ordinary misspelled
/// declarations still diagnose.
pub(super) fn skip_reserved_gap_ident(tokens: &[Token], index: &mut usize) -> bool {
    let is_reserved = matches!(
        tokens.get(*index).map(|t| &t.kind),
        Some(TokenKind::Ident(n)) if n.starts_with("__")
    );
    let continues_declarator = matches!(
        tokens.get(*index + 1).map(|t| &t.kind),
        Some(TokenKind::Symbol(s)) if s == "*"
    ) || attr_groups_then_pointer_star(tokens, *index + 1);
    if is_reserved && continues_declarator {
        *index += 1;
        true
    } else {
        false
    }
}

/// Pointer-declarator front with GNU attribute positions: reserved gap
/// idents, pointer stars and `__attribute__((...))` may interleave freely
/// (`struct s * __attribute__((aligned(1))) *p;`, fs/mount.h:71). One loop
/// subsumes the stars-only and stars-then-attrs shapes the call sites used
/// to spell out.
#[allow(clippy::too_many_arguments)]
pub(super) fn parse_pointer_stars_with_attrs(
    mut ty: C11Type,
    mut quals: Qualifiers,
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<(C11Type, Qualifiers, bool)> {
    // The third value: at least one `*` was consumed (W9M-4b, so
    // `parse_declarator_impl` can tell a bare function-type alias from a
    // pointer declarator).
    let mut had_stars = false;
    loop {
        let before = *index;
        while skip_reserved_gap_ident(tokens, index) {}
        let stars_at = *index;
        let (next_ty, next_quals) = parse_pointer_stars(ty, quals, tokens, index, file, env)?;
        had_stars |= *index != stars_at;
        ty = next_ty;
        quals = next_quals;
        let mut progressed = *index != before;
        while is_declaration_attribute_start(tokens, *index) {
            consume_declaration_attribute(tokens, index, file, source_len)?;
            progressed = true;
        }
        if !progressed {
            return Ok((ty, quals, had_stars));
        }
    }
}

/// Consumes one declaration-attribute group and extracts the semantic bits
/// the frontend uses (`__attribute__((noreturn))` / `__noreturn__` for the
/// kernel's panic/BUG/BUILD_BUG declarations).
pub(super) fn consume_declaration_attribute_attrs(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
) -> C11Result<C23Attrs> {
    if matches!(
        (tokens.get(*index), tokens.get(*index + 1)),
        (
            Some(Token { kind: TokenKind::Symbol(a), .. }),
            Some(Token { kind: TokenKind::Symbol(b), .. })
        ) if a == "[" && b == "["
    ) {
        return parse_c23_attributes(tokens, index, file, source_len);
    }
    let start = *index;
    consume_declaration_attribute(tokens, index, file, source_len)?;
    let mut attrs = C23Attrs::default();
    for tok in &tokens[start..*index] {
        if let TokenKind::Ident(n) = &tok.kind {
            if matches!(n.as_str(), "noreturn" | "__noreturn__") {
                attrs.noreturn = true;
            }
        }
    }
    Ok(attrs)
}

/// Consumes any leading mix of GNU `__attribute__((...))` groups and C23
/// `[[...]]` attributes and returns their semantic bits.
pub(crate) fn parse_leading_attrs(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
) -> C11Result<C23Attrs> {
    let mut attrs = C23Attrs::default();
    loop {
        let before = *index;
        if is_declaration_attribute_start(tokens, *index) {
            attrs.merge(consume_declaration_attribute_attrs(
                tokens, index, file, source_len,
            )?);
        }
        attrs.merge(parse_c23_attributes(tokens, index, file, source_len)?);
        if *index == before {
            return Ok(attrs);
        }
    }
}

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

/// Skips a reserved-namespace identifier in the gap between the declaration
/// specifiers and the declarator (`note_buf_t __percpu *crash_notes;`,
/// mm/percpu.c: the kernel `__percpu_qual` macro chain leaves such a token
/// after macro painting). Only `__`-prefixed identifiers immediately
/// followed by an attribute or a pointer star are skipped, so ordinary
/// misspelled declarations still diagnose.
pub(super) fn skip_reserved_gap_ident(tokens: &[Token], index: &mut usize) -> bool {
    let is_reserved = matches!(
        tokens.get(*index).map(|t| &t.kind),
        Some(TokenKind::Ident(n)) if n.starts_with("__")
    );
    let continues_declarator = matches!(
        tokens.get(*index + 1).map(|t| &t.kind),
        Some(TokenKind::Symbol(s)) if s == "*"
    ) || is_declaration_attribute_start(tokens, *index + 1);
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
) -> C11Result<(C11Type, Qualifiers)> {
    loop {
        let before = *index;
        while skip_reserved_gap_ident(tokens, index) {}
        let (next_ty, next_quals) = parse_pointer_stars(ty, quals, tokens, index, file, env)?;
        ty = next_ty;
        quals = next_quals;
        let mut progressed = *index != before;
        while is_declaration_attribute_start(tokens, *index) {
            consume_declaration_attribute(tokens, index, file, source_len)?;
            progressed = true;
        }
        if !progressed {
            return Ok((ty, quals));
        }
    }
}

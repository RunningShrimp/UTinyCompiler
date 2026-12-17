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

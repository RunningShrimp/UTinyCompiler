//! GNU asm register label after a declarator name (`register unsigned long
//! sp asm("rsp");`): decorative for the VM and native targets — no codegen
//! honors the register pin yet. Extracted from variable_decl.rs (W5-B,
//! 2026-12-18) to keep that file within the 300-line module layout gate;
//! shared with block-scope declarations (W9-J1, 2026-12-19).
use super::*;

/// Consumes `asm("...")` after a declarator name, if present. The asm
/// keywords only become Keyword tokens in the native profile, so this is
/// inert for strict C11.
pub(crate) fn consume_asm_label(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
) -> C11Result<()> {
    if matches!(
        tokens.get(*index).map(|t| &t.kind),
        Some(TokenKind::Keyword(k))
            if matches!(k.as_str(), "asm" | "__asm__" | "asm_inline")
    ) {
        *index += 1;
        expect_slice_sym(tokens, index, "(", file, source_len)?;
        let mut depth = 0usize;
        while let Some(t) = tokens.get(*index) {
            match &t.kind {
                TokenKind::Symbol(s) if s == "(" => depth += 1,
                TokenKind::Symbol(s) if s == ")" => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                _ => {}
            }
            *index += 1;
        }
        expect_slice_sym(tokens, index, ")", file, source_len)?;
    }
    Ok(())
}

impl DeclParser {
    pub(super) fn consume_asm_label(&mut self) -> C11Result<()> {
        consume_asm_label(&self.tokens, &mut self.index, &self.file, self.source_len)
    }
}

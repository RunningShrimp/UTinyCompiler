//! GNU asm register label after a declarator name (`register unsigned long
//! sp asm("rsp");`): decorative for the VM and native targets. Extracted
//! from variable_decl.rs (W5-B, 2026-12-18) to keep that file within the
//! 300-line module layout gate.
use super::*;

impl DeclParser {
    /// Consumes `asm("...")` after a declarator name, if present. The asm
    /// keywords only become Keyword tokens in the native profile, so this
    /// is inert for strict C11.
    pub(super) fn consume_asm_label(&mut self) -> C11Result<()> {
        if matches!(
            self.tokens.get(self.index).map(|t| &t.kind),
            Some(TokenKind::Keyword(k))
                if matches!(k.as_str(), "asm" | "__asm__" | "asm_inline")
        ) {
            self.index += 1;
            self.expect_sym("(")?;
            let mut depth = 0usize;
            while let Some(t) = self.tokens.get(self.index) {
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
                self.index += 1;
            }
            self.expect_sym(")")?;
        }
        Ok(())
    }
}

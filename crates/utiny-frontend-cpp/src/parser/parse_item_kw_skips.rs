//! Keyword-prefix skip branches of `parse_item_inner`, split out for the
//! 300-line layout rule (TEST-LAYOUT-05). Each helper either advances the
//! token cursor past a declaration form that needs no lowering or reports
//! the position where the form went wrong.

use super::{Parser, Token, TokenKind};

impl<'a> Parser<'a> {
    /// C++17 `inline namespace`: the `inline` specifier is semantically
    /// ignorable here, and real-world headers (fmt's `FMT_BEGIN_NAMESPACE`)
    /// open namespaces this way, so `inline` is skipped whenever it fronts
    /// `namespace`. A second form comes from macros such as fmt's `FMT_FUNC`
    /// (= `inline`) before an out-of-line qualified member definition —
    /// `detail::utf8_to_utf16::utf8_to_utf16(...)`: that qualified name
    /// carries no return type, so `inline` must be skipped for the
    /// qualified-definition path to see it. A bare `inline` function still
    /// falls through to the ordinary declaration path.
    /// True when the next tokens are `inline namespace` (the caller then
    /// records transparency before the specifier is consumed).
    pub(super) fn peek_inline_namespace(&self) -> bool {
        self.peek_kw("inline")
            && matches!(self.peek_at(1), Some(Token { kind: TokenKind::Kw(k), .. }) if *k == "namespace")
    }

    pub(super) fn skip_inline_specifier_prefixes(&mut self) {
        if self.peek_inline_namespace() {
            self.pos += 1;
            return;
        }
        if self.peek_kw("inline")
            && matches!(
                self.peek_at(1),
                Some(Token {
                    kind: TokenKind::Ident(_),
                    ..
                })
            )
            && matches!(
                self.peek_at(2),
                Some(Token {
                    kind: TokenKind::Sym("::"),
                    ..
                })
            )
        {
            self.pos += 1;
        }
    }

    /// Skip to the terminating `;` of an instantiation declaration,
    /// tracking `<`, `(`, `[` nesting (and their closers, with `>>` counted
    /// as two). `what` names the form for the diagnostic.
    fn skip_to_instantiation_semi(&mut self, what: &str) -> Result<(), ()> {
        let mut angle_depth = 0_isize;
        let mut terminated = false;
        while !self.at_end() {
            match &self.tokens[self.pos].kind {
                TokenKind::Sym("<" | "(" | "[") => angle_depth += 1,
                TokenKind::Sym(">>") => angle_depth -= 2,
                TokenKind::Sym(">" | ")" | "]") => angle_depth -= 1,
                TokenKind::Sym(";") if angle_depth <= 0 => {
                    self.pos += 1;
                    terminated = true;
                    break;
                }
                _ => {}
            }
            self.pos += 1;
        }
        if !terminated {
            self.err_here(format!("expected `;` after {what}"));
            return Err(());
        }
        Ok(())
    }

    /// `extern template [decl-head] name<Args>(params) -> T;` — an explicit
    /// instantiation declaration. It never has a body; parse and drop (no
    /// lowering impact). Returns `false` when the form does not apply.
    pub(super) fn try_extern_template_skip(&mut self) -> Result<bool, ()> {
        if !(self.peek_kw("extern")
            && matches!(
                self.peek_at(1),
                Some(Token {
                    kind: TokenKind::Kw("template"),
                    ..
                })
            ))
        {
            return Ok(false);
        }
        self.pos += 2;
        self.skip_to_instantiation_semi("extern template declaration")?;
        Ok(true)
    }

    /// `template FMT_API auto name(args) noexcept -> T;` — an explicit
    /// instantiation declaration (`template` not followed by `<`). It never
    /// has a body; parse and drop (no lowering impact). Returns `false` when
    /// the form does not apply.
    pub(super) fn try_explicit_instantiation_skip(&mut self) -> Result<bool, ()> {
        if !(self.peek_kw("template")
            && !matches!(
                self.peek_at(1),
                Some(t) if t.kind == TokenKind::Sym("<")
            ))
        {
            return Ok(false);
        }
        self.pos += 1;
        self.skip_to_instantiation_semi("explicit instantiation declaration")?;
        Ok(true)
    }
}

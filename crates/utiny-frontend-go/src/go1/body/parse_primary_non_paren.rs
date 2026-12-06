use super::*;

mod allocation;
mod arithmetic;
mod conversion;
mod literal;
mod sequence;
mod unary;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    #[inline(never)]
    pub(super) fn parse_primary_non_paren(&mut self, tok: &'a Token<'a>) -> Go1Result<Expr> {
        let span = tok.span.clone();
        match tok.text {
            "+" | "-" | "!" | "^" => self.parse_unary(tok),
            "<-" => self.primary_recv(tok, span),
            "&" => self.primary_addr(tok, span),
            "*" => self.primary_deref(tok, span),
            "(" => self.primary_paren(tok, span),
            "[" => self.parse_bracket_expr(span),
            "true" | "false" | "nil" | "iota" => self.primary_const_literal(tok, span),
            text if text.starts_with('"') || text.starts_with('`') => {
                self.primary_const_literal(tok, span)
            }
            text if text.starts_with('\'') => self.primary_const_literal(tok, span),
            text if text.as_bytes()[0].is_ascii_digit() || text.starts_with('.') => {
                self.primary_const_literal(tok, span)
            }
            "new" if self.cursor.consume("(") => self.primary_new(tok, span),
            "recover" if self.cursor.consume("(") => self.primary_recover(tok, span),
            "struct" => self.primary_struct(tok, span),
            "map" => self.parse_map_literal(span),
            "func" => self.parse_closure_literal(span),
            "make" if self.cursor.consume("(") => self.primary_make(tok, span),
            "append" if self.cursor.consume("(") => self.primary_append(tok, span),
            "copy" if self.cursor.consume("(") => self.primary_copy(tok, span),
            "complex" if self.cursor.consume("(") => self.primary_complex(tok, span),
            "real" | "imag" if self.cursor.consume("(") => self.primary_real_imag(tok, span),
            "min" | "max"
                if self.scopes.iter().all(|s| !s.contains_key(tok.text))
                    && !self.definitions.contains_key(tok.text)
                    && self.cursor.consume("(") =>
            {
                self.primary_min_max(tok, span)
            }
            "len" | "cap" if self.cursor.consume("(") => self.primary_len_cap(tok, span),
            text if self.templates.types.contains_key(text) => {
                self.primary_template_conversion(tok, span)
            }
            text if self.env.lookup_type(text).is_some() => {
                self.primary_named_conversion(tok, span)
            }
            name if is_identifier(name) => self.primary_identifier(tok, span),
            _ => Err(go1_error(
                self.cursor.file,
                span,
                "E-GO1-SYNTAX",
                "parse",
                "expected expression",
            )),
        }
    }
}

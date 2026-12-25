use super::super::super::parse_top_level::consume_asm_label_fn::consume_asm_label;
use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Parse the declaration specifiers of a local declaration, including the
    /// C23 `typeof(name)` / `typeof_unqual(name)` forms that reuse a visible
    /// local's type instead of going through the global type parser.
    pub(super) fn parse_local_decl_base_type(&mut self) -> C11Result<(C11Type, Qualifiers)> {
        let (base_ty, base_quals) = if matches!(
            self.peek(),
            Some(Token { kind: TokenKind::Keyword(k), .. }) if k == "typeof" || k == "typeof_unqual"
        ) {
            let strip_quals = self.peek_kw("typeof_unqual");
            let save = self.index;
            self.index += 1;
            if self.consume_sym("(") {
                if let Some(Token {
                    kind: TokenKind::Ident(vname),
                    ..
                }) = self.peek().cloned()
                {
                    if let Some(loc) = self.find_local(&vname) {
                        if matches!(
                            self.tokens.get(self.index + 1),
                            Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ")"
                        ) {
                            self.index += 2;
                            let q = if strip_quals {
                                Qualifiers::default()
                            } else {
                                loc.quals
                            };
                            // A local is an object, never a function type (W9M-4b).
                            self.env.specifier_is_fn_type = false;
                            (loc.ty, q)
                        } else {
                            self.index = save;
                            parse_type_specifier_with_quals(
                                self.tokens,
                                &mut self.index,
                                self.file,
                                self.source_len,
                                self.env,
                            )?
                        }
                    } else {
                        self.index = save;
                        parse_type_specifier_with_quals(
                            self.tokens,
                            &mut self.index,
                            self.file,
                            self.source_len,
                            self.env,
                        )?
                    }
                } else {
                    self.index = save;
                    parse_type_specifier_with_quals(
                        self.tokens,
                        &mut self.index,
                        self.file,
                        self.source_len,
                        self.env,
                    )?
                }
            } else {
                self.index = save;
                parse_type_specifier_with_quals(
                    self.tokens,
                    &mut self.index,
                    self.file,
                    self.source_len,
                    self.env,
                )?
            }
        } else {
            parse_type_specifier_with_quals(
                self.tokens,
                &mut self.index,
                self.file,
                self.source_len,
                self.env,
            )?
        };
        Ok((base_ty, base_quals))
    }

    /// What may trail a local declarator before its initializer or the end
    /// of the declaration: the asm register clause of a local register
    /// variable (`register T v asm("reg");`, kernel uaccess.h get_user),
    /// then GNU declaration attributes — the file-scope order. Both are
    /// decorative here; no codegen honors the register pin.
    pub(super) fn consume_declarator_tail(&mut self) -> C11Result<super::super::super::C23Attrs> {
        consume_asm_label(self.tokens, &mut self.index, self.file, self.source_len)?;
        let mut attrs = super::super::super::C23Attrs::default();
        while is_declaration_attribute_start(self.tokens, self.index) {
            attrs.merge(consume_declaration_attribute_attrs(
                self.tokens,
                &mut self.index,
                self.file,
                self.source_len,
            )?);
        }
        Ok(attrs)
    }

    /// Completes a block-scope `T name[]` declarator's outer incomplete
    /// dimension from the initializer, including declarators whose array
    /// suffix was parsed by `parse_declarator` (function-pointer arrays,
    /// multidimensional `[][N]`, trailing GNU attributes).
    pub(super) fn complete_local_unsized_array(&mut self, ty: C11Type) -> C11Result<C11Type> {
        match ty {
            C11Type::IncompleteArray(elem) => {
                let len = self.local_unsized_initializer_len(&elem);
                if len == 0 {
                    return Ok(C11Type::IncompleteArray(elem));
                }
                let arr_ty = C11Type::Array(elem, len);
                self.env.intern_ir(&arr_ty);
                Ok(arr_ty)
            }
            other => Ok(other),
        }
    }

    /// Length of a block-scope unsized array initializer: C11 6.7.9p22
    /// takes the highest designated index into account.
    pub(super) fn local_unsized_initializer_len(&mut self, elem: &C11Type) -> u64 {
        let eq = matches!(
            self.tokens.get(self.index),
            Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "="
        );
        if !eq {
            return 0;
        }
        let start = self.index + 1;
        let mut end = start;
        let mut depth = 0usize;
        while let Some(tok) = self.tokens.get(end) {
            if let TokenKind::Symbol(s) = &tok.kind {
                match s.as_str() {
                    "{" | "(" | "[" => depth += 1,
                    "}" | ")" | "]" => depth = depth.saturating_sub(1),
                    ";" | "," if depth == 0 => break,
                    _ => {}
                }
            }
            end += 1;
        }
        super::super::count_unsized_array_items(
            elem,
            &self.tokens[start..end],
            self.file,
            self.source_len,
            self.env,
        ) as u64
    }
}

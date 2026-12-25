use super::*;

impl DeclParser {
    pub(super) fn parse_param_list(
        &mut self,
        env: &mut C11TypeEnv,
    ) -> C11Result<(Vec<Parameter>, bool)> {
        let mut params = Vec::new();
        let mut is_variadic = false;
        if matches!(
            (self.tokens.get(self.index), self.tokens.get(self.index + 1)),
            (
                Some(Token { kind: TokenKind::Keyword(k), .. }),
                Some(Token { kind: TokenKind::Symbol(s), .. })
            ) if k == "void" && s == ")"
        ) {
            self.index += 2;
        } else if !self.consume_sym(")") {
            loop {
                if self.consume_sym("...") {
                    is_variadic = true;
                    self.expect_sym(")")?;
                    break;
                }
                let pattrs = parse_c23_attributes(
                    &self.tokens,
                    &mut self.index,
                    &self.file,
                    self.source_len,
                )?;
                let (pbase, pquals) = parse_type_specifier_with_quals(
                    &self.tokens,
                    &mut self.index,
                    &self.file,
                    self.source_len,
                    env,
                )?;
                let (raw_pname, pty, final_quals, pspan) = parse_param_declarator(
                    pbase,
                    pquals,
                    &self.tokens,
                    &mut self.index,
                    &self.file,
                    self.source_len,
                    env,
                )?;
                let mut pattrs_post = parse_c23_attributes(
                    &self.tokens,
                    &mut self.index,
                    &self.file,
                    self.source_len,
                )?;
                while is_declaration_attribute_start(&self.tokens, self.index) {
                    pattrs_post.merge(consume_declaration_attribute_attrs(
                        &self.tokens,
                        &mut self.index,
                        &self.file,
                        self.source_len,
                    )?);
                }
                let is_unnamed = raw_pname.is_empty();
                let pname = if is_unnamed {
                    format!("__unnamed_param_{}", params.len())
                } else {
                    raw_pname
                };
                let maybe_unused = is_unnamed || pattrs.maybe_unused || pattrs_post.maybe_unused;
                if pty == C11Type::Void {
                    return Err(self.error_at(
                        pspan,
                        "E-TYPE-INCOMPLETE",
                        "parameter cannot have incomplete type void",
                        "type_check",
                    ));
                }
                utiny_frontend_spi::local_slot_limit(&self.file, pspan.clone(), params.len())?;
                if !is_unnamed {
                    if let Some(prev) = params.iter().find(|p: &&Parameter| p.name == pname) {
                        let mut err = self.error_at(
                            pspan,
                            "E-C11-DUPLICATE-PARAMETER",
                            "parameter name is declared more than once",
                            "type_check",
                        );
                        err.related.push(RelatedSpan::new(
                            self.file.clone(),
                            prev.span.start,
                            prev.span.end,
                            "previous parameter",
                        ));
                        return Err(err);
                    }
                }
                params.push(Parameter {
                    name: pname,
                    ty: pty,
                    quals: final_quals,
                    span: pspan,
                    maybe_unused,
                });
                if self.consume_sym(")") {
                    break;
                }
                self.expect_sym(",")?;
            }
        }
        Ok((params, is_variadic))
    }
}

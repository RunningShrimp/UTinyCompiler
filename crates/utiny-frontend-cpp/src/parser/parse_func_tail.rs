use super::*;

impl<'a> Parser<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn parse_func_tail(
        &mut self,
        start: usize,
        template_params: Vec<TemplateParam>,
        qualifier_path: Vec<QualifiedSeg>,
        name: FuncName,
        name_span: Span,
        mut return_type: Option<TypeExpr>,
        specs: &DeclSpecs,
        in_class_body: bool,
    ) -> Result<FuncDecl, ()> {
        let params = self.parse_param_list()?;
        let mut is_const = false;
        let mut is_noexcept = false;
        let mut is_override = false;
        let mut is_final = false;
        let mut is_pure_virtual = false;

        loop {
            if self.consume_kw("const") {
                is_const = true;
            } else if self.consume_kw("noexcept") {
                is_noexcept = true;
                if self.consume_sym("(") {
                    let _ = self.parse_expr();
                    let _ = self.expect_sym(")");
                }
            } else if self.consume_ident_eq("override") {
                is_override = true;
            } else if self.consume_ident_eq("final") {
                is_final = true;
            } else if self.consume_sym("&") || self.consume_sym("&&") || self.consume_kw("volatile")
            {
                // ref-qualifier ignored cleanly
            } else if self.consume_sym("->") {
                return_type = Some(self.parse_type_expr()?);
            } else {
                break;
            }
        }

        // `= 0;` | `= default;` | `= delete;`
        if self.consume_sym("=") {
            if self.consume_kw("default") {
                let end = self.expect_sym(";")?.end;
                return Ok(FuncDecl {
                    template_params,
                    qualifier_path,
                    name,
                    return_type,
                    params,
                    is_const,
                    is_virtual: specs.is_virtual,
                    is_override,
                    is_final,
                    is_pure_virtual: false,
                    is_static: specs.is_static,
                    is_inline: specs.is_inline || in_class_body,
                    is_constexpr: specs.is_constexpr,
                    is_explicit: specs.is_explicit,
                    is_noexcept,
                    is_extern_c: self.in_extern_c,
                    ctor_inits: Vec::new(),
                    body: FuncBody::Defaulted,
                    name_span,
                    span: start..end,
                });
            }
            if self.consume_kw("delete") {
                let end = self.expect_sym(";")?.end;
                return Ok(FuncDecl {
                    template_params,
                    qualifier_path,
                    name,
                    return_type,
                    params,
                    is_const,
                    is_virtual: specs.is_virtual,
                    is_override,
                    is_final,
                    is_pure_virtual: false,
                    is_static: specs.is_static,
                    is_inline: specs.is_inline || in_class_body,
                    is_constexpr: specs.is_constexpr,
                    is_explicit: specs.is_explicit,
                    is_noexcept,
                    is_extern_c: self.in_extern_c,
                    ctor_inits: Vec::new(),
                    body: FuncBody::Deleted,
                    name_span,
                    span: start..end,
                });
            }
            if matches!(
                self.peek(),
                Some(Token {
                    kind: TokenKind::IntLit { value: 0, .. },
                    ..
                })
            ) {
                self.pos += 1;
                is_pure_virtual = true;
                let end = self.expect_sym(";")?.end;
                return Ok(FuncDecl {
                    template_params,
                    qualifier_path,
                    name,
                    return_type,
                    params,
                    is_const,
                    is_virtual: specs.is_virtual || is_pure_virtual,
                    is_override,
                    is_final,
                    is_pure_virtual,
                    is_static: specs.is_static,
                    is_inline: specs.is_inline,
                    is_constexpr: specs.is_constexpr,
                    is_explicit: specs.is_explicit,
                    is_noexcept,
                    is_extern_c: self.in_extern_c,
                    ctor_inits: Vec::new(),
                    body: FuncBody::DeclOnly,
                    name_span,
                    span: start..end,
                });
            }
            self.err_here("expected `0`, `default`, or `delete` after `=`");
            return Err(());
        }

        // Constructor member initializer list `: a(1), Base(x)`
        let mut ctor_inits = Vec::new();
        if self.consume_sym(":") {
            loop {
                let istart = self.cur_span().start;
                let (first, _) = self.expect_ident()?;
                let mut iname = first;
                // Qualified base-class initializer (e.g. `std::runtime_error(m)`)
                while self.consume_sym("::") {
                    let _ = self.consume_kw("template");
                    let (seg, _) = self.expect_ident()?;
                    iname.push_str("::");
                    iname.push_str(&seg);
                }
                let targs = if self.peek_sym("<") {
                    self.parse_template_args()?
                } else {
                    Vec::new()
                };
                let args = if self.consume_sym("(") {
                    let a = self.parse_arg_list(")")?;
                    self.expect_sym(")")?;
                    a
                } else if self.consume_sym("{") {
                    let a = self.parse_arg_list("}")?;
                    self.expect_sym("}")?;
                    a
                } else {
                    self.err_here("expected `(` or `{` in member initializer");
                    return Err(());
                };
                let iend = self.prev_span().end;
                ctor_inits.push(MemberInit {
                    name: iname,
                    template_args: targs,
                    args,
                    span: istart..iend,
                });
                if !self.consume_sym(",") {
                    break;
                }
            }
        }

        if self.consume_sym(";") {
            return Ok(FuncDecl {
                template_params,
                qualifier_path,
                name,
                return_type,
                params,
                is_const,
                is_virtual: specs.is_virtual,
                is_override,
                is_final,
                is_pure_virtual,
                is_static: specs.is_static,
                is_inline: specs.is_inline,
                is_constexpr: specs.is_constexpr,
                is_explicit: specs.is_explicit,
                is_noexcept,
                is_extern_c: self.in_extern_c,
                ctor_inits,
                body: FuncBody::DeclOnly,
                name_span,
                span: start..self.prev_span().end,
            });
        }

        let (stmts, bend) = self.parse_block_stmts()?;
        Ok(FuncDecl {
            template_params,
            qualifier_path,
            name,
            return_type,
            params,
            is_const,
            is_virtual: specs.is_virtual,
            is_override,
            is_final,
            is_pure_virtual,
            is_static: specs.is_static,
            is_inline: specs.is_inline || in_class_body,
            is_constexpr: specs.is_constexpr,
            is_explicit: specs.is_explicit,
            is_noexcept,
            is_extern_c: self.in_extern_c,
            ctor_inits,
            body: FuncBody::Block(stmts),
            name_span,
            span: start..bend,
        })
    }
}

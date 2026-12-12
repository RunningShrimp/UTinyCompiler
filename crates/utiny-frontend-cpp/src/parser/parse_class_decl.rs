use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_class_decl(
        &mut self,
        start: usize,
        template_params: Option<Vec<TemplateParam>>,
    ) -> Result<ClassDecl, ()> {
        let kind = if self.consume_kw("class") {
            ClassKind::Class
        } else if self.consume_kw("struct") {
            ClassKind::Struct
        } else {
            self.consume_kw("union");
            ClassKind::Union
        };
        let _ = self.parse_attributes();
        let (name, name_span) = if let Some(pair) = self.consume_any_ident() {
            self.known_types.insert(pair.0.clone());
            pair
        } else {
            (format!("__anon_class_{start}"), start..start)
        };
        let partial_spec_args = if self.peek_sym("<") {
            Some(self.parse_template_args()?)
        } else {
            None
        };
        let is_final = self.consume_ident_eq("final");

        if self.consume_sym(";") {
            return Ok(ClassDecl {
                kind,
                name,
                template_params: template_params.unwrap_or_default(),
                partial_spec_args,
                is_final,
                bases: Vec::new(),
                members: Vec::new(),
                is_forward_decl: true,
                span: start..self.prev_span().end,
                name_span,
            });
        }

        let mut bases = Vec::new();
        if self.consume_sym(":") {
            loop {
                let bstart = self.cur_span().start;
                let mut is_virtual = false;
                let mut access = match kind {
                    ClassKind::Class => Access::Private,
                    ClassKind::Struct | ClassKind::Union => Access::Public,
                };
                loop {
                    if self.consume_kw("virtual") {
                        is_virtual = true;
                    } else if self.consume_kw("public") {
                        access = Access::Public;
                    } else if self.consume_kw("protected") {
                        access = Access::Protected;
                    } else if self.consume_kw("private") {
                        access = Access::Private;
                    } else {
                        break;
                    }
                }
                let ty = self.parse_type_expr()?;
                let bend = self.prev_span().end;
                bases.push(BaseSpec {
                    access,
                    is_virtual,
                    ty,
                    span: bstart..bend,
                });
                if !self.consume_sym(",") {
                    break;
                }
            }
        }

        self.expect_sym("{")?;
        let mut cur_access = match kind {
            ClassKind::Class => Access::Private,
            ClassKind::Struct | ClassKind::Union => Access::Public,
        };
        let mut members = Vec::new();

        while !self.at_end() && !self.peek_sym("}") {
            if self.consume_sym(";") {
                continue;
            }
            if self.consume_kw("public") {
                self.expect_sym(":")?;
                cur_access = Access::Public;
                continue;
            }
            if self.consume_kw("protected") {
                self.expect_sym(":")?;
                cur_access = Access::Protected;
                continue;
            }
            if self.consume_kw("private") {
                self.expect_sym(":")?;
                cur_access = Access::Private;
                continue;
            }
            let prev = self.pos;
            match self.parse_class_member(&name, cur_access) {
                Ok(mut ms) => members.append(&mut ms),
                Err(()) => {
                    if !self.sync_to_stmt_or_item(prev) {
                        break;
                    }
                }
            }
        }

        let end = self.expect_sym("}")?.end;
        let _ = self.consume_sym(";");
        Ok(ClassDecl {
            kind,
            name,
            template_params: template_params.unwrap_or_default(),
            partial_spec_args,
            is_final,
            bases,
            members,
            is_forward_decl: false,
            span: start..end,
            name_span,
        })
    }

    fn parse_class_member(
        &mut self,
        class_name: &str,
        access: Access,
    ) -> Result<Vec<ClassMember>, ()> {
        let mstart = self.cur_span().start;
        let _ = self.parse_attributes();

        if self.consume_kw("friend") {
            // Friend CLASS: keep the original swallow-to-terminator path.
            // Friend FUNCTION ([namespace.memdef]p3): when a '(' follows before
            // the terminator, parse as a real declaration so the free function
            // registers in the enclosing namespace and is visible to later
            // unqualified calls.
            if !self.peek_kw("class") && !self.peek_kw("struct") {
                let save = self.pos;
                let mut saw_paren = false;
                while !self.at_end() && !self.peek_sym(";") && !self.peek_sym("{") {
                    if self.peek_sym("(") {
                        saw_paren = true;
                        break;
                    }
                    self.pos += 1;
                }
                if saw_paren {
                    self.pos = save;
                    return match self.parse_decl_item(mstart, None, Some(class_name))? {
                        Some(Item::Function(func)) => {
                            Ok(vec![ClassMember::FriendFunction { func, access }])
                        }
                        Some(other) => Ok(vec![ClassMember::NestedItem {
                            item: Box::new(other),
                            access,
                        }]),
                        None => Ok(Vec::new()),
                    };
                }
                self.pos = save;
            }
            let _ = self.consume_kw("class") || self.consume_kw("struct");
            let cname = self.consume_any_ident().map(|(n, _)| n).unwrap_or_default();
            while !self.at_end() && !self.peek_sym(";") && !self.peek_sym("{") {
                self.pos += 1;
            }
            if self.peek_sym("{") {
                self.skip_balanced_braces();
            } else {
                let _ = self.consume_sym(";");
            }
            return Ok(vec![ClassMember::Friend {
                class_name: cname,
                span: mstart..self.prev_span().end,
            }]);
        }

        if self.consume_kw("static_assert") {
            self.expect_sym("(")?;
            let cond = self.parse_expr_no_comma()?;
            let msg = if self.consume_sym(",") {
                if let Some(Token {
                    kind: TokenKind::StrLit(b),
                    ..
                }) = self.peek().cloned()
                {
                    self.pos += 1;
                    Some(String::from_utf8_lossy(&b).into_owned())
                } else {
                    None
                }
            } else {
                None
            };
            self.expect_sym(")")?;
            let end = self.expect_sym(";")?.end;
            return Ok(vec![ClassMember::NestedItem {
                item: Box::new(Item::StaticAssert {
                    cond,
                    msg,
                    span: mstart..end,
                }),
                access,
            }]);
        }

        let template_params = if self.peek_kw("template") {
            let params = self.parse_template_params()?;
            for p in &params {
                if let TemplateParam::Type { name, .. } = p {
                    self.known_types.insert(name.clone());
                }
            }
            Some(params)
        } else {
            None
        };

        if self.consume_kw("typedef") {
            let it = self.parse_typedef(mstart)?;
            return Ok(vec![ClassMember::NestedItem {
                item: Box::new(it),
                access,
            }]);
        }
        if self.consume_kw("using") {
            let (alias_name, _) = self.expect_ident()?;
            if self.consume_sym("=") {
                let target = self.parse_type_expr()?;
                let end = self.expect_sym(";")?.end;
                self.known_types.insert(alias_name.clone());
                return Ok(vec![ClassMember::NestedItem {
                    item: Box::new(Item::UsingAlias {
                        name: alias_name,
                        template_params: template_params.unwrap_or_default(),
                        target,
                        span: mstart..end,
                    }),
                    access,
                }]);
            }
            while !self.at_end() && !self.consume_sym(";") {
                self.pos += 1;
            }
            return Ok(Vec::new());
        }
        if self.peek_kw("enum") {
            let it = self.parse_enum(mstart)?;
            return Ok(vec![ClassMember::NestedItem {
                item: Box::new(it),
                access,
            }]);
        }
        if self.peek_kw("class") || self.peek_kw("struct") || self.peek_kw("union") {
            let save = self.pos;
            let is_cd = self.looks_like_class_decl();
            self.pos = save;
            if is_cd {
                let cd = self.parse_class_decl(mstart, template_params)?;
                // [class.union.anon]: anon union members join the enclosing scope.
                if cd.name.starts_with("__anon") {
                    let mut promoted = Vec::new();
                    super::promote_anon_fields::promote_anon_fields(&cd.members, &mut promoted);
                    if !promoted.is_empty() {
                        return Ok(promoted);
                    }
                }
                return Ok(vec![ClassMember::NestedItem {
                    item: Box::new(Item::Class(cd)),
                    access,
                }]);
            }
        }

        match self.parse_decl_item(mstart, template_params, Some(class_name))? {
            Some(Item::Function(func)) => Ok(vec![ClassMember::Method { func, access }]),
            Some(Item::GlobalVar(vars)) => Ok(vars
                .into_iter()
                .map(|decl| ClassMember::Field { decl, access })
                .collect()),
            Some(other) => Ok(vec![ClassMember::NestedItem {
                item: Box::new(other),
                access,
            }]),
            None => Ok(Vec::new()),
        }
    }
}

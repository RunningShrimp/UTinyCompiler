use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_decl_specs(&mut self) -> DeclSpecs {
        let mut specs = DeclSpecs::default();
        loop {
            let (mu, _) = self.parse_attributes();
            if mu {
                specs.is_maybe_unused = true;
            }
            if self.consume_kw("static") {
                specs.is_static = true;
            } else if self.consume_kw("inline") {
                specs.is_inline = true;
            } else if self.consume_kw("constexpr")
                || self.consume_kw("consteval")
                || self.consume_kw("constinit")
            {
                specs.is_constexpr = true;
            } else if self.consume_kw("virtual") {
                specs.is_virtual = true;
            } else if self.consume_kw("explicit") {
                specs.is_explicit = true;
            } else if self.consume_kw("extern") {
                specs.is_extern = true;
            } else if self.consume_kw("mutable") {
                specs.is_mutable = true;
            } else if self.consume_kw("friend") {
                specs.is_friend = true;
            } else if self.consume_kw("typedef") {
                specs.is_typedef = true;
            } else if self.consume_kw("register") || self.consume_kw("thread_local") {
                // ignored storage specifiers
            } else {
                break;
            }
        }
        specs
    }

    pub(super) fn parse_decl_item(
        &mut self,
        start: usize,
        template_params: Option<Vec<TemplateParam>>,
        enclosing_class: Option<&str>,
    ) -> Result<Option<Item>, ()> {
        let specs = self.parse_decl_specs();
        let tparams = template_params.unwrap_or_default();

        // 0. Struct/class definition used as a decl-specifier at namespace
        // scope: `constexpr struct {...} name[] = {{...}, {...}};` (anonymous
        // aggregates) or `struct Tag {...} x{...};`.
        if enclosing_class.is_none()
            && (self.peek_kw("struct") || self.peek_kw("class") || self.peek_kw("union"))
            && {
                let save = self.pos;
                let ok = self.looks_like_class_decl();
                self.pos = save;
                ok
            }
        {
            let cd = self.parse_class_decl(start, None)?;
            if let Some(vars) = self.parse_class_trailing_vars(&cd.name, cd.name_span.clone())? {
                return Ok(Some(Item::GlobalVar(vars)));
            }
            return Ok(Some(Item::Class(cd)));
        }

        // 1. Destructor inside class: `~ClassName(...)`
        if self.peek_sym("~") {
            self.pos += 1;
            let (dname, nspan) = self.expect_ident()?;
            let func = self.parse_func_tail(
                start,
                tparams,
                Vec::new(),
                FuncName::Destructor(dname),
                nspan,
                None,
                &specs,
                enclosing_class.is_some(),
            )?;
            return Ok(Some(Item::Function(func)));
        }

        // 2. Constructor inside class: `ClassName(...)`
        if let Some(cname) = enclosing_class {
            if self.peek_ident(cname)
                && matches!(
                    self.peek_at(1),
                    Some(Token {
                        kind: TokenKind::Sym("("),
                        ..
                    })
                )
            {
                let (nm, nspan) = self.expect_ident()?;
                let func = self.parse_func_tail(
                    start,
                    tparams,
                    Vec::new(),
                    FuncName::Constructor(nm),
                    nspan,
                    None,
                    &specs,
                    true,
                )?;
                return Ok(Some(Item::Function(func)));
            }
        }

        // 3. Conversion operator inside class: `operator bool() const`
        if enclosing_class.is_some() && self.peek_kw("operator") {
            let nspan = self.cur_span();
            self.pos += 1;
            let target_ty = self.parse_type_expr()?;
            let func = self.parse_func_tail(
                start,
                tparams,
                Vec::new(),
                FuncName::Conversion(target_ty.clone()),
                nspan,
                Some(target_ty),
                &specs,
                true,
            )?;
            return Ok(Some(Item::Function(func)));
        }

        // 4. Out-of-line constructor/destructor: `Class::Class(...)` or `Class::~Class(...)`
        if enclosing_class.is_none() {
            let save = self.pos;
            if let Ok((qual, fn_name, nspan)) = self.try_parse_out_of_line_ctor_dtor() {
                let func = self
                    .parse_func_tail(start, tparams, qual, fn_name, nspan, None, &specs, false)?;
                return Ok(Some(Item::Function(func)));
            }
            self.pos = save;
        }

        // 5. Regular type + declarator (function, method, operator, or variable(s))
        let base_ty = self.parse_type_expr_base()?;
        let (decl_ty, qualifier_path, fn_name, name_span) = self.parse_declarator(base_ty)?;

        // If followed by `(` and NOT a variable direct-init (check if params or args)
        let is_func = if self.peek_sym("(") {
            match &fn_name {
                FuncName::Operator(_) | FuncName::Constructor(_) | FuncName::Destructor(_) => true,
                FuncName::Ident(_) => {
                    if !qualifier_path.is_empty() || enclosing_class.is_some() {
                        // In class body or out-of-line: `Foo::bar(...)` or `int foo(...)`
                        // Note: field direct-init `int x(1);` is invalid in C++ class body (must be `= 1` or `{1}`),
                        // so `(` in class body is ALWAYS a method!
                        true
                    } else {
                        // At namespace/global scope, distinguish `int f(int a)` vs `Box b(5);`
                        self.looks_like_param_list()
                    }
                }
                FuncName::Conversion(_) => true,
            }
        } else {
            false
        };

        if is_func {
            let func = self.parse_func_tail(
                start,
                tparams,
                qualifier_path,
                fn_name,
                name_span,
                Some(decl_ty),
                &specs,
                enclosing_class.is_some(),
            )?;
            return Ok(Some(Item::Function(func)));
        }

        // Otherwise: variable / field declaration(s)
        let first_name = match fn_name {
            FuncName::Ident(n) => n,
            _ => {
                self.err_at(name_span, "expected variable name");
                return Err(());
            }
        };
        let mut vars = Vec::new();
        let mut cur_ty = decl_ty.clone();
        let mut cur_name = first_name;
        let mut cur_nspan = name_span;
        loop {
            while self.consume_sym("[") {
                let len = if !self.peek_sym("]") {
                    Some(Box::new(self.parse_expr()?))
                } else {
                    None
                };
                let end = self.expect_sym("]")?.end;
                cur_ty = TypeExpr {
                    kind: TypeExprKind::Array {
                        elem: Box::new(cur_ty),
                        len,
                    },
                    is_const: false,
                    is_volatile: false,
                    span: start..end,
                };
            }
            let init = self.parse_var_init_opt()?;
            let vend = self.prev_span().end;
            vars.push(VarDecl {
                ty: cur_ty,
                name: cur_name,
                init,
                is_static: specs.is_static,
                is_extern: specs.is_extern,
                is_constexpr: specs.is_constexpr,
                is_mutable: specs.is_mutable,
                is_maybe_unused: specs.is_maybe_unused,
                span: start..vend,
                name_span: cur_nspan,
            });
            if !self.consume_sym(",") {
                break;
            }
            let base_no_ptr = strip_declarator_ptr_ref(&decl_ty);
            let (nty, _, nfn, nsp) = self.parse_declarator(base_no_ptr)?;
            cur_ty = nty;
            cur_name = match nfn {
                FuncName::Ident(n) => n,
                _ => {
                    self.err_at(nsp, "expected variable name");
                    return Err(());
                }
            };
            cur_nspan = nsp;
        }
        let _ = self.expect_sym(";");
        Ok(Some(Item::GlobalVar(vars)))
    }

    fn try_parse_out_of_line_ctor_dtor(
        &mut self,
    ) -> Result<(Vec<QualifiedSeg>, FuncName, Span), ()> {
        let mut segs = Vec::new();
        let _ = self.consume_sym("::");
        let (first, fsp) = self.consume_any_ident().ok_or(())?;
        let targs = if self.peek_sym("<") {
            self.parse_template_args().map_err(|_| ())?
        } else {
            Vec::new()
        };
        segs.push(QualifiedSeg {
            name: first,
            template_args: targs,
            span: fsp,
        });
        if !self.consume_sym("::") {
            return Err(());
        }
        loop {
            if self.consume_sym("~") {
                let (dname, nspan) = self.consume_any_ident().ok_or(())?;
                if self.peek_sym("(") {
                    return Ok((segs, FuncName::Destructor(dname), nspan));
                }
                return Err(());
            }
            let (seg_name, sp) = self.consume_any_ident().ok_or(())?;
            if self.peek_sym("(") && segs.last().is_some_and(|s| s.name == seg_name) {
                return Ok((segs, FuncName::Constructor(seg_name), sp));
            }
            let targs = if self.peek_sym("<") {
                self.parse_template_args().map_err(|_| ())?
            } else {
                Vec::new()
            };
            segs.push(QualifiedSeg {
                name: seg_name,
                template_args: targs,
                span: sp,
            });
            if !self.consume_sym("::") {
                return Err(());
            }
        }
    }
}

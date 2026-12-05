use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn consume_type_with_generics(&mut self) -> Go1Result<Option<GoType>> {
        if let Some(tok) = self.cursor.peek() {
            if tok.text == "*" {
                let saved = self.cursor.clone();
                self.cursor.tokens.next();
                if let Some(inner) = self.consume_type_with_generics()? {
                    let ptr = GoType::Pointer(Box::new(inner));
                    self.env.intern_ir(&ptr);
                    return Ok(Some(ptr));
                }
                self.cursor = saved;
            }
            if tok.text == "["
                && self
                    .cursor
                    .tokens
                    .as_slice()
                    .get(1)
                    .is_some_and(|t| t.text == "]")
            {
                let saved = self.cursor.clone();
                self.cursor.tokens.next();
                self.cursor.tokens.next();
                if let Some(inner) = self.consume_type_with_generics()? {
                    let sl = GoType::Slice(Box::new(inner));
                    self.env.intern_ir(&sl);
                    return Ok(Some(sl));
                }
                self.cursor = saved;
            }
            if self.templates.types.contains_key(tok.text) {
                let name = tok.text;
                let sp = tok.span.clone();
                self.cursor.tokens.next();
                return Ok(Some(self.parse_generic_type_instantiation(name, sp)?));
            }
        }
        self.cursor.consume_type(self.env)
    }

    pub(super) fn resolve_type_slice_with_generics(
        &mut self,
        toks: &'a [Token<'a>],
        file: &'a str,
    ) -> Go1Result<GoType> {
        let (is_variadic, actual_toks) = if toks.first().is_some_and(|t| t.text == "...") {
            (true, &toks[1..])
        } else {
            (false, toks)
        };
        let end = actual_toks.last().map_or(0, |t| t.span.end);
        let saved = std::mem::replace(&mut self.cursor, Cursor::new(actual_toks, file, end));
        let res = self
            .consume_type_with_generics()?
            .ok_or_else(|| self.cursor.error("expected Go type"));
        self.cursor = saved;
        let ty = res?;
        if is_variadic {
            let sl = GoType::Slice(Box::new(ty));
            self.env.intern_ir(&sl);
            Ok(sl)
        } else {
            Ok(ty)
        }
    }

    pub(super) fn parse_generic_type_instantiation(
        &mut self,
        name: &str,
        span: Range<usize>,
    ) -> Go1Result<GoType> {
        self.cursor.expect("[")?;
        let mut type_args = Vec::new();
        while !self.cursor.consume("]") {
            type_args.push(
                self.consume_type_with_generics()?
                    .ok_or_else(|| self.cursor.error("expected Go type argument"))?,
            );
            if self.cursor.consume("]") {
                break;
            }
            self.cursor.expect(",")?;
        }
        self.instantiate_generic_type(name, &type_args, span)
    }

    fn instantiate_generic_type(
        &mut self,
        name: &str,
        type_args: &[GoType],
        span: Range<usize>,
    ) -> Go1Result<GoType> {
        let tpl = &self.templates.types[name];
        if type_args.len() != tpl.type_params.len() {
            return Err(go1_error(
                self.cursor.file,
                span,
                "E-TYPE-GENERIC-ARITY",
                "type_check",
                format!(
                    "generic type {name} expects {} type arguments, found {}",
                    tpl.type_params.len(),
                    type_args.len()
                ),
            ));
        }
        let mangled = format!(
            "{name}${}",
            type_args
                .iter()
                .map(|t| self.env.display_name(t))
                .collect::<Vec<_>>()
                .join("$")
        );
        if let Some(existing) = self.env.instantiated_types.get(&mangled).cloned() {
            return Ok(existing);
        }
        // Temporarily bind type parameter names into `env.by_name` BEFORE checking self-referential constraints
        let mut saved: Vec<(String, Option<GoType>)> = Vec::new();
        for (param, arg) in tpl.type_params.iter().zip(type_args) {
            let prev = self.env.by_name.insert(param.name.clone(), arg.clone());
            saved.push((param.name.clone(), prev));
        }
        let mut constraint_err = None;
        for (arg, param) in type_args.iter().zip(&tpl.type_params) {
            if let Err(e) = self.env.check_generic_constraint_with_templates(
                arg,
                &param.constraint,
                Some(self.templates),
                self.cursor.file,
                span.clone(),
            ) {
                constraint_err = Some(e);
                break;
            }
        }
        if let Some(err) = constraint_err {
            for (pname, prev) in saved {
                if let Some(p) = prev {
                    self.env.by_name.insert(pname, p);
                } else {
                    self.env.by_name.remove(&pname);
                }
            }
            return Err(err);
        }
        let concrete_res = instantiate_generic_type_struct_with_templates(
            &mangled,
            tpl,
            self.env,
            Some(self.templates),
        );
        for (pname, prev) in saved {
            if let Some(p) = prev {
                self.env.by_name.insert(pname, p);
            } else {
                self.env.by_name.remove(&pname);
            }
        }
        let concrete_ty = concrete_res?;
        self.env
            .instantiated_types
            .insert(mangled.clone(), concrete_ty.clone());

        // Two-pass instantiation of all generic methods attached to this generic type
        if let Some(methods) = self.templates.methods.get(name) {
            let mut prepared = Vec::with_capacity(methods.len());
            for mtpl in methods {
                let mut msaved: Vec<(String, Option<GoType>)> = Vec::new();
                for (pname, arg) in mtpl.recv_type_params.iter().zip(type_args) {
                    let prev = self.env.by_name.insert(pname.clone(), arg.clone());
                    msaved.push((pname.clone(), prev));
                }
                let recv_ty = if mtpl.recv_is_ptr {
                    GoType::Pointer(Box::new(concrete_ty.clone()))
                } else {
                    concrete_ty.clone()
                };
                self.env.intern_ir(&recv_ty);
                let mut explicit_params = Vec::new();
                let recv_tok = mtpl.recv_param_name.unwrap_or(mtpl.method_name);
                let mut full_param_toks = vec![(recv_tok, recv_ty.clone())];
                for (ptok, pty_toks) in &mtpl.param_specs {
                    let pty = self.resolve_type_slice_with_generics(pty_toks, mtpl.file)?;
                    explicit_params.push(pty.clone());
                    full_param_toks.push((*ptok, pty));
                }
                let mut res_tys = Vec::new();
                let mut res_names = Vec::new();
                for (rname, rtoks) in &mtpl.result_specs {
                    res_names.push(*rname);
                    res_tys.push(self.resolve_type_slice_with_generics(rtoks, mtpl.file)?);
                }
                let canon_name = if mtpl.recv_is_ptr {
                    format!("(*{mangled}).{}", mtpl.method_name.text)
                } else {
                    format!("{mangled}.{}", mtpl.method_name.text)
                };
                let fn_idx = if self.emit_ir {
                    self.env.reserve_extra_fn()
                } else {
                    0
                };
                self.env.methods.insert(
                    (mangled.clone(), mtpl.method_name.text.to_owned()),
                    MethodSigInfo {
                        canonical_name: canon_name.clone(),
                        is_ptr_recv: mtpl.recv_is_ptr,
                        recv_ty: recv_ty.clone(),
                        params: explicit_params,
                        results: res_tys.clone(),
                        fn_index: fn_idx,
                        variadic: mtpl.variadic,
                    },
                );
                for (pname, prev) in msaved {
                    if let Some(p) = prev {
                        self.env.by_name.insert(pname, p);
                    } else {
                        self.env.by_name.remove(&pname);
                    }
                }
                prepared.push((
                    mtpl,
                    canon_name,
                    fn_idx,
                    full_param_toks,
                    res_tys,
                    res_names,
                ));
            }
            for (mtpl, canon_name, fn_idx, full_param_toks, res_tys, res_names) in prepared {
                let mut msaved: Vec<(String, Option<GoType>)> = Vec::new();
                for (pname, arg) in mtpl.recv_type_params.iter().zip(type_args) {
                    let prev = self.env.by_name.insert(pname.clone(), arg.clone());
                    msaved.push((pname.clone(), prev));
                }
                let ir_opt = self.lower_instantiated_body(
                    mtpl.file,
                    &canon_name,
                    &full_param_toks,
                    &res_tys,
                    &res_names,
                    mtpl.body,
                )?;
                if let Some(ir) = ir_opt {
                    self.env.set_extra_fn(fn_idx, ir);
                }
                for (pname, prev) in msaved {
                    if let Some(p) = prev {
                        self.env.by_name.insert(pname, p);
                    } else {
                        self.env.by_name.remove(&pname);
                    }
                }
            }
        }
        Ok(concrete_ty)
    }
}

use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn parse_generic_call(&mut self, name_tok: &Token<'a>) -> Go1Result<Expr> {
        let tpl = &self.templates.funcs[name_tok.text];
        let explicit_type_args = if self.cursor.consume("[") {
            let mut list = Vec::new();
            while !self.cursor.consume("]") {
                list.push(
                    self.consume_type_with_generics()?
                        .ok_or_else(|| self.cursor.error("expected type argument"))?,
                );
                if self.cursor.consume("]") {
                    break;
                }
                self.cursor.expect(",")?;
            }
            Some(list)
        } else {
            None
        };
        self.cursor.expect("(")?;
        let mut raw_args = Vec::new();
        let mut spread_last = false;
        let closing = loop {
            if let Some(t) = self.cursor.peek().filter(|t| t.text == ")") {
                self.cursor.tokens.next();
                break t;
            }
            raw_args.push(self.parse_expr(1)?);
            if self.cursor.consume("...") {
                spread_last = true;
            }
            if self.cursor.peek().is_none_or(|t| t.text != ")") {
                self.cursor.expect(",")?;
            }
        };
        let call_span = name_tok.span.start..closing.span.end;
        let fixed_count = if tpl.variadic && !tpl.param_specs.is_empty() {
            tpl.param_specs.len() - 1
        } else {
            tpl.param_specs.len()
        };
        if tpl.variadic {
            if (spread_last && raw_args.len() != tpl.param_specs.len())
                || (!spread_last && raw_args.len() < fixed_count)
            {
                return Err(go1_error(
                    self.cursor.file,
                    call_span,
                    "E-GO1-CALL-ARITY",
                    "type_check",
                    format!(
                        "generic function {:?} expects at least {fixed_count} arguments, found {}",
                        name_tok.text,
                        raw_args.len()
                    ),
                ));
            }
        } else if raw_args.len() != tpl.param_specs.len() {
            return Err(go1_error(
                self.cursor.file,
                call_span,
                "E-GO1-CALL-ARITY",
                "type_check",
                format!(
                    "generic function {:?} expects {} arguments, found {}",
                    name_tok.text,
                    tpl.param_specs.len(),
                    raw_args.len()
                ),
            ));
        }

        let type_args: Vec<GoType> = if let Some(explicit) = explicit_type_args {
            if explicit.len() != tpl.type_params.len() {
                return Err(go1_error(
                    self.cursor.file,
                    call_span,
                    "E-TYPE-GENERIC-ARITY",
                    "type_check",
                    format!(
                        "generic function {:?} expects {} type arguments, found {}",
                        name_tok.text,
                        tpl.type_params.len(),
                        explicit.len()
                    ),
                ));
            }
            explicit
        } else {
            let tp_names: BTreeSet<&str> =
                tpl.type_params.iter().map(|p| p.name.as_str()).collect();
            let mut inferred: BTreeMap<String, GoType> = BTreeMap::new();
            for (idx, arg) in raw_args.iter().enumerate() {
                let pspec_idx = if tpl.variadic && idx >= fixed_count {
                    fixed_count
                } else {
                    idx
                };
                if let Some((_, pty_toks)) = tpl.param_specs.get(pspec_idx) {
                    let arg_ty = arg.concrete_ty();
                    unify_type_pattern(pty_toks, &arg_ty, &tp_names, &mut inferred);
                }
            }
            let mut out = Vec::with_capacity(tpl.type_params.len());
            for tp in &tpl.type_params {
                let Some(ty) = inferred.get(&tp.name).cloned() else {
                    return Err(go1_error(
                        self.cursor.file,
                        call_span,
                        "E-TYPE-GENERIC-INFER",
                        "type_check",
                        format!(
                            "cannot infer type argument {} for generic function {:?}",
                            tp.name, name_tok.text
                        ),
                    ));
                };
                out.push(ty);
            }
            out
        };

        let (fn_idx, param_tys, result_tys) =
            self.instantiate_generic_func_by_args(name_tok.text, &type_args, call_span.clone())?;

        // Pack variadic trailing arguments into slice literal if needed
        let args = if tpl.variadic && !spread_last && !param_tys.is_empty() {
            let var_slice_ty = param_tys[fixed_count].clone();
            let GoType::Slice(var_elem_ty) = self.env.underlying(&var_slice_ty).clone() else {
                unreachable!()
            };
            let mut packed = Vec::with_capacity(param_tys.len());
            let mut rest = Vec::new();
            for (idx, arg) in raw_args.into_iter().enumerate() {
                if idx < fixed_count {
                    self.check_assignable(&arg, &param_tys[idx], None, "E-TYPE-ARGUMENT")?;
                    packed.push(arg);
                } else {
                    self.check_assignable(&arg, &var_elem_ty, None, "E-TYPE-ARGUMENT")?;
                    rest.push(arg);
                }
            }
            packed.push(Expr {
                span: call_span.clone(),
                ty: Some(var_slice_ty.clone()),
                multi: Vec::new(),
                kind: ExprKind::SliceLit {
                    slice_ty: var_slice_ty,
                    elems: rest,
                },
            });
            packed
        } else {
            for (arg, pty) in raw_args.iter().zip(&param_tys) {
                self.check_assignable(arg, pty, None, "E-TYPE-ARGUMENT")?;
            }
            raw_args
        };
        let (ty, multi) = match result_tys.as_slice() {
            [] => (Some(GoType::Unit), Vec::new()),
            [single] => (Some(single.clone()), Vec::new()),
            many => (None, many.to_vec()),
        };
        Ok(Expr {
            span: call_span,
            ty,
            multi,
            kind: ExprKind::CallDirectTyped {
                function: fn_idx,
                param_tys,
                args,
            },
        })
    }

    pub(super) fn instantiate_generic_func_by_args(
        &mut self,
        name: &str,
        type_args: &[GoType],
        call_span: Range<usize>,
    ) -> Go1Result<(usize, Vec<GoType>, Vec<GoType>)> {
        let tpl = &self.templates.funcs[name];
        // Bind type parameters into `env.by_name` BEFORE checking constraints so Go 1.26 self-referential constraints like `Adder[A]` resolve!
        let mut saved: Vec<(String, Option<GoType>)> = Vec::new();
        for (tp, arg_ty) in tpl.type_params.iter().zip(type_args) {
            let prev = self.env.by_name.insert(tp.name.clone(), arg_ty.clone());
            saved.push((tp.name.clone(), prev));
        }
        let mut check_err = None;
        for (arg_ty, tp) in type_args.iter().zip(&tpl.type_params) {
            if let Err(e) = self.env.check_generic_constraint_with_templates(
                arg_ty,
                &tp.constraint,
                Some(self.templates),
                self.cursor.file,
                call_span.clone(),
            ) {
                check_err = Some(e);
                break;
            }
        }
        if let Some(err) = check_err {
            for (pname, prev) in saved {
                if let Some(p) = prev {
                    self.env.by_name.insert(pname, p);
                } else {
                    self.env.by_name.remove(&pname);
                }
            }
            return Err(err);
        }

        let mangled = format!(
            "{name}${}",
            type_args
                .iter()
                .map(|t| self.env.display_name(t))
                .collect::<Vec<_>>()
                .join("$")
        );
        if let Some(existing) = self.env.instantiated_funcs.get(&mangled).cloned() {
            for (pname, prev) in saved {
                if let Some(p) = prev {
                    self.env.by_name.insert(pname, p);
                } else {
                    self.env.by_name.remove(&pname);
                }
            }
            return Ok(existing);
        }

        let mut param_tys = Vec::with_capacity(tpl.param_specs.len());
        let mut param_toks = Vec::with_capacity(tpl.param_specs.len());
        for (ptok, pty_toks) in &tpl.param_specs {
            let pty = self.resolve_type_slice_with_generics(pty_toks, tpl.file)?;
            param_tys.push(pty.clone());
            param_toks.push((*ptok, pty));
        }
        let mut result_tys = Vec::with_capacity(tpl.result_specs.len());
        let mut result_names = Vec::with_capacity(tpl.result_specs.len());
        for (rname, rtoks) in &tpl.result_specs {
            result_names.push(*rname);
            result_tys.push(self.resolve_type_slice_with_generics(rtoks, tpl.file)?);
        }
        let fn_idx = if self.emit_ir {
            self.env.reserve_extra_fn()
        } else {
            0
        };
        self.env.instantiated_funcs.insert(
            mangled.clone(),
            (fn_idx, param_tys.clone(), result_tys.clone()),
        );
        let ir_opt = self.lower_instantiated_body(
            tpl.file,
            &mangled,
            &param_toks,
            &result_tys,
            &result_names,
            tpl.body,
        )?;
        if let Some(ir) = ir_opt {
            self.env.set_extra_fn(fn_idx, ir);
        }
        for (pname, prev) in saved {
            if let Some(p) = prev {
                self.env.by_name.insert(pname, p);
            } else {
                self.env.by_name.remove(&pname);
            }
        }
        Ok((fn_idx, param_tys, result_tys))
    }
}

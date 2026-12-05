use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Go 1.27: Generic method call `recv.Method[T](args)` or `recv.Method(args)`.
    pub(super) fn parse_generic_method_call(
        &mut self,
        recv_expr: Expr,
        base_ty: &GoType,
        gkey: &(String, String),
        method_tok: &Token<'a>,
    ) -> Go1Result<Expr> {
        let mtpl = &self.templates.generic_methods[gkey];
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
        let call_span = recv_expr.span.start..closing.span.end;
        let fixed_count = if mtpl.variadic && !mtpl.param_specs.is_empty() {
            mtpl.param_specs.len() - 1
        } else {
            mtpl.param_specs.len()
        };
        let type_args: Vec<GoType> = if let Some(explicit) = explicit_type_args {
            if explicit.len() != mtpl.method_type_params.len() {
                return Err(go1_error(
                    self.cursor.file,
                    call_span,
                    "E-TYPE-GENERIC-ARITY",
                    "type_check",
                    format!(
                        "generic method {:?} expects {} type arguments, found {}",
                        method_tok.text,
                        mtpl.method_type_params.len(),
                        explicit.len()
                    ),
                ));
            }
            explicit
        } else {
            let tp_names: BTreeSet<&str> = mtpl
                .method_type_params
                .iter()
                .map(|p| p.name.as_str())
                .collect();
            let mut inferred: BTreeMap<String, GoType> = BTreeMap::new();
            for (idx, arg) in raw_args.iter().enumerate() {
                let pspec_idx = if mtpl.variadic && idx >= fixed_count {
                    fixed_count
                } else {
                    idx
                };
                if let Some((_, pty_toks)) = mtpl.param_specs.get(pspec_idx) {
                    let arg_ty = arg.concrete_ty();
                    unify_type_pattern(pty_toks, &arg_ty, &tp_names, &mut inferred);
                }
            }
            let mut out = Vec::with_capacity(mtpl.method_type_params.len());
            for tp in &mtpl.method_type_params {
                let Some(ty) = inferred.get(&tp.name).cloned() else {
                    return Err(go1_error(
                        self.cursor.file,
                        call_span,
                        "E-TYPE-GENERIC-INFER",
                        "type_check",
                        format!(
                            "cannot infer type argument {} for generic method {:?}",
                            tp.name, method_tok.text
                        ),
                    ));
                };
                out.push(ty);
            }
            out
        };

        let mut saved: Vec<(String, Option<GoType>)> = Vec::new();
        for (tp, arg_ty) in mtpl.method_type_params.iter().zip(&type_args) {
            let prev = self.env.by_name.insert(tp.name.clone(), arg_ty.clone());
            saved.push((tp.name.clone(), prev));
        }
        for (arg_ty, tp) in type_args.iter().zip(&mtpl.method_type_params) {
            if let Err(err) = self.env.check_generic_constraint_with_templates(
                arg_ty,
                &tp.constraint,
                Some(self.templates),
                self.cursor.file,
                call_span.clone(),
            ) {
                for (pname, prev) in saved {
                    if let Some(p) = prev {
                        self.env.by_name.insert(pname, p);
                    } else {
                        self.env.by_name.remove(&pname);
                    }
                }
                return Err(err);
            }
        }

        let mangled = format!(
            "{}.{}${}",
            gkey.0,
            gkey.1,
            type_args
                .iter()
                .map(|t| self.env.display_name(t))
                .collect::<Vec<_>>()
                .join("$")
        );
        let base_inner = match base_ty {
            GoType::Pointer(inner) => (**inner).clone(),
            other => other.clone(),
        };
        let recv_ty = if mtpl.recv_is_ptr {
            GoType::Pointer(Box::new(base_inner))
        } else {
            base_inner
        };
        self.env.intern_ir(&recv_ty);

        let (fn_idx, explicit_params, result_tys) =
            if let Some(existing) = self.env.instantiated_funcs.get(&mangled).cloned() {
                existing
            } else {
                let mut explicit_params = Vec::with_capacity(mtpl.param_specs.len());
                let recv_tok = mtpl.recv_param_name.unwrap_or(mtpl.method_name);
                let mut full_param_toks = vec![(recv_tok, recv_ty.clone())];
                for (ptok, pty_toks) in &mtpl.param_specs {
                    let pty = self.resolve_type_slice_with_generics(pty_toks, mtpl.file)?;
                    explicit_params.push(pty.clone());
                    full_param_toks.push((*ptok, pty));
                }
                let mut result_tys = Vec::with_capacity(mtpl.result_specs.len());
                let mut result_names = Vec::with_capacity(mtpl.result_specs.len());
                for (rname, rtoks) in &mtpl.result_specs {
                    result_names.push(*rname);
                    result_tys.push(self.resolve_type_slice_with_generics(rtoks, mtpl.file)?);
                }
                let fn_idx = if self.emit_ir {
                    self.env.reserve_extra_fn()
                } else {
                    0
                };
                self.env.instantiated_funcs.insert(
                    mangled.clone(),
                    (fn_idx, explicit_params.clone(), result_tys.clone()),
                );
                let ir_opt = self.lower_instantiated_body(
                    mtpl.file,
                    &mangled,
                    &full_param_toks,
                    &result_tys,
                    &result_names,
                    mtpl.body,
                )?;
                if let Some(ir) = ir_opt {
                    self.env.set_extra_fn(fn_idx, ir);
                }
                (fn_idx, explicit_params, result_tys)
            };
        for (pname, prev) in saved {
            if let Some(p) = prev {
                self.env.by_name.insert(pname, p);
            } else {
                self.env.by_name.remove(&pname);
            }
        }

        let args = if mtpl.variadic && !spread_last && !explicit_params.is_empty() {
            let var_slice_ty = explicit_params[fixed_count].clone();
            let GoType::Slice(var_elem_ty) = self.env.underlying(&var_slice_ty).clone() else {
                unreachable!()
            };
            let mut packed = Vec::with_capacity(explicit_params.len());
            let mut rest = Vec::new();
            for (idx, arg) in raw_args.into_iter().enumerate() {
                if idx < fixed_count {
                    self.check_assignable(&arg, &explicit_params[idx], None, "E-TYPE-ARGUMENT")?;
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
            for (arg, pty) in raw_args.iter().zip(&explicit_params) {
                self.check_assignable(arg, pty, None, "E-TYPE-ARGUMENT")?;
            }
            raw_args
        };
        let base_is_ptr = matches!(base_ty, GoType::Pointer(_));
        let auto_addr = mtpl.recv_is_ptr && !base_is_ptr;
        let auto_deref = !mtpl.recv_is_ptr && base_is_ptr;
        let (ty, multi) = match result_tys.as_slice() {
            [] => (Some(GoType::Unit), Vec::new()),
            [single] => (Some(single.clone()), Vec::new()),
            many => (None, many.to_vec()),
        };
        Ok(Expr {
            span: call_span,
            ty,
            multi,
            kind: ExprKind::CallMethod {
                receiver: Box::new(recv_expr),
                auto_addr,
                auto_deref,
                embed_path: Vec::new(),
                function: fn_idx,
                param_tys: explicit_params,
                args,
            },
        })
    }
}

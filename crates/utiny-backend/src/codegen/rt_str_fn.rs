use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    pub(super) fn rt_str_fn(&mut self, name: &'static str, ret: &str, params: &[&str]) {
        self.em.rt(name);
        self.em
            .decl(format!("declare {} @{}({})", ret, name, params.join(", ")));
    }

    // ------------------------------------------------------------- calls

    pub(super) fn emit_call_direct(&mut self, idx: usize) -> DiagnosticResult<()> {
        let callee = &self.ir.functions[idx];
        let results = callee.results.clone();
        let mut args = Vec::with_capacity(callee.params.len());
        for _ in &callee.params {
            args.push(self.pop()?);
        }
        args.reverse();
        let ret = self.ctx.ret_ty(&results)?;
        let ret_decl = abi_cc::ret_decl(self.em.table, &results, &ret);
        let name = self.fn_ref_name(idx);
        let arg_text = args
            .iter()
            .map(|(t, v)| {
                let lt = self.ctx.ty(*t);
                lt.map(|lt| format!("{} {v}", abi_cc::typed(self.em.table, *t, &lt)))
            })
            .collect::<DiagnosticResult<Vec<_>>>()?
            .join(", ");
        self.push_call_result(&ret, &results, |rcvr| {
            if results.is_empty() {
                format!("call void {name}({arg_text})")
            } else {
                let r = rcvr;
                format!("{r} = call {ret_decl} {name}({arg_text})")
            }
        })
    }

    pub(super) fn push_call_result(
        &mut self,
        ret: &str,
        results: &[TypeId],
        emit: impl FnOnce(String) -> String,
    ) -> DiagnosticResult<()> {
        if results.is_empty() {
            self.line(emit(String::new()));
            return Ok(());
        }
        let r = self.v();
        self.line(emit(r.clone()));
        if results.len() == 1 {
            self.push(results[0], r);
        } else {
            for (i, &rt) in results.iter().enumerate() {
                let _lt = self.ctx.ty(rt)?;
                let e = self.v();
                self.line(format!("{e} = extractvalue {ret} {r}, {i}"));
                self.push(rt, e);
            }
        }
        Ok(())
    }

    pub(super) fn emit_call_indirect(
        &mut self,
        func_ty: TypeId,
        _source: &utiny_base::diagnostic::SourceSpan,
    ) -> DiagnosticResult<()> {
        let (params, results, is_closure) =
            match self.em.table.get(self.em.table.unwrap_named(func_ty)) {
                Some(TypeKind::Func {
                    params,
                    results,
                    is_closure,
                }) => (params.clone(), results.clone(), *is_closure),
                _ => unreachable!(),
            };
        let mut args = Vec::with_capacity(params.len());
        for _ in &params {
            args.push(self.pop()?);
        }
        args.reverse();
        let (_, fval) = self.pop()?;
        let ret = self.ctx.ret_ty(&results)?;
        let ret_decl = abi_cc::ret_decl(self.em.table, &results, &ret);
        if is_closure {
            let fnp = self.v();
            self.line(format!("{fnp} = extractvalue {{ptr, ptr}} {fval}, 0"));
            let env = self.v();
            self.line(format!("{env} = extractvalue {{ptr, ptr}} {fval}, 1"));
            if self.em.opts.safety_checks {
                let ok = self.v();
                self.line(format!("{ok} = icmp ne ptr {fnp}, null"));
                self.guard(ok, "utiny_rt_trap_null_call");
            }
            let mut sig_params = vec!["ptr".to_owned()];
            let mut arg_text = vec![format!("ptr {env}")];
            for (t, v) in &args {
                let lt = self.ctx.ty(*t)?;
                let typed = abi_cc::typed(self.em.table, *t, &lt);
                sig_params.push(typed.clone());
                arg_text.push(format!("{typed} {v}"));
            }
            let fnty = format!("{ret} ({})", sig_params.join(", "));
            self.push_call_result(&ret, &results, |rcvr| {
                if results.is_empty() {
                    format!("call void {fnp}({})", arg_text.join(", "))
                } else {
                    format!("{rcvr} = call {ret_decl} {fnp}({})", arg_text.join(", "))
                }
            })?;
            let _ = fnty;
        } else {
            if self.em.opts.safety_checks {
                let fptr = if fval == "0" { "null" } else { &fval };
                let ok = self.v();
                self.line(format!("{ok} = icmp ne ptr {fptr}, null"));
                self.guard(ok, "utiny_rt_trap_null_call");
            }
            let mut arg_text = Vec::with_capacity(args.len());
            for (t, v) in &args {
                let lt = self.ctx.ty(*t)?;
                arg_text.push(format!("{} {v}", abi_cc::typed(self.em.table, *t, &lt)));
            }
            self.push_call_result(&ret, &results, |rcvr| {
                if results.is_empty() {
                    format!("call void {fval}({})", arg_text.join(", "))
                } else {
                    format!("{rcvr} = call {ret_decl} {fval}({})", arg_text.join(", "))
                }
            })?;
        }
        Ok(())
    }
}

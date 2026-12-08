use super::*;

impl<'a, 'b> FnLowerer<'a, 'b> {
    pub(super) fn check_call_args(
        &mut self,
        callee_label: &str,
        expected_params: &[MiniType],
        local_finfo: Option<&LocalFnInfo>,
        args: &[Expr],
        call_span: &Range<usize>,
    ) {
        if args.len() != expected_params.len() {
            let mut diag = Diagnostic::user_source_with_span(
                "E-MINILANG-TYPE-ARG",
                "type_check",
                format!(
                    "function `{callee_label}` expects {} argument(s), found {}",
                    expected_params.len(),
                    args.len()
                ),
                self.span(call_span),
                format!(
                    "pass exactly {} argument(s) to `{callee_label}`",
                    expected_params.len()
                ),
            );
            diag.expected = Some(Box::new(json!(expected_params.len())));
            diag.actual = Some(Box::new(json!(args.len())));
            diag.anchor = Some(format!("fn:{}/call:{callee_label}/arity", self.fn_name));
            diag.constraint_id = Some("minilang.type.arg".to_owned());
            if let Some(lf) = local_finfo {
                diag.related.push(
                    RelatedSpan::new(
                        lf.file.clone(),
                        lf.name_span.start,
                        lf.name_span.end,
                        format!("function `{}` defined here", lf.name),
                    )
                    .with_kind("declaration"),
                );
            }
            self.env.push_diag(*diag);
            self.emit_ir = false;
        }

        for (idx, arg) in args.iter().enumerate() {
            let exp_ty = expected_params.get(idx).copied();
            let hint = exp_ty.filter(|&t| t != MiniType::Error);
            let res = self.lower_expr(arg, hint);
            let Some(exp) = exp_ty else {
                continue;
            };
            if exp == MiniType::Error {
                continue;
            }
            if res.ty == MiniType::Error {
                let _ = self.record_cascade_once(&res);
                self.emit_ir = false;
                continue;
            }
            if res.ty != exp {
                let exp_s = self.env.type_name(exp);
                let act_s = self.env.type_name(res.ty);
                let mut diag = Diagnostic::user_source_with_span(
                    "E-MINILANG-TYPE-ARG",
                    "type_check",
                    format!(
                        "argument {} to `{callee_label}` has type `{act_s}`, expected `{exp_s}`",
                        idx + 1
                    ),
                    self.span(&arg.span),
                    format!("pass a value of type `{exp_s}`"),
                );
                diag.expected = Some(Box::new(json!(exp_s)));
                diag.actual = Some(Box::new(json!(act_s)));
                diag.anchor = Some(format!("fn:{}/call:{callee_label}/arg:{idx}", self.fn_name));
                diag.constraint_id = Some("minilang.type.arg".to_owned());
                if let Some(lf) = local_finfo {
                    if let (Some(pspan), Some(pname)) =
                        (lf.param_spans.get(idx), lf.param_names.get(idx))
                    {
                        diag.related.push(
                            RelatedSpan::new(
                                lf.file.clone(),
                                pspan.start,
                                pspan.end,
                                format!("parameter `{pname}` declared here with type `{exp_s}`"),
                            )
                            .with_kind("declaration"),
                        );
                    }
                }
                self.env.push_diag(*diag);
                self.emit_ir = false;
            }
        }
    }
}

pub(super) fn is_int_literal(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::IntLit(_) => true,
        ExprKind::Unary {
            op: UnaryOp::Neg,
            expr: inner,
        } => matches!(inner.kind, ExprKind::IntLit(_)),
        _ => false,
    }
}

pub(super) fn check_and_lower_fn(
    env: &mut ModuleEnv<'_>,
    fn_idx: usize,
    file: &str,
    fd: &FnDecl,
) -> Option<FunctionIrV2> {
    let finfo = env.local_fns[fn_idx].clone();
    let ir_params: Option<Vec<TypeId>> = finfo.params.iter().map(|&t| env.ir_type(t)).collect();
    let ir_ret = env.ir_type(finfo.ret_ty);
    let sig_ok = ir_params.is_some() && ir_ret.is_some();

    let mut param_scope = BTreeMap::new();
    for (slot, ((pname, pspan), &pty)) in finfo
        .param_names
        .iter()
        .zip(&finfo.param_spans)
        .zip(&finfo.params)
        .enumerate()
    {
        if env.collect_facts && pty != MiniType::Error {
            let ty_str = env.type_name(pty);
            env.facts
                .declare(pname, file, pspan, EntityKind::ParameterV2(ty_str));
        }
        param_scope.insert(
            pname.clone(),
            LocalVar {
                slot,
                ty: pty,
                decl_file: file.to_owned(),
                decl_span: pspan.clone(),
                poison_root: None,
                is_param: true,
                read_count: 0,
                write_count: 0,
                last_write_span: None,
            },
        );
    }

    let mut lowerer = FnLowerer {
        env,
        file,
        fn_name: finfo.name.clone(),
        caller_canonical: finfo.canonical_name.clone(),
        ret_ty: finfo.ret_ty,
        scopes: ScopeStack::from_scope(param_scope),
        next_slot: finfo.params.len(),
        blocks: vec![BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Return { count: 0 },
        }],
        cur: 0,
        terminated: false,
        emit_ir: sig_ok,
        call_counter: 0,
        op_counter: 0,
        ret_counter: 0,
    };

    let definitely_returns = lowerer.lower_block(&fd.body);
    if let Some(root_scope) = lowerer.scopes.root().cloned() {
        lowerer.check_unused_scope(&root_scope);
    }
    if !definitely_returns {
        let close_end = fd.body.span.end;
        let close_start = close_end.saturating_sub(1);
        let ret_name = lowerer.env.type_name(finfo.ret_ty);
        let mut diag = Diagnostic::user_source_with_span(
            "E-CHECK-MISSING-RETURN",
            "type_check",
            format!(
                "not all control paths in function `{}` return a value of type `{ret_name}`",
                finfo.name
            ),
            SourceSpan {
                file: file.to_owned(),
                start: close_start,
                end: close_end,
            },
            format!("add a `return` statement returning `{ret_name}` on all paths"),
        );
        diag.anchor = Some(format!("fn:{}/return", finfo.name));
        diag.constraint_id = Some("return.paths".to_owned());
        diag.related.push(
            RelatedSpan::new(
                file,
                fd.name_span.start,
                fd.name_span.end,
                format!("expected `{ret_name}` return value on all paths"),
            )
            .with_kind("declaration"),
        );
        lowerer.env.push_diag(*diag);
        lowerer.emit_ir = false;
    }

    if !lowerer.emit_ir || !lowerer.terminated {
        return None;
    }

    Some(FunctionIrV2 {
        name: finfo.canonical_name,
        params: ir_params?,
        results: vec![ir_ret?],
        entry: 0,
        blocks: lowerer.blocks,
    })
}

pub(super) fn stmt_span(stmt: &Stmt) -> Range<usize> {
    match stmt {
        Stmt::Let { name_span, .. } => name_span.clone(),
        Stmt::Assign { target_span, .. } => target_span.clone(),
        Stmt::If { span, .. } => span.clone(),
        Stmt::While { cond, .. } => cond.span.clone(),
        Stmt::Return { value } => value.span.clone(),
        Stmt::Expr { expr } => expr.span.clone(),
    }
}

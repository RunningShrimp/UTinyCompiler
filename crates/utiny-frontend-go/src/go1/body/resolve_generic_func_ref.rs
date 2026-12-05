use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Go 1.27: Generalized function type inference when assigning/converting/sending a generic function to a concrete `func` type.
    pub(super) fn resolve_generic_func_ref(
        &mut self,
        expr: Expr,
        expected: &GoType,
    ) -> Go1Result<Expr> {
        let ExprKind::GenericFuncRef(ref name) = expr.kind else {
            return Ok(expr);
        };
        let GoType::Func { params, results } = self.env.underlying(expected).clone() else {
            return Err(go1_error(
                self.cursor.file,
                expr.span,
                "E-TYPE-GENERIC-INFER",
                "type_check",
                format!(
                    "cannot instantiate generic function {name:?} for non-function target type {}",
                    self.env.display_name(expected)
                ),
            ));
        };
        let tpl = &self.templates.funcs[name.as_str()];
        let tp_names: BTreeSet<&str> = tpl.type_params.iter().map(|p| p.name.as_str()).collect();
        let mut inferred: BTreeMap<String, GoType> = BTreeMap::new();
        for ((_, pty_toks), exp_pty) in tpl.param_specs.iter().zip(&params) {
            unify_type_pattern(pty_toks, exp_pty, &tp_names, &mut inferred);
        }
        for ((_, rty_toks), exp_rty) in tpl.result_specs.iter().zip(&results) {
            unify_type_pattern(rty_toks, exp_rty, &tp_names, &mut inferred);
        }
        let mut type_args = Vec::with_capacity(tpl.type_params.len());
        for tp in &tpl.type_params {
            let Some(ty) = inferred.get(&tp.name).cloned() else {
                return Err(go1_error(
                    self.cursor.file,
                    expr.span,
                    "E-TYPE-GENERIC-INFER",
                    "type_check",
                    format!(
                        "cannot infer type argument {} for generic function {name:?} from target type {}",
                        tp.name,
                        self.env.display_name(expected)
                    ),
                ));
            };
            type_args.push(ty);
        }
        let (fn_idx, inst_params, inst_results) =
            self.instantiate_generic_func_by_args(name, &type_args, expr.span.clone())?;
        let func_ty = GoType::Func {
            params: inst_params,
            results: inst_results,
        };
        self.env.intern_ir(&func_ty);
        Ok(Expr {
            span: expr.span,
            ty: Some(func_ty.clone()),
            multi: Vec::new(),
            kind: ExprKind::FuncValue {
                func_ty,
                function: fn_idx,
            },
        })
    }
}

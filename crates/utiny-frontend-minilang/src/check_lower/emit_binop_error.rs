use super::*;

impl<'a, 'b> FnLowerer<'a, 'b> {
    pub(super) fn emit_binop_error(
        &mut self,
        op: BinaryOp,
        lhs: MiniType,
        rhs: MiniType,
        span: &Range<usize>,
    ) -> String {
        self.op_counter += 1;
        let ls = self.env.type_name(lhs);
        let rs = self.env.type_name(rhs);
        let op_str = match op {
            BinaryOp::Add => "+",
            BinaryOp::Sub => "-",
            BinaryOp::Mul => "*",
            BinaryOp::Div => "/",
            BinaryOp::Rem => "%",
            BinaryOp::Eq => "==",
            BinaryOp::Ne => "!=",
            BinaryOp::Lt => "<",
            BinaryOp::Le => "<=",
            BinaryOp::Gt => ">",
            BinaryOp::Ge => ">=",
            BinaryOp::And => "&&",
            BinaryOp::Or => "||",
        };
        let mut diag = Diagnostic::user_source_with_span(
            "E-MINILANG-TYPE-OP",
            "type_check",
            format!("invalid operand types `{ls}` and `{rs}` for operator `{op_str}`"),
            self.span(span),
            "ensure both operands have compatible types (use explicit numeric conversions where needed)",
        );
        diag.expected = Some(Box::new(json!(ls)));
        diag.actual = Some(Box::new(json!(rs)));
        diag.anchor = Some(format!(
            "fn:{}/op:{op_str}:{}",
            self.fn_name, self.op_counter
        ));
        self.env.push_diag(*diag)
    }

    pub(super) fn emit_field_type_mismatch(
        &mut self,
        struct_name: &str,
        expected: MiniType,
        actual_res: &ExprResult,
        span: &Range<usize>,
    ) {
        let exp_s = self.env.type_name(expected);
        let act_s = self.env.type_name(actual_res.ty);
        let mut diag = Diagnostic::user_source_with_span(
            "E-MINILANG-TYPE-FIELD",
            "type_check",
            format!(
                "struct `{struct_name}` field type mismatch: expected `{exp_s}`, found `{act_s}`"
            ),
            self.span(span),
            format!("provide a field value of type `{exp_s}`"),
        );
        diag.expected = Some(Box::new(json!(exp_s)));
        diag.actual = Some(Box::new(json!(act_s)));
        diag.anchor = Some(format!(
            "fn:{}/struct_lit:{struct_name}/field_ty",
            self.fn_name
        ));
        self.env.push_diag(*diag);
    }

    pub(super) fn lower_call(
        &mut self,
        module: Option<&str>,
        callee: &str,
        callee_span: &Range<usize>,
        args: &[Expr],
        call_span: &Range<usize>,
    ) -> ExprResult {
        self.call_counter += 1;
        if let Some(mod_name) = module {
            if !self.env.imported_modules.contains(mod_name) {
                let mut diag = Diagnostic::user_source_with_span(
                    "E-MINILANG-IMPORT",
                    "import",
                    format!("module `{mod_name}` is not imported"),
                    self.span(callee_span),
                    format!("add `import {mod_name};` at the top of `{}`", self.file),
                );
                diag.anchor = Some(format!(
                    "fn:{}/call:{mod_name}::{callee}:unimported",
                    self.fn_name
                ));
                let fp = self.env.push_diag(*diag);
                self.emit_ir = false;
                for arg in args {
                    let _ = self.lower_expr(arg, None);
                }
                return ExprResult::error(Some(fp), true);
            }
            let key = (mod_name.to_owned(), callee.to_owned());
            let Some(info) = self.env.imported_fns.get(&key).cloned() else {
                let mut diag = Diagnostic::user_source_with_span(
                    "E-MINILANG-BIND",
                    "bind",
                    format!("unresolved function `{mod_name}::{callee}`"),
                    self.span(callee_span),
                    format!("check that `{callee}` is defined as `pub fn` in module `{mod_name}`"),
                );
                diag.anchor = Some(format!(
                    "fn:{}/call:{mod_name}::{callee}:unresolved",
                    self.fn_name
                ));
                let fp = self.env.push_diag(*diag);
                self.emit_ir = false;
                for arg in args {
                    let _ = self.lower_expr(arg, None);
                }
                return ExprResult::error(Some(fp), true);
            };
            if !info.is_public {
                let mut diag = Diagnostic::user_source_with_span(
                    "E-MINILANG-UNEXPORTED",
                    "type_check",
                    format!("function `{mod_name}::{callee}` is private to module `{mod_name}`"),
                    self.span(callee_span),
                    format!("mark `fn {callee}` as `pub fn {callee}` in module `{mod_name}`"),
                );
                diag.anchor = Some(format!(
                    "fn:{}/call:{mod_name}::{callee}:unexported",
                    self.fn_name
                ));
                let fp = self.env.push_diag(*diag);
                self.emit_ir = false;
                for arg in args {
                    let _ = self.lower_expr(arg, None);
                }
                return ExprResult::error(Some(fp), true);
            }

            if self.env.collect_facts {
                self.env
                    .facts
                    .call(self.file, callee_span, &self.caller_canonical, &info.symbol);
            }

            let qualified_label = format!("{mod_name}::{callee}");
            self.check_call_args(&qualified_label, &info.params, None, args, call_span);

            if self.emit_ir {
                let ir_params: Option<Vec<TypeId>> =
                    info.params.iter().map(|&t| self.env.ir_type(t)).collect();
                let ir_ret = self.env.ir_type(info.ret_ty);
                if let (Some(ps), Some(rt)) = (ir_params, ir_ret) {
                    let imp_idx = self.env.ensure_import_fn(
                        &info.symbol,
                        ps,
                        vec![rt],
                        self.span(callee_span),
                    );
                    self.push_inst(InstructionV2::CallExtern {
                        import_idx: imp_idx,
                    });
                }
            }
            return ExprResult::ok(info.ret_ty);
        }

        // Local function call
        let Some(&fn_idx) = self.env.local_fn_by_name.get(callee) else {
            let mut diag = Diagnostic::user_source_with_span(
                "E-MINILANG-BIND",
                "bind",
                format!("undefined function `{callee}`"),
                self.span(callee_span),
                format!("define `fn {callee}(...) -> ...` or import it from another module"),
            );
            diag.anchor = Some(format!("fn:{}/call:{callee}:undef", self.fn_name));
            let fp = self.env.push_diag(*diag);
            self.emit_ir = false;
            for arg in args {
                let _ = self.lower_expr(arg, None);
            }
            return ExprResult::error(Some(fp), true);
        };
        let finfo = self.env.local_fns[fn_idx].clone();
        if self.env.collect_facts {
            self.env.facts.call(
                self.file,
                callee_span,
                &self.caller_canonical,
                &finfo.canonical_name,
            );
        }
        self.check_call_args(&finfo.name, &finfo.params, Some(&finfo), args, call_span);
        self.push_inst(InstructionV2::CallDirect {
            function: finfo.local_fn_idx,
        });
        ExprResult::ok(finfo.ret_ty)
    }
}

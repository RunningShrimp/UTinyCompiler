use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn parse_single_var_spec(&mut self) -> Go1Result<()> {
        let name = self.cursor.expect_identifier()?;
        if self.cursor.consume(",") {
            let mut names = vec![name];
            loop {
                names.push(self.cursor.expect_identifier()?);
                if !self.cursor.consume(",") {
                    break;
                }
            }
            let explicit_ty = self.consume_type_with_generics()?;
            let ty =
                explicit_ty.ok_or_else(|| self.cursor.error("var requires type or initializer"))?;
            for n in names {
                self.declare_local(n, ty.clone(), None)?;
            }
            return Ok(());
        }
        let explicit_ty = self.consume_type_with_generics()?;
        if self.cursor.consume("=") {
            let expr_start = self.cursor.tokens.as_slice();
            let raw_expr = match self.parse_expr(1) {
                Ok(e) => e,
                Err(mut err) if self.in_recovery_mode() => {
                    if err.anchor.is_none() {
                        err.anchor = Some(format!("fn:{}/var:{}", self.function, name.text));
                    }
                    let fp = self.push_diag(err);
                    self.poison_local_symbol(name.text, &fp);
                    self.skip_failed_expr_tail(expr_start);
                    return self.bind_poisoned_local(name, Some(fp));
                }
                Err(err) => return Err(err),
            };
            let expr = if let Some(ref t) = explicit_ty {
                self.resolve_generic_func_ref(raw_expr, t)?
            } else {
                raw_expr
            };
            let target_ty = match explicit_ty {
                Some(t) => {
                    if expr.is_poisoned() {
                        let (root_fp, recorded) = expr.poison_info();
                        if !recorded {
                            self.record_suppressed(root_fp.as_deref());
                        }
                        if let Some(ref fp) = root_fp {
                            self.poison_local_symbol(name.text, fp);
                        }
                        return self.bind_poisoned_local(name, root_fp);
                    }
                    match self.check_assignable(&expr, &t, Some(&name.span), "E-TYPE-ASSIGN") {
                        Ok(()) => t,
                        Err(mut err) if self.in_recovery_mode() => {
                            err.anchor = Some(format!("fn:{}/var:{}", self.function, name.text));
                            self.enrich_assign_diagnostic(&mut err, &expr, &t);
                            let fp = self.push_diag(err);
                            self.poison_local_symbol(name.text, &fp);
                            return self.bind_poisoned_local(name, Some(fp));
                        }
                        Err(mut err) => {
                            err.anchor = Some(format!("fn:{}/var:{}", self.function, name.text));
                            self.enrich_assign_diagnostic(&mut err, &expr, &t);
                            return Err(err);
                        }
                    }
                }
                None => {
                    if expr.is_poisoned() {
                        let (root_fp, _) = expr.poison_info();
                        if let Some(ref fp) = root_fp {
                            self.poison_local_symbol(name.text, fp);
                        }
                        return self.bind_poisoned_local(name, root_fp);
                    }
                    self.resolve_expr_type(&expr, None)?
                }
            };
            self.declare_local(name, target_ty, Some(&expr))
        } else {
            let ty =
                explicit_ty.ok_or_else(|| self.cursor.error("var requires type or initializer"))?;
            self.declare_local(name, ty, None)
        }
    }
}

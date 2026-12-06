use super::*;

impl<'a, 'b> ModuleChecker<'a, 'b> {
    pub(super) fn check_return(&mut self, stmt: &Stmt, opt_val: &Option<Expr>) {
        let val_ty = match opt_val {
            Some(e) => self.check_expr(e),
            None => PyType::None,
        };
        if let Some(fc) = self.func_stack.last().cloned() {
            if !fc.is_generator && !self.proj.is_compatible(&val_ty, &fc.return_type) {
                let sp = opt_val
                    .as_ref()
                    .map_or_else(|| stmt.span.clone(), |e| e.span.clone());
                let mut diag = Diagnostic::user_source_with_span(
                    "E-PY-RETURN-TYPE",
                    "type_check",
                    format!(
                        "incompatible return type: expected `{}`, found `{}`",
                        fc.return_type.display(),
                        val_ty.display()
                    ),
                    SourceSpan {
                        file: self.pm.file.clone(),
                        start: sp.start,
                        end: sp.end,
                    },
                    format!(
                        "return a value of type `{}` or update the function return annotation",
                        fc.return_type.display()
                    ),
                );
                diag.expected = Some(Box::new(fc.return_type.display().into()));
                diag.actual = Some(Box::new(val_ty.display().into()));
                if let Some(rsp) = fc.return_span {
                    diag.related.push(RelatedSpan::new(
                        self.pm.file.clone(),
                        rsp.start,
                        rsp.end,
                        format!("return type `{}` declared here", fc.return_type.display()),
                    ));
                }
                self.proj.bag.push_boxed(diag);
            }
        }
    }
}

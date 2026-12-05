use super::*;

impl<'a, 'b> FnLowerer<'a, 'b> {
    pub(super) fn emit_assign_mismatch(
        &mut self,
        expected: MiniType,
        actual_res: &ExprResult,
        value_span: &Range<usize>,
        anchor: String,
    ) -> String {
        let exp_s = self.env.type_name(expected);
        let act_s = self.env.type_name(actual_res.ty);
        let expr_text = self.env.snippet(self.file, value_span).to_owned();
        let help = if expected.is_numeric() && actual_res.ty.is_numeric() && !expr_text.is_empty() {
            format!("convert explicitly with {exp_s}({expr_text})")
        } else {
            format!("provide a value of type `{exp_s}`")
        };
        let mut diag = Diagnostic::user_source_with_span(
            "E-MINILANG-TYPE-ASSIGN",
            "type_check",
            format!("type mismatch: expected `{exp_s}`, found `{act_s}`"),
            self.span(value_span),
            help,
        );
        diag.expected = Some(Box::new(json!(exp_s)));
        diag.actual = Some(Box::new(json!(act_s)));
        diag.anchor = Some(anchor);
        diag.constraint_id = Some("minilang.type.assign".to_owned());
        if let Some((df, ds, dname)) = &actual_res.decl_info {
            diag.related.push(
                RelatedSpan::new(
                    df.clone(),
                    ds.start,
                    ds.end,
                    format!("variable `{dname}` declared here with type `{act_s}`"),
                )
                .with_kind("declaration"),
            );
        }
        self.env.push_diag(*diag)
    }

    pub(super) fn emit_cond_type_error(&mut self, kw: &str, span: &Range<usize>, actual: MiniType) {
        self.op_counter += 1;
        let act_s = self.env.type_name(actual);
        let mut diag = Diagnostic::user_source_with_span(
            "E-MINILANG-TYPE-OP",
            "type_check",
            format!("`{kw}` condition must have type `bool`, found `{act_s}`"),
            self.span(span),
            "use a boolean comparison or `bool` expression as the condition",
        );
        diag.expected = Some(Box::new(json!("bool")));
        diag.actual = Some(Box::new(json!(act_s)));
        diag.anchor = Some(format!("fn:{}/cond:{kw}:{}", self.fn_name, self.op_counter));
        diag.constraint_id = Some("operator.conditions".to_owned());
        self.env.push_diag(*diag);
    }
}

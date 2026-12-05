use super::*;

impl<'a, 'b> FnLowerer<'a, 'b> {
    pub(super) fn check_unused_scope(&mut self, scope: &BTreeMap<String, LocalVar>) {
        for (name, var) in scope {
            if var.ty == MiniType::Error || name.starts_with('_') {
                continue;
            }
            if var.read_count == 0 {
                if var.is_param {
                    let mut w = Diagnostic::warning_with_span(
                        "W-UNUSED-PARAM",
                        "type_check",
                        format!("unused parameter `{name}`"),
                        self.span(&var.decl_span),
                        format!("prefix unused parameter with `_{name}`"),
                    );
                    w.anchor = Some(format!("fn:{}/unused_param:{name}", self.fn_name));
                    self.env.push_diag(*w);
                } else if var.write_count > 0 {
                    let wsp = var
                        .last_write_span
                        .clone()
                        .unwrap_or_else(|| var.decl_span.clone());
                    let mut w = Diagnostic::warning_with_span(
                        "W-WRITE-ONLY-LOCAL",
                        "type_check",
                        format!("value assigned to `{name}` is never read"),
                        self.span(&wsp),
                        format!("read `{name}` or remove the unused assignment"),
                    );
                    w.anchor = Some(format!("fn:{}/write_only:{name}", self.fn_name));
                    w.related.push(
                        RelatedSpan::new(
                            &var.decl_file,
                            var.decl_span.start,
                            var.decl_span.end,
                            format!("variable `{name}` declared here"),
                        )
                        .with_kind("declaration"),
                    );
                    self.env.push_diag(*w);
                } else {
                    let mut w = Diagnostic::warning_with_span(
                        "W-UNUSED-LOCAL",
                        "type_check",
                        format!("unused variable `{name}`"),
                        self.span(&var.decl_span),
                        format!("remove `{name}` or prefix with `_{name}`"),
                    );
                    w.anchor = Some(format!("fn:{}/unused_local:{name}", self.fn_name));
                    self.env.push_diag(*w);
                }
            }
        }
    }

    pub(super) fn attach_ident_typo_help(&self, name: &str, diag: &mut Diagnostic) {
        let mut cands: Vec<(String, String, Range<usize>)> = Vec::new();
        for sc in self.scopes.iter().rev() {
            for (k, v) in sc {
                if v.ty != MiniType::Error && !cands.iter().any(|(n, _, _)| n == k) {
                    cands.push((k.clone(), v.decl_file.clone(), v.decl_span.clone()));
                }
            }
        }
        if let Some(best) = find_similar_name(name, cands.iter().map(|(n, _, _)| n.as_str())) {
            *diag.help = vec![format!(
                "a local variable with a similar name exists: '{best}'"
            )];
            if let Some((_, dfile, dspan)) = cands.iter().find(|(n, _, _)| n == best) {
                diag.related.push(
                    RelatedSpan::new(
                        dfile,
                        dspan.start,
                        dspan.end,
                        format!("similarly named variable `{best}` declared here"),
                    )
                    .with_kind("declaration"),
                );
            }
        }
    }

    pub(super) fn record_cascade_once(&mut self, res: &ExprResult) -> ExprResult {
        if !res.cascade_recorded {
            self.env
                .bag
                .record_suppressed_cascade(res.poison_root.as_deref());
        }
        ExprResult::error(res.poison_root.clone(), true)
    }

    pub(super) fn lower_block(&mut self, block: &BlockAst) -> bool {
        self.scopes.push(BTreeMap::new());
        let mut definitely_returns = false;
        let mut terminated_span: Option<Range<usize>> = None;
        let mut warned_unreachable = false;
        for stmt in &block.stmts {
            if let Some(ref tspan) = terminated_span {
                if !warned_unreachable {
                    warned_unreachable = true;
                    let sspan = stmt_span(stmt);
                    let mut w = Diagnostic::warning_with_span(
                        "W-UNREACHABLE-CODE",
                        "type_check",
                        "unreachable statement after terminating control flow",
                        self.span(&sspan),
                        "remove the dead statement or adjust control flow",
                    );
                    w.anchor = Some(format!("fn:{}/unreachable:{}", self.fn_name, sspan.start));
                    w.related.push(
                        RelatedSpan::new(
                            self.file,
                            tspan.start,
                            tspan.end,
                            "control flow terminates here",
                        )
                        .with_kind("terminator"),
                    );
                    self.env.push_diag(*w);
                }
            }
            if self.lower_stmt(stmt) {
                definitely_returns = true;
                if terminated_span.is_none() {
                    terminated_span = Some(stmt_span(stmt));
                }
            }
        }
        if let Some(popped) = self.scopes.pop() {
            self.check_unused_scope(&popped);
        }
        definitely_returns
    }
}

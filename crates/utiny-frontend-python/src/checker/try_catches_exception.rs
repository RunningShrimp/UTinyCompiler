use super::*;

impl<'a, 'b> ModuleChecker<'a, 'b> {
    pub(super) fn try_catches_exception(&self, exc_names: &[&str]) -> bool {
        let Some(fc) = self.func_stack.last() else {
            return false;
        };
        fc.in_try_catches
            .iter()
            .any(|set| set.contains("*") || exc_names.iter().any(|n| set.contains(*n)))
    }

    pub(super) fn check_stmt_list(&mut self, stmts: &[Stmt]) {
        let mut terminated_span: Option<Span> = None;
        let mut warned_unreachable = false;
        for stmt in stmts {
            if let Some(ref term_sp) = terminated_span {
                if !warned_unreachable {
                    warned_unreachable = true;
                    let mut diag = Diagnostic::warning_with_span(
                        "W-PY-UNREACHABLE",
                        "type_check",
                        "unreachable statement after terminating control flow",
                        SourceSpan {
                            file: self.pm.file.clone(),
                            start: stmt.span.start,
                            end: stmt.span.end,
                        },
                        "remove the dead code or move it before the terminating statement",
                    );
                    diag.related.push(RelatedSpan::new(
                        self.pm.file.clone(),
                        term_sp.start,
                        term_sp.end,
                        "control flow unconditionally terminates here",
                    ));
                    self.proj.bag.push_boxed(diag);
                }
            }
            self.check_stmt(stmt);
            if terminated_span.is_none() && stmt_always_terminates(stmt) {
                terminated_span = Some(stmt.span.clone());
            }
        }
    }
}

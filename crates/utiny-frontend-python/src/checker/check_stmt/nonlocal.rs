use super::*;

impl<'a, 'b> ModuleChecker<'a, 'b> {
    pub(super) fn check_nonlocal(&mut self, names: &[(String, Span)]) {
        for (n, sp) in names {
            let is_param = self.cur_scope().bindings.get(n).is_some_and(|b| b.is_param);
            if is_param {
                self.proj.bag.push_boxed(Diagnostic::user_source_with_span(
                    "E-PY-NONLOCAL",
                    "type_check",
                    format!("name `{n}` is a parameter and cannot be declared `nonlocal`"),
                    SourceSpan {
                        file: self.pm.file.clone(),
                        start: sp.start,
                        end: sp.end,
                    },
                    "rename either the parameter or the outer variable",
                ));
                continue;
            }
            let mut found_enclosing = false;
            // Search enclosing function scopes (excluding module scope index 0 and current scope)
            for idx in (1..self.scopes.len().saturating_sub(1)).rev() {
                if self.scopes[idx].kind == ScopeKind::Function
                    && (self.scopes[idx].bindings.contains_key(n)
                        || self.scopes[idx].all_assigned.contains(n))
                {
                    found_enclosing = true;
                    if let Some(b) = self.scopes[idx].bindings.get_mut(n) {
                        b.reads += 1;
                    }
                    break;
                }
            }
            if !found_enclosing {
                self.proj.bag.push_boxed(Diagnostic::user_source_with_span(
                        "E-PY-NONLOCAL",
                        "type_check",
                        format!("no binding for nonlocal `{n}` found in any enclosing function scope"),
                        SourceSpan {
                            file: self.pm.file.clone(),
                            start: sp.start,
                            end: sp.end,
                        },
                        "bind the variable in an enclosing `def` or use `global` for module-level state",
                    ));
            } else {
                self.cur_scope_mut().nonlocals.insert(n.clone());
            }
        }
    }
}

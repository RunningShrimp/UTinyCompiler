use super::*;

impl<'a, 'b> ModuleChecker<'a, 'b> {
    pub(super) fn resolve_name_read(&mut self, name: &str, span: &Span) -> PyType {
        // 1. Check local scope (and detect static UnboundLocalError!)
        let cur_idx = self.scopes.len() - 1;
        if let Some(b) = self.scopes[cur_idx].bindings.get_mut(name) {
            b.reads += 1;
            return b.ty.clone();
        }
        if self.scopes[cur_idx].kind == ScopeKind::Function
            && self.scopes[cur_idx].all_assigned.contains(name)
            && !self.scopes[cur_idx].globals.contains(name)
            && !self.scopes[cur_idx].nonlocals.contains(name)
        {
            self.proj.bag.push_boxed(Diagnostic::user_source_with_span(
                "E-PY-BIND",
                "type_check",
                format!("local variable `{name}` referenced before assignment"),
                SourceSpan {
                    file: self.pm.file.clone(),
                    start: span.start,
                    end: span.end,
                },
                format!("assign `{name}` before reading it or declare `nonlocal {name}` / `global {name}`"),
            ));
            return PyType::Error;
        }

        // 2. Search enclosing function and module scopes (skipping enclosing Class scopes per Python LEGB!)
        for idx in (0..cur_idx).rev() {
            if self.scopes[idx].kind == ScopeKind::Class {
                continue;
            }
            if let Some(b) = self.scopes[idx].bindings.get_mut(name) {
                b.reads += 1;
                return b.ty.clone();
            }
            // Names assigned anywhere in an enclosing function body resolve
            // at call time (CPython binds enclosing locals lazily): a nested
            // function may legally read a name assigned *later* in the
            // enclosing body (FIX-10 closure-over-later-assignment case).
            if self.scopes[idx].kind == ScopeKind::Function
                && self.scopes[idx].all_assigned.contains(name)
            {
                return PyType::Any;
            }
        }

        // 2.5 Module-level names declared anywhere in the file. Python binds
        // module globals lazily: a function body may reference a global that
        // is assigned *later* in the file, or defined/imported inside a
        // module-level conditional block (FIX-10 closure/forward-ref case).
        if let Some(exports) = self.proj.mod_exports.get(&self.pm.module_id) {
            if exports.contains(name) {
                return PyType::Any;
            }
        }

        // 3. Builtin names
        if BUILTIN_NAMES.contains(&name) {
            return PyType::Any;
        }

        // 4. Undefined name -> E-PY-BIND with Levenshtein typo suggestion!
        let mut candidates: Vec<(String, Option<Span>)> = Vec::new();
        for s in self.scopes.iter().rev() {
            if s.kind == ScopeKind::Class {
                continue;
            }
            for (k, v) in &s.bindings {
                candidates.push((k.clone(), Some(v.decl_span.clone())));
            }
        }
        for &bn in BUILTIN_NAMES {
            candidates.push((bn.to_owned(), None));
        }
        let cand_strs: Vec<&str> = candidates.iter().map(|(s, _)| s.as_str()).collect();
        let similar = find_similar_name(name, cand_strs).map(ToOwned::to_owned);

        // FIX-10: names that are real CPython builtin exceptions but sit
        // outside the deterministic `py3/0.1` profile deserve a dedicated
        // hint instead of a generic "define or import it".
        let help_msg = if let Some(ref sim) = similar {
            format!("a local variable with a similar name exists: '{sim}'")
        } else if KNOWN_CPYTHON_EXCEPTIONS_NOT_PROFILED.contains(&name) {
            format!(
                "`{name}` is a CPython builtin exception outside the deterministic `py3/0.1` profile (SPEC-PY-001 §4); catch one of the profiled exceptions instead"
            )
        } else {
            format!("define `{name}` or import it before referencing it")
        };
        let mut diag = Diagnostic::user_source_with_span(
            "E-PY-BIND",
            "type_check",
            format!("name `{name}` is not defined"),
            SourceSpan {
                file: self.pm.file.clone(),
                start: span.start,
                end: span.end,
            },
            help_msg,
        );
        if let Some(ref sim) = similar {
            if let Some((_, Some(dsp))) = candidates.iter().find(|(k, _)| k == sim) {
                diag.related.push(RelatedSpan::new(
                    self.pm.file.clone(),
                    dsp.start,
                    dsp.end,
                    format!("similar name `{sim}` declared here"),
                ));
            }
        }
        self.proj.bag.push_boxed(diag);
        PyType::Error
    }
}

use super::*;

impl<'a, 'b> ModuleChecker<'a, 'b> {
    pub(super) fn check_binop_types(
        &mut self,
        op: BinOp,
        lt: &PyType,
        rt: &PyType,
        span: &Span,
        right_expr: &Expr,
    ) -> PyType {
        // Compile-time constant zero division / modulo check
        if matches!(op, BinOp::Div | BinOp::FloorDiv | BinOp::Mod)
            && is_const_zero(right_expr)
            && !self.try_catches_exception(&[
                "ZeroDivisionError",
                "ArithmeticError",
                "Exception",
                "BaseException",
            ])
        {
            self.proj.bag.push_boxed(Diagnostic::user_source_with_span(
                "E-PY-CONST-DIV-ZERO",
                "type_check",
                "compile-time division or modulo by constant zero",
                SourceSpan {
                    file: self.pm.file.clone(),
                    start: right_expr.span.start,
                    end: right_expr.span.end,
                },
                "use a non-zero divisor",
            ));
        }

        if matches!(lt, PyType::Any | PyType::Error) || matches!(rt, PyType::Any | PyType::Error) {
            return PyType::Any;
        }
        match op {
            BinOp::Add => match (lt, rt) {
                (PyType::Bool | PyType::Int, PyType::Bool | PyType::Int) => PyType::Int,
                (PyType::Float, PyType::Int | PyType::Bool | PyType::Float)
                | (PyType::Int | PyType::Bool, PyType::Float) => PyType::Float,
                (PyType::Complex, PyType::Int | PyType::Bool | PyType::Float | PyType::Complex)
                | (PyType::Int | PyType::Bool | PyType::Float, PyType::Complex) => PyType::Complex,
                (PyType::Str, PyType::Str) => PyType::Str,
                (PyType::Bytes, PyType::Bytes) => PyType::Bytes,
                (PyType::List(a), PyType::List(b)) => {
                    PyType::List(Box::new(if a == b { (**a).clone() } else { PyType::Any }))
                }
                (PyType::Tuple(_, _), PyType::Tuple(_, _)) => {
                    PyType::Tuple(vec![PyType::Any], true)
                }
                (PyType::Class(_), _) | (_, PyType::Class(_)) => PyType::Any,
                _ => {
                    self.emit_type_error(span, lt, rt, None);
                    PyType::Error
                }
            },
            BinOp::Sub => match (lt, rt) {
                (PyType::Bool | PyType::Int, PyType::Bool | PyType::Int) => PyType::Int,
                (PyType::Float, PyType::Int | PyType::Bool | PyType::Float)
                | (PyType::Int | PyType::Bool, PyType::Float) => PyType::Float,
                (PyType::Complex, PyType::Int | PyType::Bool | PyType::Float | PyType::Complex)
                | (PyType::Int | PyType::Bool | PyType::Float, PyType::Complex) => PyType::Complex,
                (PyType::Set(a), PyType::Set(_)) => PyType::Set(a.clone()),
                (PyType::Class(_), _) | (_, PyType::Class(_)) => PyType::Any,
                _ => {
                    self.emit_type_error(span, lt, rt, None);
                    PyType::Error
                }
            },
            BinOp::Mult => match (lt, rt) {
                (PyType::Bool | PyType::Int, PyType::Bool | PyType::Int) => PyType::Int,
                (PyType::Float, PyType::Int | PyType::Bool | PyType::Float)
                | (PyType::Int | PyType::Bool, PyType::Float) => PyType::Float,
                (PyType::Complex, _) | (_, PyType::Complex) => PyType::Complex,
                (PyType::Str, PyType::Int | PyType::Bool)
                | (PyType::Int | PyType::Bool, PyType::Str) => PyType::Str,
                (PyType::List(t), PyType::Int | PyType::Bool)
                | (PyType::Int | PyType::Bool, PyType::List(t)) => PyType::List(t.clone()),
                (PyType::Tuple(ts, v), PyType::Int | PyType::Bool)
                | (PyType::Int | PyType::Bool, PyType::Tuple(ts, v)) => {
                    PyType::Tuple(ts.clone(), *v)
                }
                _ => PyType::Any,
            },
            BinOp::Div => match (lt, rt) {
                (PyType::Complex, _) | (_, PyType::Complex) => PyType::Complex,
                (
                    PyType::Int | PyType::Bool | PyType::Float,
                    PyType::Int | PyType::Bool | PyType::Float,
                ) => PyType::Float,
                (PyType::Class(_), _) | (_, PyType::Class(_)) => PyType::Any,
                _ => {
                    self.emit_type_error(span, &PyType::Float, rt, None);
                    PyType::Error
                }
            },
            BinOp::FloorDiv | BinOp::Mod => match (lt, rt) {
                (PyType::Bool | PyType::Int, PyType::Bool | PyType::Int) => PyType::Int,
                (
                    PyType::Float | PyType::Int | PyType::Bool,
                    PyType::Float | PyType::Int | PyType::Bool,
                ) => PyType::Float,
                (PyType::Str, _) if op == BinOp::Mod => PyType::Str,
                _ => PyType::Any,
            },
            BinOp::Pow => match (lt, rt) {
                (PyType::Bool | PyType::Int, PyType::Bool | PyType::Int) => PyType::Any,
                (PyType::Float, _) | (_, PyType::Float) => PyType::Float,
                _ => PyType::Any,
            },
            BinOp::BitOr => match (lt, rt) {
                (PyType::Int | PyType::Bool, PyType::Int | PyType::Bool) => PyType::Int,
                (PyType::Dict(k, v), PyType::Dict(_, _)) => PyType::Dict(k.clone(), v.clone()),
                (PyType::Set(t), PyType::Set(_)) => PyType::Set(t.clone()),
                _ => PyType::Any,
            },
            BinOp::BitAnd | BinOp::BitXor => match (lt, rt) {
                (PyType::Int | PyType::Bool, PyType::Int | PyType::Bool) => PyType::Int,
                (PyType::Set(t), PyType::Set(_)) => PyType::Set(t.clone()),
                _ => PyType::Any,
            },
            BinOp::LShift | BinOp::RShift => PyType::Int,
            BinOp::MatMult => PyType::Any,
        }
    }

    pub(super) fn check_comprehension<T>(
        &mut self,
        generators: &[super::super::ast::Comprehension],
        body_fn: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let mut comp_scope = Scope {
            kind: ScopeKind::Function,
            bindings: BTreeMap::new(),
            globals: BTreeSet::new(),
            nonlocals: BTreeSet::new(),
            all_assigned: BTreeSet::new(),
            type_params: BTreeSet::new(),
        };
        // First generator's iter is evaluated in the enclosing scope (Python semantics!)
        let first_iter_ty = if let Some(first) = generators.first() {
            self.check_expr(&first.iter)
        } else {
            PyType::Any
        };
        self.scopes.push(comp_scope);
        for (idx, g) in generators.iter().enumerate() {
            let ity = if idx == 0 {
                first_iter_ty.clone()
            } else {
                self.check_expr(&g.iter)
            };
            let elem_ty = iter_elem_type(&ity);
            self.check_assign_target(&g.target, &elem_ty, &g.iter.span, None);
            // Comprehension targets don't emit unused warnings
            let mut tnames = BTreeSet::new();
            collect_target_names(&g.target, &mut tnames);
            for tn in tnames {
                if let Some(b) = self.cur_scope_mut().bindings.get_mut(&tn) {
                    b.reads += 1;
                }
            }
            for cond in &g.ifs {
                self.check_expr(cond);
            }
        }
        let res = body_fn(self);
        comp_scope = self.scopes.pop().expect("comp scope");
        let _ = comp_scope;
        res
    }

    pub(super) fn check_fstring_part(&mut self, part: &FStringPart) {
        if let FStringPart::FormattedValue {
            expr, format_spec, ..
        } = part
        {
            self.check_expr(expr);
            if let Some(specs) = format_spec {
                for sp in specs {
                    self.check_fstring_part(sp);
                }
            }
        }
    }

    pub(super) fn is_bound_in_user_scopes(&self, name: &str) -> bool {
        self.scopes.iter().any(|s| s.bindings.contains_key(name))
    }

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

        let help_msg = if let Some(ref sim) = similar {
            format!("a local variable with a similar name exists: '{sim}'")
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

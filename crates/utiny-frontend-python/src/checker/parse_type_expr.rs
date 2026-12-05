use super::*;

impl<'a> ProjectChecker<'a> {
    pub(super) fn parse_type_expr(&self, expr: &Expr, type_params: &BTreeSet<String>) -> PyType {
        match &expr.kind {
            ExprKind::Constant(Constant::None) => PyType::None,
            ExprKind::Constant(Constant::Str(_)) => PyType::Any, // forward ref string
            ExprKind::Name(n) => {
                if type_params.contains(n) {
                    return PyType::Any;
                }
                match n.as_str() {
                    "Any" | "object" | "Final" | "ClassVar" | "Self" | "Never" | "NoReturn"
                    | "Callable" | "Sequence" | "Mapping" | "Iterable" | "Iterator"
                    | "Generator" | "IO" | "Protocol" | "Generic" => PyType::Any,
                    "None" => PyType::None,
                    "bool" => PyType::Bool,
                    "int" => PyType::Int,
                    "float" => PyType::Float,
                    "complex" => PyType::Complex,
                    "str" => PyType::Str,
                    "bytes" => PyType::Bytes,
                    "list" | "List" => PyType::List(Box::new(PyType::Any)),
                    "dict" | "Dict" => PyType::Dict(Box::new(PyType::Any), Box::new(PyType::Any)),
                    "set" | "Set" | "frozenset" | "FrozenSet" => PyType::Set(Box::new(PyType::Any)),
                    "tuple" | "Tuple" => PyType::Tuple(vec![PyType::Any], true),
                    other => {
                        if self.classes.contains_key(other) {
                            PyType::Class(other.to_owned())
                        } else {
                            PyType::Any
                        }
                    }
                }
            }
            ExprKind::BinOp {
                left,
                op: BinOp::BitOr,
                right,
            } => {
                let lt = self.parse_type_expr(left, type_params);
                let rt = self.parse_type_expr(right, type_params);
                make_union(lt, rt)
            }
            ExprKind::Subscript { value, slice } => {
                let head = match &value.kind {
                    ExprKind::Name(n) => n.as_str(),
                    ExprKind::Attribute { attr, .. } => attr.as_str(),
                    _ => "",
                };
                match head {
                    "list" | "List" | "Sequence" | "MutableSequence" => {
                        PyType::List(Box::new(self.parse_type_expr(slice, type_params)))
                    }
                    "set" | "Set" | "frozenset" | "FrozenSet" => {
                        PyType::Set(Box::new(self.parse_type_expr(slice, type_params)))
                    }
                    "dict" | "Dict" | "Mapping" | "MutableMapping" => {
                        if let ExprKind::Tuple(elts) = &slice.kind {
                            if elts.len() == 2 {
                                return PyType::Dict(
                                    Box::new(self.parse_type_expr(&elts[0], type_params)),
                                    Box::new(self.parse_type_expr(&elts[1], type_params)),
                                );
                            }
                        }
                        PyType::Dict(Box::new(PyType::Any), Box::new(PyType::Any))
                    }
                    "tuple" | "Tuple" => {
                        if let ExprKind::Tuple(elts) = &slice.kind {
                            if elts.len() == 2
                                && matches!(elts[1].kind, ExprKind::Constant(Constant::Ellipsis))
                            {
                                return PyType::Tuple(
                                    vec![self.parse_type_expr(&elts[0], type_params)],
                                    true,
                                );
                            }
                            let mapped: Vec<PyType> = elts
                                .iter()
                                .map(|e| self.parse_type_expr(e, type_params))
                                .collect();
                            return PyType::Tuple(mapped, false);
                        }
                        PyType::Tuple(vec![self.parse_type_expr(slice, type_params)], false)
                    }
                    "Optional" => {
                        make_union(self.parse_type_expr(slice, type_params), PyType::None)
                    }
                    "Union" => {
                        if let ExprKind::Tuple(elts) = &slice.kind {
                            let mut acc = PyType::None;
                            for (i, e) in elts.iter().enumerate() {
                                let t = self.parse_type_expr(e, type_params);
                                acc = if i == 0 { t } else { make_union(acc, t) };
                            }
                            return acc;
                        }
                        self.parse_type_expr(slice, type_params)
                    }
                    "Final" | "ClassVar" | "Annotated" => {
                        if let ExprKind::Tuple(elts) = &slice.kind {
                            if let Some(first) = elts.first() {
                                return self.parse_type_expr(first, type_params);
                            }
                        }
                        self.parse_type_expr(slice, type_params)
                    }
                    "Callable" => PyType::Callable,
                    _ => PyType::Any,
                }
            }
            _ => PyType::Any,
        }
    }

    pub(super) fn is_compatible(&self, actual: &PyType, expected: &PyType) -> bool {
        if matches!(actual, PyType::Any | PyType::Error)
            || matches!(expected, PyType::Any | PyType::Error)
        {
            return true;
        }
        if actual == expected {
            return true;
        }
        // Python numeric tower: bool <: int <: float <: complex
        if matches!(
            (actual, expected),
            (PyType::Bool, PyType::Int | PyType::Float | PyType::Complex)
                | (PyType::Int, PyType::Float | PyType::Complex)
                | (PyType::Float, PyType::Complex)
        ) {
            return true;
        }
        if let PyType::Union(exp_members) = expected {
            if let PyType::Union(act_members) = actual {
                return act_members.iter().all(|a| self.is_compatible(a, expected));
            }
            return exp_members.iter().any(|e| self.is_compatible(actual, e));
        }
        if let PyType::Union(act_members) = actual {
            return act_members.iter().all(|a| self.is_compatible(a, expected));
        }
        match (actual, expected) {
            (PyType::List(a), PyType::List(e)) => self.is_compatible(a, e),
            (PyType::Set(a), PyType::Set(e)) => self.is_compatible(a, e),
            (PyType::Dict(ak, av), PyType::Dict(ek, ev)) => {
                self.is_compatible(ak, ek) && self.is_compatible(av, ev)
            }
            (PyType::Tuple(a, av), PyType::Tuple(e, ev)) => {
                if *ev && e.len() == 1 {
                    return a.iter().all(|item| self.is_compatible(item, &e[0]));
                }
                if *av && a.len() == 1 {
                    return true;
                }
                a.len() == e.len() && a.iter().zip(e).all(|(ai, ei)| self.is_compatible(ai, ei))
            }
            (PyType::Class(sub), PyType::Class(base)) => {
                if sub == base {
                    return true;
                }
                self.classes
                    .get(sub)
                    .is_some_and(|c| c.mro.iter().any(|m| m == base))
            }
            _ => false,
        }
    }

    pub(super) fn check_module(&mut self, pm: &ParsedModule) {
        let mut all_exports: BTreeSet<String> = BTreeSet::new();
        // Collect `__all__` string literals so re-exports are exempt from W-PY-UNUSED-IMPORT
        for stmt in &pm.ast.body {
            if let StmtKind::Assign { targets, value } = &stmt.kind {
                if targets
                    .iter()
                    .any(|t| matches!(&t.kind, ExprKind::Name(n) if n == "__all__"))
                {
                    if let ExprKind::List(elts) | ExprKind::Tuple(elts) = &value.kind {
                        for e in elts {
                            if let ExprKind::Constant(Constant::Str(s)) = &e.kind {
                                all_exports.insert(s.clone());
                            }
                        }
                    }
                }
            }
        }

        let mut mod_scope = Scope {
            kind: ScopeKind::Module,
            bindings: BTreeMap::new(),
            globals: BTreeSet::new(),
            nonlocals: BTreeSet::new(),
            all_assigned: BTreeSet::new(),
            type_params: BTreeSet::new(),
        };
        // Pre-bind top-level def/class names for forward references within the module
        for stmt in &pm.ast.body {
            match &stmt.kind {
                StmtKind::FunctionDef(fd) => {
                    mod_scope.bindings.insert(
                        fd.name.clone(),
                        VarBinding {
                            ty: PyType::Callable,
                            annotated: false,
                            decl_span: fd.name_span.clone(),
                            ann_span: None,
                            reads: 1, // top-level functions are module exports
                            is_param: false,
                            is_import: false,
                            const_seq_len: None,
                            mutated: false,
                        },
                    );
                }
                StmtKind::ClassDef(cd) => {
                    mod_scope.bindings.insert(
                        cd.name.clone(),
                        VarBinding {
                            ty: PyType::Class(cd.name.clone()),
                            annotated: false,
                            decl_span: cd.name_span.clone(),
                            ann_span: None,
                            reads: 1,
                            is_param: false,
                            is_import: false,
                            const_seq_len: None,
                            mutated: false,
                        },
                    );
                }
                _ => {}
            }
        }

        let is_entry = pm.module_id == self.entry_module;
        let mut mc = ModuleChecker {
            proj: self,
            pm,
            is_entry,
            scopes: vec![mod_scope],
            func_stack: Vec::new(),
            in_class_protocol: false,
            all_exports,
            imported_funcs: BTreeMap::new(),
        };
        mc.check_stmt_list(&pm.ast.body);
        mc.emit_unused_imports_warning();
    }
}

pub(super) struct ModuleChecker<'a, 'b> {
    pub(super) proj: &'a mut ProjectChecker<'b>,
    pub(super) pm: &'a ParsedModule,
    pub(super) is_entry: bool,
    pub(super) scopes: Vec<Scope>,
    pub(super) func_stack: Vec<FuncContext>,
    pub(super) in_class_protocol: bool,
    pub(super) all_exports: BTreeSet<String>,
    pub(super) imported_funcs: BTreeMap<String, FuncSig>,
}

impl<'a, 'b> ModuleChecker<'a, 'b> {
    pub(super) fn cur_scope(&self) -> &Scope {
        self.scopes.last().expect("at least module scope")
    }

    pub(super) fn cur_scope_mut(&mut self) -> &mut Scope {
        self.scopes.last_mut().expect("at least module scope")
    }

    pub(super) fn current_type_params(&self) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for s in &self.scopes {
            for tp in &s.type_params {
                out.insert(tp.clone());
            }
        }
        out
    }
}

use super::*;

mod call;
mod subscript;

impl<'a, 'b> ModuleChecker<'a, 'b> {
    pub(super) fn check_expr(&mut self, expr: &Expr) -> PyType {
        match &expr.kind {
            ExprKind::Constant(c) => match c {
                Constant::None => PyType::None,
                Constant::Bool(_) => PyType::Bool,
                Constant::Int(_) => PyType::Int,
                Constant::Float(_) => PyType::Float,
                Constant::Complex(_, _) => PyType::Complex,
                Constant::Str(_) => PyType::Str,
                Constant::Bytes(_) => PyType::Bytes,
                Constant::Ellipsis => PyType::Any,
            },
            ExprKind::Name(name) => self.resolve_name_read(name, &expr.span),
            ExprKind::NamedExpr {
                target,
                target_span,
                value,
            } => {
                let ty = self.check_expr(value);
                self.bind_var(
                    target,
                    ty.clone(),
                    false,
                    target_span.clone(),
                    None,
                    false,
                    false,
                    None,
                );
                ty
            }
            ExprKind::UnaryOp { op, operand } => {
                let ot = self.check_expr(operand);
                match op {
                    UnaryOp::Not => PyType::Bool,
                    UnaryOp::Invert => {
                        if matches!(ot, PyType::Int | PyType::Bool) {
                            PyType::Int
                        } else {
                            PyType::Any
                        }
                    }
                    UnaryOp::UAdd | UnaryOp::USub => match ot {
                        PyType::Bool | PyType::Int => PyType::Int,
                        PyType::Float => PyType::Float,
                        PyType::Complex => PyType::Complex,
                        _ => PyType::Any,
                    },
                }
            }
            ExprKind::BinOp { left, op, right } => {
                let lt = self.check_expr(left);
                let rt = self.check_expr(right);
                self.check_binop_types(*op, &lt, &rt, &expr.span, right)
            }
            ExprKind::BoolOp { values, .. } => {
                let mut last = PyType::Any;
                for v in values {
                    last = self.check_expr(v);
                }
                if values.len() > 1 { PyType::Any } else { last }
            }
            ExprKind::Compare {
                left, comparators, ..
            } => {
                self.check_expr(left);
                for c in comparators {
                    self.check_expr(c);
                }
                PyType::Bool
            }
            ExprKind::IfExp { test, body, orelse } => {
                self.check_expr(test);
                let bt = self.check_expr(body);
                let ot = self.check_expr(orelse);
                if bt == ot { bt } else { make_union(bt, ot) }
            }
            ExprKind::List(elts) => {
                let mut elem_ty: Option<PyType> = None;
                for e in elts {
                    let t = self.check_expr(e);
                    elem_ty = Some(match elem_ty {
                        None => t,
                        Some(prev) if prev == t => prev,
                        Some(_) => PyType::Any,
                    });
                }
                PyType::List(Box::new(elem_ty.unwrap_or(PyType::Any)))
            }
            ExprKind::Tuple(elts) => {
                let mut ts = Vec::with_capacity(elts.len());
                for e in elts {
                    ts.push(self.check_expr(e));
                }
                PyType::Tuple(ts, false)
            }
            ExprKind::Set(elts) => {
                let mut elem_ty: Option<PyType> = None;
                for e in elts {
                    let t = self.check_expr(e);
                    elem_ty = Some(match elem_ty {
                        None => t,
                        Some(prev) if prev == t => prev,
                        Some(_) => PyType::Any,
                    });
                }
                PyType::Set(Box::new(elem_ty.unwrap_or(PyType::Any)))
            }
            ExprKind::Dict { keys, values } => {
                let mut kt: Option<PyType> = None;
                let mut vt: Option<PyType> = None;
                for (ko, v) in keys.iter().zip(values) {
                    if let Some(k) = ko {
                        let t = self.check_expr(k);
                        kt = Some(match kt {
                            None => t,
                            Some(prev) if prev == t => prev,
                            Some(_) => PyType::Any,
                        });
                    }
                    let t = self.check_expr(v);
                    vt = Some(match vt {
                        None => t,
                        Some(prev) if prev == t => prev,
                        Some(_) => PyType::Any,
                    });
                }
                PyType::Dict(
                    Box::new(kt.unwrap_or(PyType::Any)),
                    Box::new(vt.unwrap_or(PyType::Any)),
                )
            }
            ExprKind::ListComp { elt, generators } => {
                let et = self.check_comprehension(generators, |mc| mc.check_expr(elt));
                PyType::List(Box::new(et))
            }
            ExprKind::SetComp { elt, generators } => {
                let et = self.check_comprehension(generators, |mc| mc.check_expr(elt));
                PyType::Set(Box::new(et))
            }
            ExprKind::DictComp {
                key,
                value,
                generators,
            } => {
                let (kt, vt) = self.check_comprehension(generators, |mc| {
                    (mc.check_expr(key), mc.check_expr(value))
                });
                PyType::Dict(Box::new(kt), Box::new(vt))
            }
            ExprKind::GeneratorExp { elt, generators } => {
                let _ = self.check_comprehension(generators, |mc| mc.check_expr(elt));
                PyType::Any
            }
            ExprKind::Lambda { args, body } => {
                for d in &args.defaults {
                    self.check_expr(d);
                }
                for d in args.kw_defaults.iter().flatten() {
                    self.check_expr(d);
                }
                let mut lscope = Scope {
                    kind: ScopeKind::Function,
                    bindings: BTreeMap::new(),
                    globals: BTreeSet::new(),
                    nonlocals: BTreeSet::new(),
                    all_assigned: BTreeSet::new(),
                    type_params: BTreeSet::new(),
                };
                for a in args
                    .posonlyargs
                    .iter()
                    .chain(&args.args)
                    .chain(args.vararg.iter())
                    .chain(&args.kwonlyargs)
                    .chain(args.kwarg.iter())
                {
                    lscope.bindings.insert(
                        a.name.clone(),
                        VarBinding {
                            ty: PyType::Any,
                            annotated: false,
                            decl_span: a.span.clone(),
                            ann_span: None,
                            reads: 1,
                            is_param: true,
                            is_import: false,
                            const_seq_len: None,
                            mutated: false,
                        },
                    );
                }
                self.scopes.push(lscope);
                self.check_expr(body);
                self.scopes.pop();
                PyType::Callable
            }
            ExprKind::Yield(opt) => {
                if let Some(e) = opt {
                    self.check_expr(e);
                }
                PyType::Any
            }
            ExprKind::YieldFrom(e) => {
                self.check_expr(e);
                PyType::Any
            }
            ExprKind::JoinedStr(parts) => {
                for p in parts {
                    self.check_fstring_part(p);
                }
                PyType::Str
            }
            ExprKind::Starred(inner) => self.check_expr(inner),
            ExprKind::Slice { lower, upper, step } => {
                if let Some(l) = lower {
                    self.check_expr(l);
                }
                if let Some(u) = upper {
                    self.check_expr(u);
                }
                if let Some(s) = step {
                    self.check_expr(s);
                }
                PyType::Any
            }
            ExprKind::Attribute { value, attr, .. } => {
                let vty = self.check_expr(value);
                if let PyType::Class(cname) = vty {
                    if let Some(cls) = self.proj.classes.get(&cname).cloned() {
                        for m in &cls.mro {
                            if let Some(mc) = self.proj.classes.get(m) {
                                if let Some(ft) = mc.fields.get(attr) {
                                    return ft.clone();
                                }
                                if mc.methods.contains_key(attr) {
                                    return PyType::Callable;
                                }
                            }
                        }
                    }
                }
                PyType::Any
            }
            ExprKind::Subscript { value, slice } => self.check_subscript(value, slice),
            ExprKind::Call {
                func,
                args,
                keywords,
            } => self.check_call(expr, func, args, keywords),
        }
    }
}

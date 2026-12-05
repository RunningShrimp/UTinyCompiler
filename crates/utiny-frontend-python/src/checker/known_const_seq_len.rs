use super::*;

impl<'a, 'b> ModuleChecker<'a, 'b> {
    pub(super) fn known_const_seq_len(&self, expr: &Expr) -> Option<(usize, Span)> {
        if let Some(direct) = literal_seq_len(expr) {
            return Some(direct);
        }
        if let ExprKind::Name(name) = &expr.kind {
            for s in self.scopes.iter().rev() {
                if let Some(b) = s.bindings.get(name) {
                    if !b.mutated {
                        return b.const_seq_len.clone();
                    }
                    return None;
                }
            }
        }
        None
    }

    pub(super) fn infer_expr_quick(&self, expr: &Expr) -> PyType {
        match &expr.kind {
            ExprKind::Constant(Constant::None) => PyType::None,
            ExprKind::Constant(Constant::Bool(_)) => PyType::Bool,
            ExprKind::Constant(Constant::Int(_)) => PyType::Int,
            ExprKind::Constant(Constant::Float(_)) => PyType::Float,
            ExprKind::Constant(Constant::Complex(_, _)) => PyType::Complex,
            ExprKind::Constant(Constant::Str(_)) | ExprKind::JoinedStr(_) => PyType::Str,
            ExprKind::Constant(Constant::Bytes(_)) => PyType::Bytes,
            ExprKind::Name(n) => {
                for s in self.scopes.iter().rev() {
                    if let Some(b) = s.bindings.get(n) {
                        return b.ty.clone();
                    }
                }
                PyType::Any
            }
            _ => PyType::Any,
        }
    }

    pub(super) fn emit_unused_imports_warning(&mut self) {
        let Some(mod_scope) = self.scopes.first() else {
            return;
        };
        for (name, binding) in &mod_scope.bindings {
            if binding.is_import && binding.reads == 0 && !name.starts_with('_') {
                self.proj.bag.push_boxed(Diagnostic::warning_with_span(
                    "W-PY-UNUSED-IMPORT",
                    "type_check",
                    format!("imported name `{name}` is unused"),
                    SourceSpan {
                        file: self.pm.file.clone(),
                        start: binding.decl_span.start,
                        end: binding.decl_span.end,
                    },
                    format!("remove the unused import `{name}`"),
                ));
            }
        }
    }
}

pub(super) fn make_union(a: PyType, b: PyType) -> PyType {
    if a == PyType::Any || b == PyType::Any {
        return PyType::Any;
    }
    if a == b {
        return a;
    }
    let mut members = Vec::new();
    for t in [a, b] {
        match t {
            PyType::Union(ms) => {
                for m in ms {
                    if !members.contains(&m) {
                        members.push(m);
                    }
                }
            }
            other => {
                if !members.contains(&other) {
                    members.push(other);
                }
            }
        }
    }
    if members.len() == 1 {
        members.remove(0)
    } else {
        PyType::Union(members)
    }
}

pub(super) fn iter_elem_type(iter_ty: &PyType) -> PyType {
    match iter_ty {
        PyType::List(t) | PyType::Set(t) => (**t).clone(),
        PyType::Dict(k, _) => (**k).clone(),
        PyType::Str => PyType::Str,
        PyType::Bytes => PyType::Int,
        PyType::Tuple(ts, true) => ts.first().cloned().unwrap_or(PyType::Any),
        _ => PyType::Any,
    }
}

pub(super) fn literal_seq_len(expr: &Expr) -> Option<(usize, Span)> {
    match &expr.kind {
        ExprKind::List(elts) | ExprKind::Tuple(elts) => {
            if elts.iter().any(|e| matches!(e.kind, ExprKind::Starred(_))) {
                None
            } else {
                Some((elts.len(), expr.span.clone()))
            }
        }
        _ => None,
    }
}

pub(super) fn eval_const_i64(expr: &Expr) -> Option<i64> {
    match &expr.kind {
        ExprKind::Constant(Constant::Int(s)) => s.parse::<i64>().ok(),
        ExprKind::UnaryOp {
            op: UnaryOp::USub,
            operand,
        } => eval_const_i64(operand).and_then(i64::checked_neg),
        ExprKind::UnaryOp {
            op: UnaryOp::UAdd,
            operand,
        } => eval_const_i64(operand),
        _ => None,
    }
}

pub(super) fn is_const_zero(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Constant(Constant::Int(s)) => s == "0",
        ExprKind::Constant(Constant::Float(f)) => *f == 0.0,
        ExprKind::Constant(Constant::Bool(false)) => true,
        _ => false,
    }
}

pub(super) fn eval_const_bool(expr: &Expr) -> Option<bool> {
    match &expr.kind {
        ExprKind::Constant(Constant::Bool(b)) => Some(*b),
        ExprKind::Constant(Constant::None) => Some(false),
        ExprKind::Constant(Constant::Int(s)) => Some(s != "0"),
        ExprKind::UnaryOp {
            op: UnaryOp::Not,
            operand,
        } => eval_const_bool(operand).map(|b| !b),
        _ => None,
    }
}

pub fn is_type_checking_guard(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Name(n) => n == "TYPE_CHECKING",
        ExprKind::Attribute { attr, .. } => attr == "TYPE_CHECKING",
        _ => false,
    }
}

pub fn is_main_name_guard(expr: &Expr) -> bool {
    if let ExprKind::Compare {
        left,
        ops,
        comparators,
    } = &expr.kind
    {
        if ops.len() == 1 && ops[0] == CmpOp::Eq && comparators.len() == 1 {
            let l_is_name = matches!(&left.kind, ExprKind::Name(n) if n == "__name__");
            let r_is_main = matches!(&comparators[0].kind, ExprKind::Constant(Constant::Str(s)) if s == "__main__");
            return l_is_name && r_is_main;
        }
    }
    false
}

pub(super) fn base_expr_name(expr: &Expr) -> String {
    match &expr.kind {
        ExprKind::Name(n) => n.clone(),
        ExprKind::Attribute { attr, .. } => attr.clone(),
        ExprKind::Subscript { value, .. } => base_expr_name(value),
        _ => String::new(),
    }
}

pub(super) fn collect_exc_names(expr: &Expr, out: &mut BTreeSet<String>) {
    match &expr.kind {
        ExprKind::Name(n) => {
            out.insert(n.clone());
        }
        ExprKind::Attribute { attr, .. } => {
            out.insert(attr.clone());
        }
        ExprKind::Tuple(elts) => {
            for e in elts {
                collect_exc_names(e, out);
            }
        }
        _ => {
            out.insert("*".to_owned());
        }
    }
}

pub(super) fn collect_target_names(expr: &Expr, out: &mut BTreeSet<String>) {
    match &expr.kind {
        ExprKind::Name(n) => {
            out.insert(n.clone());
        }
        ExprKind::Tuple(elts) | ExprKind::List(elts) => {
            for e in elts {
                collect_target_names(e, out);
            }
        }
        ExprKind::Starred(inner) => collect_target_names(inner, out),
        _ => {}
    }
}

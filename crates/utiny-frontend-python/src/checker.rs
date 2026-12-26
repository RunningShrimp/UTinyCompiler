//! Multi-module binder, import/cycle resolver, C3 MRO solver, and PEP 484/604 gradual static type checker
//! for Python 3.12+ (`SPEC-PY-001 AC-PY-01, AC-PY-05, AC-PY-07`).

use crate::ast::Alias;
use crate::ast::Keyword;

use super::ast::{
    BinOp, ClassDef, CmpOp, Constant, Expr, ExprKind, FStringPart, FunctionDef, PyModule, Span,
    Stmt, StmtKind, UnaryOp,
};
use std::collections::{BTreeMap, BTreeSet};
use utiny_base::diagnostic::{Diagnostic, RelatedSpan, SourceSpan, find_similar_name};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_stdlib::py3_stdlib::{is_unsupported_host_py3_module, is_virtual_py3_stdlib};

// --- check_assign_target ---
impl<'a, 'b> ModuleChecker<'a, 'b> {
    fn check_assign_target(
        &mut self,
        target: &Expr,
        val_ty: &PyType,
        val_span: &Span,
        seq_len: Option<(usize, Span)>,
    ) {
        match &target.kind {
            ExprKind::Name(name) => {
                // Check if this name is already explicitly annotated in current scope
                let existing_ann = self.cur_scope().bindings.get(name).and_then(|b| {
                    if b.annotated {
                        Some((b.ty.clone(), b.ann_span.clone()))
                    } else {
                        None
                    }
                });
                if let Some((ann_ty, ann_span)) = existing_ann {
                    if !self.proj.is_compatible(val_ty, &ann_ty) {
                        self.emit_type_error(val_span, &ann_ty, val_ty, ann_span);
                    }
                    self.mark_var_mutated(name);
                } else if self.cur_scope().globals.contains(name) {
                    if let Some(b) = self.scopes[0].bindings.get_mut(name) {
                        b.mutated = true;
                    } else {
                        self.scopes[0].bindings.insert(
                            name.clone(),
                            VarBinding {
                                ty: val_ty.clone(),
                                annotated: false,
                                decl_span: target.span.clone(),
                                ann_span: None,
                                reads: 1,
                                is_param: false,
                                is_import: false,
                                const_seq_len: None,
                                mutated: true,
                            },
                        );
                    }
                } else if self.cur_scope().nonlocals.contains(name) {
                    for idx in (1..self.scopes.len().saturating_sub(1)).rev() {
                        if let Some(b) = self.scopes[idx].bindings.get_mut(name) {
                            b.mutated = true;
                            b.reads += 1;
                            break;
                        }
                    }
                } else {
                    self.bind_var(
                        name,
                        val_ty.clone(),
                        false,
                        target.span.clone(),
                        None,
                        false,
                        false,
                        seq_len,
                    );
                }
            }
            ExprKind::Tuple(elts) | ExprKind::List(elts) => {
                for (i, e) in elts.iter().enumerate() {
                    let ety = match val_ty {
                        PyType::Tuple(ts, false) => ts.get(i).cloned().unwrap_or(PyType::Any),
                        PyType::Tuple(ts, true) => ts.first().cloned().unwrap_or(PyType::Any),
                        PyType::List(t) => (**t).clone(),
                        _ => PyType::Any,
                    };
                    self.check_assign_target(e, &ety, val_span, None);
                }
            }
            ExprKind::Starred(inner) => {
                self.check_assign_target(
                    inner,
                    &PyType::List(Box::new(PyType::Any)),
                    val_span,
                    None,
                );
            }
            ExprKind::Subscript { value, slice } => {
                // Detect unsupported `globals()[...] = ...`
                if let ExprKind::Call { func, .. } = &value.kind {
                    if matches!(&func.kind, ExprKind::Name(n) if n == "globals") {
                        self.proj.push_unsupported(
                            &self.pm.file,
                            target.span.clone(),
                            "runtime monkey-patching via `globals()[...]` is unsupported in `py3/0.1`",
                            "assign module variables directly instead of mutating `globals()`",
                        );
                    }
                }
                let cont_ty = self.check_expr(value);
                self.check_expr(slice);
                if let ExprKind::Name(n) = &value.kind {
                    self.mark_var_mutated(n);
                }
                let is_slice_assign = matches!(&slice.kind, ExprKind::Slice { .. });
                match cont_ty {
                    PyType::List(elem_ty) => {
                        if is_slice_assign {
                            // Slice assignment expects an iterable of the element type.
                            let elem = (*elem_ty).clone();
                            let iter_ty = PyType::Union(vec![
                                PyType::List(Box::new(elem.clone())),
                                PyType::Tuple(vec![elem], true),
                                PyType::Any,
                            ]);
                            if !self.proj.is_compatible(val_ty, &iter_ty) {
                                self.emit_type_error(val_span, &iter_ty, val_ty, None);
                            }
                        } else if !self.proj.is_compatible(val_ty, &elem_ty) {
                            self.emit_type_error(val_span, &elem_ty, val_ty, None);
                        }
                    }
                    PyType::Dict(_, dv_ty) if !self.proj.is_compatible(val_ty, &dv_ty) => {
                        self.emit_type_error(val_span, &dv_ty, val_ty, None);
                    }
                    _ => {}
                }
            }
            ExprKind::Attribute { value, .. } => {
                self.check_expr(value);
            }
            _ => {}
        }
    }

    fn check_annotated_value(
        &mut self,
        val_ty: &PyType,
        val_expr: &Expr,
        ann_ty: &PyType,
        ann_span: &Span,
    ) {
        if !self.proj.is_compatible(val_ty, ann_ty) {
            self.emit_type_error(&val_expr.span, ann_ty, val_ty, Some(ann_span.clone()));
            return;
        }
        // Check literal container element types against annotated container element type
        match (&val_expr.kind, ann_ty) {
            (ExprKind::List(elts), PyType::List(elem_ann)) => {
                for e in elts {
                    let ety = self.infer_expr_quick(e);
                    if !self.proj.is_compatible(&ety, elem_ann) {
                        self.emit_type_error(&e.span, elem_ann, &ety, Some(ann_span.clone()));
                    }
                }
            }
            (ExprKind::Set(elts), PyType::Set(elem_ann)) => {
                for e in elts {
                    let ety = self.infer_expr_quick(e);
                    if !self.proj.is_compatible(&ety, elem_ann) {
                        self.emit_type_error(&e.span, elem_ann, &ety, Some(ann_span.clone()));
                    }
                }
            }
            (ExprKind::Dict { keys, values }, PyType::Dict(k_ann, v_ann)) => {
                for (ko, v) in keys.iter().zip(values) {
                    if let Some(k) = ko {
                        let kty = self.infer_expr_quick(k);
                        if !self.proj.is_compatible(&kty, k_ann) {
                            self.emit_type_error(&k.span, k_ann, &kty, Some(ann_span.clone()));
                        }
                    }
                    let vty = self.infer_expr_quick(v);
                    if !self.proj.is_compatible(&vty, v_ann) {
                        self.emit_type_error(&v.span, v_ann, &vty, Some(ann_span.clone()));
                    }
                }
            }
            _ => {}
        }
    }

    fn emit_type_error(
        &mut self,
        span: &Span,
        expected: &PyType,
        actual: &PyType,
        ann_span: Option<Span>,
    ) {
        let mut diag = Diagnostic::user_source_with_span(
            "E-PY-TYPE",
            "type_check",
            format!(
                "type mismatch: expected `{}`, found `{}`",
                expected.display(),
                actual.display()
            ),
            SourceSpan {
                file: self.pm.file.clone(),
                start: span.start,
                end: span.end,
            },
            format!(
                "provide a value compatible with `{}` or update the type annotation",
                expected.display()
            ),
        );
        diag.expected = Some(Box::new(expected.display().into()));
        diag.actual = Some(Box::new(actual.display().into()));
        if let Some(asp) = ann_span {
            diag.related.push(RelatedSpan::new(
                self.pm.file.clone(),
                asp.start,
                asp.end,
                format!("type `{}` declared here", expected.display()),
            ));
        }
        self.proj.bag.push_boxed(diag);
    }

    #[allow(clippy::too_many_arguments)]
    fn bind_var(
        &mut self,
        name: &str,
        ty: PyType,
        annotated: bool,
        decl_span: Span,
        ann_span: Option<Span>,
        is_param: bool,
        is_import: bool,
        const_seq_len: Option<(usize, Span)>,
    ) {
        let scope = self.cur_scope_mut();
        if let Some(existing) = scope.bindings.get_mut(name) {
            existing.mutated = true;
            existing.const_seq_len = None;
            if annotated {
                existing.ty = ty;
                existing.annotated = true;
                existing.ann_span = ann_span;
            } else if !existing.annotated {
                existing.ty = if existing.ty == ty { ty } else { PyType::Any };
            }
        } else {
            scope.bindings.insert(
                name.to_owned(),
                VarBinding {
                    ty,
                    annotated,
                    decl_span,
                    ann_span,
                    reads: 0,
                    is_param,
                    is_import,
                    const_seq_len,
                    mutated: false,
                },
            );
        }
    }

    fn mark_var_mutated(&mut self, name: &str) {
        for scope in self.scopes.iter_mut().rev() {
            if let Some(b) = scope.bindings.get_mut(name) {
                b.mutated = true;
                b.const_seq_len = None;
                return;
            }
        }
    }
}

// --- check_binop_types ---
impl<'a, 'b> ModuleChecker<'a, 'b> {
    fn check_binop_types(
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

    fn check_comprehension<T>(
        &mut self,
        generators: &[super::ast::Comprehension],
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

    fn check_fstring_part(&mut self, part: &FStringPart) {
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

    fn is_bound_in_user_scopes(&self, name: &str) -> bool {
        self.scopes.iter().any(|s| s.bindings.contains_key(name))
    }
}

// --- check_call_against_sig ---
impl<'a, 'b> ModuleChecker<'a, 'b> {
    fn check_call_against_sig(
        &mut self,
        sig: &FuncSig,
        call_span: &Span,
        pos_args: &[(PyType, Span)],
        kw_args: &[(Option<String>, PyType, Span)],
    ) {
        let mut bound: BTreeSet<String> = BTreeSet::new();
        let max_pos = sig.pos_params.len();

        if !sig.has_vararg && pos_args.len() > max_pos {
            self.emit_call_err(
                call_span,
                format!(
                    "`{}` takes at most {max_pos} positional argument(s), but {} were given",
                    sig.name,
                    pos_args.len()
                ),
                sig,
            );
        }

        for (idx, (aty, aspan)) in pos_args.iter().enumerate() {
            if let Some((pname, pty, _)) = sig.pos_params.get(idx) {
                bound.insert(pname.clone());
                if !self.proj.is_compatible(aty, pty) {
                    let mut diag = Diagnostic::user_source_with_span(
                        "E-PY-CALL-ARGS",
                        "type_check",
                        format!(
                            "argument `{pname}` to `{}` has incompatible type `{}`; expected `{}`",
                            sig.name,
                            aty.display(),
                            pty.display()
                        ),
                        SourceSpan {
                            file: self.pm.file.clone(),
                            start: aspan.start,
                            end: aspan.end,
                        },
                        format!("pass a value compatible with `{}`", pty.display()),
                    );
                    diag.expected = Some(Box::new(pty.display().into()));
                    diag.actual = Some(Box::new(aty.display().into()));
                    diag.related.push(RelatedSpan::new(
                        sig.file.clone(),
                        sig.span.start,
                        sig.span.end,
                        format!("function `{}` defined here", sig.name),
                    ));
                    self.proj.bag.push_boxed(diag);
                }
            }
        }

        for (kname_opt, kty, kspan) in kw_args {
            let Some(kname) = kname_opt else {
                continue;
            };
            if bound.contains(kname) {
                self.emit_call_err(
                    kspan,
                    format!("`{}` got multiple values for argument `{kname}`", sig.name),
                    sig,
                );
                continue;
            }
            if let Some((pos_idx, (_, pty, _))) = sig
                .pos_params
                .iter()
                .enumerate()
                .find(|(_, (pn, _, _))| pn == kname)
            {
                if pos_idx < sig.posonly_count && !sig.has_kwarg {
                    self.emit_call_err(
                        kspan,
                        format!(
                            "`{}` parameter `{kname}` is positional-only and cannot be passed by keyword",
                            sig.name
                        ),
                        sig,
                    );
                    continue;
                }
                bound.insert(kname.clone());
                if !self.proj.is_compatible(kty, pty) {
                    let mut diag = Diagnostic::user_source_with_span(
                        "E-PY-CALL-ARGS",
                        "type_check",
                        format!(
                            "keyword argument `{kname}` to `{}` has incompatible type `{}`; expected `{}`",
                            sig.name,
                            kty.display(),
                            pty.display()
                        ),
                        SourceSpan {
                            file: self.pm.file.clone(),
                            start: kspan.start,
                            end: kspan.end,
                        },
                        format!("pass a value compatible with `{}`", pty.display()),
                    );
                    diag.expected = Some(Box::new(pty.display().into()));
                    diag.actual = Some(Box::new(kty.display().into()));
                    diag.related.push(RelatedSpan::new(
                        sig.file.clone(),
                        sig.span.start,
                        sig.span.end,
                        format!("function `{}` defined here", sig.name),
                    ));
                    self.proj.bag.push_boxed(diag);
                }
            } else if let Some((_, pty, _)) =
                sig.kwonly_params.iter().find(|(pn, _, _)| pn == kname)
            {
                bound.insert(kname.clone());
                if !self.proj.is_compatible(kty, pty) {
                    let mut diag = Diagnostic::user_source_with_span(
                        "E-PY-CALL-ARGS",
                        "type_check",
                        format!(
                            "keyword-only argument `{kname}` to `{}` has incompatible type `{}`; expected `{}`",
                            sig.name,
                            kty.display(),
                            pty.display()
                        ),
                        SourceSpan {
                            file: self.pm.file.clone(),
                            start: kspan.start,
                            end: kspan.end,
                        },
                        format!("pass a value compatible with `{}`", pty.display()),
                    );
                    diag.expected = Some(Box::new(pty.display().into()));
                    diag.actual = Some(Box::new(kty.display().into()));
                    diag.related.push(RelatedSpan::new(
                        sig.file.clone(),
                        sig.span.start,
                        sig.span.end,
                        format!("function `{}` defined here", sig.name),
                    ));
                    self.proj.bag.push_boxed(diag);
                }
            } else if !sig.has_kwarg {
                self.emit_call_err(
                    kspan,
                    format!(
                        "`{}` got an unexpected keyword argument `{kname}`",
                        sig.name
                    ),
                    sig,
                );
            }
        }

        // Check missing required positional or keyword-only parameters
        for (pname, _, has_def) in sig.pos_params.iter().chain(&sig.kwonly_params) {
            if !*has_def && !bound.contains(pname) {
                self.emit_call_err(
                    call_span,
                    format!("`{}` missing required argument `{pname}`", sig.name),
                    sig,
                );
            }
        }
    }

    fn emit_call_err(&mut self, span: &Span, msg: String, sig: &FuncSig) {
        let mut diag = Diagnostic::user_source_with_span(
            "E-PY-CALL-ARGS",
            "type_check",
            msg,
            SourceSpan {
                file: self.pm.file.clone(),
                start: span.start,
                end: span.end,
            },
            format!("match the parameter list of `{}`", sig.name),
        );
        diag.related.push(RelatedSpan::new(
            sig.file.clone(),
            sig.span.start,
            sig.span.end,
            format!("function `{}` defined here", sig.name),
        ));
        self.proj.bag.push_boxed(diag);
    }
}

// --- check_expr ---
impl<'a, 'b> ModuleChecker<'a, 'b> {
    fn check_expr(&mut self, expr: &Expr) -> PyType {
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

// --- call ---
impl<'a, 'b> ModuleChecker<'a, 'b> {
    fn check_call(
        &mut self,
        expr: &Expr,
        func: &Expr,
        args: &[Expr],
        keywords: &[Keyword],
    ) -> PyType {
        // Check unsupported builtin calls (`eval`, `exec`, `compile`, `__import__`, `open`)
        if let ExprKind::Name(fname) = &func.kind {
            if UNSUPPORTED_BUILTINS.contains(&fname.as_str())
                && !self.is_bound_in_user_scopes(fname)
            {
                self.proj.push_unsupported(
                    &self.pm.file,
                    expr.span.clone(),
                    format!("builtin `{fname}()` is excluded from deterministic offline `py3/0.1`"),
                    "replace dynamic execution or host file IO with deterministic pure Python code",
                );
                for a in args {
                    self.check_expr(a);
                }
                for kw in keywords {
                    self.check_expr(&kw.value);
                }
                return PyType::Error;
            }
        }

        let _fty = self.check_expr(func);
        let mut arg_tys = Vec::with_capacity(args.len());
        let mut has_starred = false;
        for a in args {
            if matches!(a.kind, ExprKind::Starred(_)) {
                has_starred = true;
            }
            arg_tys.push((self.check_expr(a), a.span.clone()));
        }
        let mut kw_tys = Vec::with_capacity(keywords.len());
        let mut has_double_star = false;
        for kw in keywords {
            if kw.name.is_none() {
                has_double_star = true;
            }
            kw_tys.push((kw.name.clone(), self.check_expr(&kw.value), kw.span.clone()));
        }

        if let ExprKind::Name(fname) = &func.kind {
            // Check builtin return types for common constructors
            match fname.as_str() {
                "int" | "len" | "ord" | "hash" | "id" => return PyType::Int,
                "float" => return PyType::Float,
                "bool" | "isinstance" | "issubclass" | "callable" | "hasattr" | "any" | "all" => {
                    return PyType::Bool;
                }
                "str" | "repr" | "chr" | "hex" | "bin" | "oct" | "ascii" => {
                    return PyType::Str;
                }
                "bytes" => return PyType::Bytes,
                "list" => return PyType::List(Box::new(PyType::Any)),
                "dict" => {
                    return PyType::Dict(Box::new(PyType::Any), Box::new(PyType::Any));
                }
                "set" | "frozenset" => return PyType::Set(Box::new(PyType::Any)),
                "tuple" => return PyType::Tuple(vec![PyType::Any], true),
                _ => {}
            }
            // Look up known function signature in current module or imported funcs
            let sig_opt = self
                .proj
                .mod_funcs
                .get(&self.pm.module_id)
                .and_then(|m| m.get(fname))
                .cloned()
                .or_else(|| self.imported_funcs.get(fname).cloned());
            if let Some(sig) = sig_opt {
                if !sig.is_decorated && !has_starred && !has_double_star {
                    self.check_call_against_sig(&sig, &expr.span, &arg_tys, &kw_tys);
                }
                return if sig.is_generator {
                    PyType::Any
                } else {
                    sig.return_type
                };
            }
            if self.proj.classes.contains_key(fname) {
                return PyType::Class(fname.clone());
            }
        }
        PyType::Any
    }
}

// --- subscript ---
impl<'a, 'b> ModuleChecker<'a, 'b> {
    fn check_subscript(&mut self, value: &Expr, slice: &Expr) -> PyType {
        let vty = self.check_expr(value);
        let _sty = self.check_expr(slice);
        // Check compile-time constant bounds on known fixed-length literal sequences
        if !self.try_catches_exception(&["IndexError", "LookupError", "Exception", "BaseException"])
        {
            if let Some(idx) = eval_const_i64(slice) {
                if let Some((seq_len, def_span)) = self.known_const_seq_len(value) {
                    let len_i = seq_len as i64;
                    let adj = if idx < 0 { len_i + idx } else { idx };
                    if adj < 0 || adj >= len_i {
                        let mut diag = Diagnostic::user_source_with_span(
                            "E-PY-CONST-BOUNDS",
                            "type_check",
                            format!(
                                "constant index {idx} is out of bounds for sequence of length {seq_len}"
                            ),
                            SourceSpan {
                                file: self.pm.file.clone(),
                                start: slice.span.start,
                                end: slice.span.end,
                            },
                            format!("use an index in range [-{seq_len}, {seq_len})"),
                        );
                        diag.related.push(RelatedSpan::new(
                            self.pm.file.clone(),
                            def_span.start,
                            def_span.end,
                            format!("fixed-length literal sequence (len={seq_len}) defined here"),
                        ));
                        self.proj.bag.push_boxed(diag);
                    }
                }
            }
        }
        if matches!(slice.kind, ExprKind::Slice { .. }) {
            return vty;
        }
        match vty {
            PyType::List(t) => *t,
            PyType::Dict(_, v) => *v,
            PyType::Str => PyType::Str,
            PyType::Bytes => PyType::Int,
            PyType::Tuple(ts, false) => {
                if let Some(idx) = eval_const_i64(slice) {
                    let l = ts.len() as i64;
                    let adj = if idx < 0 { l + idx } else { idx };
                    if adj >= 0 && adj < l {
                        return ts[adj as usize].clone();
                    }
                }
                PyType::Any
            }
            PyType::Tuple(ts, true) => ts.first().cloned().unwrap_or(PyType::Any),
            _ => PyType::Any,
        }
    }
}

// --- check_funcdef ---
impl<'a, 'b> ModuleChecker<'a, 'b> {
    fn check_funcdef(&mut self, fd: &FunctionDef) {
        // Check decorators in enclosing scope
        let mut is_overload = false;
        for dec in &fd.decorators {
            self.check_expr(dec);
            if matches!(&dec.kind, ExprKind::Name(n) if n == "overload") {
                is_overload = true;
            }
        }
        // Check default expressions in enclosing scope + warn on mutable default literals
        for d in &fd.args.defaults {
            self.check_expr(d);
            self.check_mutable_default(d);
        }
        for d in fd.args.kw_defaults.iter().flatten() {
            self.check_expr(d);
            self.check_mutable_default(d);
        }

        // Bind function name in enclosing scope
        self.bind_var(
            &fd.name,
            PyType::Callable,
            false,
            fd.name_span.clone(),
            None,
            false,
            false,
            None,
        );
        // Mark nested functions as read if decorated or at module/class scope
        if self.scopes.len() <= 2 || !fd.decorators.is_empty() {
            if let Some(b) = self.cur_scope_mut().bindings.get_mut(&fd.name) {
                b.reads += 1;
            }
        }

        let mut tp_set = self.current_type_params();
        for tp in &fd.type_params {
            tp_set.insert(tp.name.clone());
        }
        let return_type = fd
            .returns
            .as_ref()
            .map(|e| self.proj.parse_type_expr(e, &tp_set))
            .unwrap_or(PyType::Any);
        let is_gen = stmts_contain_yield(&fd.body);

        let mut fn_scope = Scope {
            kind: ScopeKind::Function,
            bindings: BTreeMap::new(),
            globals: BTreeSet::new(),
            nonlocals: BTreeSet::new(),
            all_assigned: collect_assigned_in_func(&fd.body),
            type_params: fd.type_params.iter().map(|t| t.name.clone()).collect(),
        };

        let all_args: Vec<&super::ast::Arg> = fd
            .args
            .posonlyargs
            .iter()
            .chain(&fd.args.args)
            .chain(fd.args.vararg.iter())
            .chain(&fd.args.kwonlyargs)
            .chain(fd.args.kwarg.iter())
            .collect();

        for arg in all_args {
            if arg.name.is_empty() {
                continue;
            }
            let (ty, annotated, ann_span) = if let Some(ann) = &arg.annotation {
                (
                    self.proj.parse_type_expr(ann, &tp_set),
                    true,
                    Some(ann.span.clone()),
                )
            } else {
                (PyType::Any, false, None)
            };
            fn_scope.bindings.insert(
                arg.name.clone(),
                VarBinding {
                    ty,
                    annotated,
                    decl_span: arg.span.clone(),
                    ann_span,
                    reads: 0,
                    is_param: true,
                    is_import: false,
                    const_seq_len: None,
                    mutated: false,
                },
            );
        }

        self.scopes.push(fn_scope);
        self.func_stack.push(FuncContext {
            return_type: return_type.clone(),
            return_span: fd.returns.as_ref().map(|e| e.span.clone()),
            is_generator: is_gen,
            in_try_catches: Vec::new(),
        });

        self.check_stmt_list(&fd.body);

        // Missing return path check on annotated non-None, non-Any, non-generator, non-stub functions
        let is_stub = is_overload || self.in_class_protocol || is_stub_body(&fd.body);
        if !is_stub && !is_gen && !return_type.allows_none() && !stmts_always_terminate(&fd.body) {
            let end_pos = fd.body.last().map_or(fd.name_span.end, |s| s.span.end);
            let mut diag = Diagnostic::user_source_with_span(
                "E-PY-MISSING-RETURN",
                "type_check",
                format!(
                    "function `{}` declares return type `{}` but may exit without returning a value",
                    fd.name,
                    return_type.display()
                ),
                SourceSpan {
                    file: self.pm.file.clone(),
                    start: fd.name_span.start,
                    end: end_pos.max(fd.name_span.end),
                },
                "add a fallback `return` statement on all paths or widen the return annotation with `| None`",
            );
            if let Some(ret_e) = &fd.returns {
                diag.related.push(RelatedSpan::new(
                    self.pm.file.clone(),
                    ret_e.span.start,
                    ret_e.span.end,
                    format!("return type `{}` declared here", return_type.display()),
                ));
            }
            self.proj.bag.push_boxed(diag);
        }

        self.func_stack.pop();
        let finished = self.scopes.pop().expect("fn scope");

        if !is_stub {
            for (name, binding) in finished.bindings {
                if name.starts_with('_') || binding.reads > 0 {
                    continue;
                }
                if binding.is_param {
                    if name == "self" || name == "cls" {
                        continue;
                    }
                    // Exempt dunder method params like `__exit__(self, exc_type, exc_val, tb)`
                    if fd.name.starts_with("__") && fd.name.ends_with("__") {
                        continue;
                    }
                    self.proj.bag.push_boxed(Diagnostic::warning_with_span(
                        "W-PY-UNUSED-PARAM",
                        "type_check",
                        format!("unused parameter `{name}` in function `{}`", fd.name),
                        SourceSpan {
                            file: self.pm.file.clone(),
                            start: binding.decl_span.start,
                            end: binding.decl_span.end,
                        },
                        format!("prefix intentionally unused parameter with `_`: `_{name}`"),
                    ));
                } else if !binding.is_import {
                    self.proj.bag.push_boxed(Diagnostic::warning_with_span(
                        "W-PY-UNUSED-LOCAL",
                        "type_check",
                        format!("local variable `{name}` is assigned but never used"),
                        SourceSpan {
                            file: self.pm.file.clone(),
                            start: binding.decl_span.start,
                            end: binding.decl_span.end,
                        },
                        format!("remove the unused variable or rename it to `_{name}`"),
                    ));
                }
            }
        }
    }

    fn check_mutable_default(&mut self, expr: &Expr) {
        let is_mutable = match &expr.kind {
            ExprKind::List(_) | ExprKind::Dict { .. } | ExprKind::Set(_) => true,
            ExprKind::Call { func, .. } => matches!(
                &func.kind,
                ExprKind::Name(n) if matches!(n.as_str(), "list" | "dict" | "set")
            ),
            _ => false,
        };
        if is_mutable {
            self.proj.bag.push_boxed(Diagnostic::warning_with_span(
                "W-PY-DEFAULT-MUTABLE",
                "type_check",
                "mutable default argument literal is shared across calls",
                SourceSpan {
                    file: self.pm.file.clone(),
                    start: expr.span.start,
                    end: expr.span.end,
                },
                "use `None` as default and initialize a fresh container inside the function body",
            ));
        }
    }

    fn check_classdef(&mut self, cd: &ClassDef) {
        for dec in &cd.decorators {
            self.check_expr(dec);
        }
        for b in &cd.bases {
            self.check_expr(b);
        }
        for kw in &cd.keywords {
            if kw.name.as_deref() == Some("metaclass") {
                self.proj.push_unsupported(
                    &self.pm.file,
                    kw.span.clone(),
                    "custom `metaclass=` is outside deterministic `py3/0.1`",
                    "use standard class inheritance or `@dataclass` instead of custom metaclasses",
                );
            }
            self.check_expr(&kw.value);
        }
        self.bind_var(
            &cd.name,
            PyType::Class(cd.name.clone()),
            false,
            cd.name_span.clone(),
            None,
            false,
            false,
            None,
        );
        if let Some(b) = self.cur_scope_mut().bindings.get_mut(&cd.name) {
            b.reads += 1;
        }
        let prev_proto = self.in_class_protocol;
        self.in_class_protocol = cd.bases.iter().any(|b| base_expr_name(b) == "Protocol");

        let cls_scope = Scope {
            kind: ScopeKind::Class,
            bindings: BTreeMap::new(),
            globals: BTreeSet::new(),
            nonlocals: BTreeSet::new(),
            all_assigned: BTreeSet::new(),
            type_params: cd.type_params.iter().map(|t| t.name.clone()).collect(),
        };
        self.scopes.push(cls_scope);
        self.check_stmt_list(&cd.body);
        self.scopes.pop();
        self.in_class_protocol = prev_proto;
    }
}

// --- check_project_fn ---
pub fn check_project(
    modules: &BTreeMap<String, ParsedModule>,
    entry_module: &str,
    stdlib_enabled: bool,
    bag: &mut DiagnosticBag,
) -> CheckOutput {
    let mut checker = ProjectChecker {
        modules,
        entry_module,
        stdlib_enabled,
        bag,
        module_edges: BTreeMap::new(),
        needed_stdlib: BTreeSet::new(),
        resolved_imports: BTreeMap::new(),
        classes: BTreeMap::new(),
        mod_funcs: BTreeMap::new(),
        mod_exports: BTreeMap::new(),
    };
    seed_builtin_exception_table(&mut checker.classes);
    checker.resolve_all_imports();
    checker.detect_import_cycles();
    let import_order = checker.topo_sort_modules();
    checker.collect_module_declarations();
    checker.solve_all_mros();
    for mid in &import_order {
        if let Some(pm) = modules.get(mid) {
            checker.check_module(pm);
        }
    }
    CheckOutput {
        import_order,
        needed_stdlib: checker.needed_stdlib,
        classes: checker.classes,
        resolved_imports: checker.resolved_imports,
    }
}

pub fn resolve_relative_module(
    current_mod: &str,
    is_pkg_init: bool,
    level: usize,
    rel_module: Option<&str>,
) -> Option<String> {
    if level == 0 {
        return rel_module.map(ToOwned::to_owned);
    }
    let pkg_parts: Vec<&str> = if is_pkg_init {
        if current_mod.is_empty() {
            Vec::new()
        } else {
            current_mod.split('.').collect()
        }
    } else {
        let mut parts: Vec<&str> = current_mod.split('.').collect();
        parts.pop();
        parts
    };
    let up = level - 1;
    if up > pkg_parts.len() {
        return None;
    }
    let mut base: Vec<&str> = pkg_parts[..pkg_parts.len() - up].to_vec();
    if let Some(rm) = rel_module {
        if !rm.is_empty() {
            base.extend(rm.split('.'));
        }
    }
    Some(base.join("."))
}

struct ProjectChecker<'a> {
    modules: &'a BTreeMap<String, ParsedModule>,
    entry_module: &'a str,
    stdlib_enabled: bool,
    bag: &'a mut DiagnosticBag,
    module_edges: BTreeMap<String, Vec<(String, String, Span)>>,
    needed_stdlib: BTreeSet<String>,
    resolved_imports: BTreeMap<String, BTreeMap<String, String>>,
    classes: BTreeMap<String, ClassMeta>,
    mod_funcs: BTreeMap<String, BTreeMap<String, FuncSig>>,
    mod_exports: BTreeMap<String, BTreeSet<String>>,
}

impl<'a> ProjectChecker<'a> {
    fn resolve_all_imports(&mut self) {
        let mod_ids: Vec<String> = self.modules.keys().cloned().collect();
        for mid in mod_ids {
            self.module_edges.entry(mid.clone()).or_default();
            let pm = &self.modules[&mid];
            let is_entry = mid == self.entry_module;
            self.scan_stmt_imports(
                &pm.module_id,
                &pm.file,
                pm.is_pkg_init,
                is_entry,
                false,
                &pm.ast.body,
            );
        }
        // Transitive stdlib closure (e.g. if stdlib module imports another stdlib module)
        if self.needed_stdlib.contains("functools") {
            self.needed_stdlib.insert("operator".to_owned());
        }
    }

    fn scan_stmt_imports(
        &mut self,
        mod_id: &str,
        file: &str,
        is_pkg_init: bool,
        is_entry: bool,
        defer_edge: bool,
        stmts: &[Stmt],
    ) {
        for stmt in stmts {
            match &stmt.kind {
                StmtKind::Import(aliases) => {
                    for alias in aliases {
                        self.record_import_target_ex(
                            mod_id,
                            file,
                            &alias.name,
                            &alias.span,
                            defer_edge,
                        );
                    }
                }
                StmtKind::ImportFrom {
                    level,
                    module,
                    names,
                } => {
                    let Some(target) =
                        resolve_relative_module(mod_id, is_pkg_init, *level, module.as_deref())
                    else {
                        self.push_import_not_found(
                            file,
                            stmt.span.clone(),
                            "attempted relative import beyond top-level package",
                        );
                        continue;
                    };
                    if target.is_empty() {
                        // `from . import submod`
                        for alias in names {
                            if alias.name == "*" {
                                continue;
                            }
                            self.record_import_target_ex(
                                mod_id,
                                file,
                                &alias.name,
                                &alias.span,
                                defer_edge,
                            );
                        }
                    } else if self.modules.contains_key(&target)
                        || (self.stdlib_enabled && is_virtual_py3_stdlib(&target))
                        || is_unsupported_host_py3_module(&target)
                    {
                        self.record_import_target_ex(mod_id, file, &target, &stmt.span, defer_edge);
                        // Also check if `from pkg import submod` refers to a submodule
                        for alias in names {
                            let sub = format!("{target}.{}", alias.name);
                            if self.modules.contains_key(&sub) {
                                self.record_import_target_ex(
                                    mod_id,
                                    file,
                                    &sub,
                                    &alias.span,
                                    defer_edge,
                                );
                            }
                        }
                    } else {
                        // Maybe `from pkg import submod` where pkg itself has no __init__.py
                        let mut any_sub = false;
                        for alias in names {
                            let sub = format!("{target}.{}", alias.name);
                            if self.modules.contains_key(&sub)
                                || (self.stdlib_enabled && is_virtual_py3_stdlib(&sub))
                            {
                                any_sub = true;
                                self.record_import_target_ex(
                                    mod_id,
                                    file,
                                    &sub,
                                    &alias.span,
                                    defer_edge,
                                );
                            }
                        }
                        if !any_sub {
                            self.record_import_target_ex(
                                mod_id, file, &target, &stmt.span, defer_edge,
                            );
                        }
                    }
                }
                StmtKind::If { test, body, orelse } => {
                    if is_type_checking_guard(test) || (!is_entry && is_main_name_guard(test)) {
                        self.scan_stmt_imports(
                            mod_id,
                            file,
                            is_pkg_init,
                            is_entry,
                            defer_edge,
                            orelse,
                        );
                    } else {
                        self.scan_stmt_imports(
                            mod_id,
                            file,
                            is_pkg_init,
                            is_entry,
                            defer_edge,
                            body,
                        );
                        self.scan_stmt_imports(
                            mod_id,
                            file,
                            is_pkg_init,
                            is_entry,
                            defer_edge,
                            orelse,
                        );
                    }
                }
                StmtKind::FunctionDef(fd) => {
                    self.scan_stmt_imports(mod_id, file, is_pkg_init, is_entry, true, &fd.body);
                    self.scan_stmt_imports(mod_id, file, is_pkg_init, is_entry, true, &fd.body);
                }
                StmtKind::ClassDef(cd) => {
                    self.scan_stmt_imports(
                        mod_id,
                        file,
                        is_pkg_init,
                        is_entry,
                        defer_edge,
                        &cd.body,
                    );
                }
                StmtKind::For { body, orelse, .. } | StmtKind::While { body, orelse, .. } => {
                    self.scan_stmt_imports(mod_id, file, is_pkg_init, is_entry, defer_edge, body);
                    self.scan_stmt_imports(mod_id, file, is_pkg_init, is_entry, defer_edge, orelse);
                }
                StmtKind::With { body, .. } => {
                    self.scan_stmt_imports(mod_id, file, is_pkg_init, is_entry, defer_edge, body);
                }
                StmtKind::Try {
                    body,
                    handlers,
                    orelse,
                    finalbody,
                } => {
                    self.scan_stmt_imports(mod_id, file, is_pkg_init, is_entry, defer_edge, body);
                    for h in handlers {
                        self.scan_stmt_imports(
                            mod_id,
                            file,
                            is_pkg_init,
                            is_entry,
                            defer_edge,
                            &h.body,
                        );
                    }
                    self.scan_stmt_imports(mod_id, file, is_pkg_init, is_entry, defer_edge, orelse);
                    self.scan_stmt_imports(
                        mod_id,
                        file,
                        is_pkg_init,
                        is_entry,
                        defer_edge,
                        finalbody,
                    );
                }
                _ => {}
            }
        }
    }
}

// --- check_stmt ---
impl<'a, 'b> ModuleChecker<'a, 'b> {
    fn check_stmt(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::Pass | StmtKind::Break | StmtKind::Continue => {}
            StmtKind::Expr(e) => {
                self.check_expr(e);
            }
            StmtKind::Global(names) => {
                for (n, _) in names {
                    self.cur_scope_mut().globals.insert(n.clone());
                }
            }
            StmtKind::Nonlocal(names) => self.check_nonlocal(names),
            StmtKind::Import(aliases) => {
                for a in aliases {
                    let bound = a
                        .asname
                        .clone()
                        .unwrap_or_else(|| a.name.split('.').next().unwrap_or(&a.name).to_owned());
                    let is_exempt = a.name == "__future__"
                        || self.pm.is_pkg_init
                        || self.all_exports.contains(&bound);
                    self.bind_var(
                        &bound,
                        PyType::Any,
                        false,
                        a.span.clone(),
                        None,
                        false,
                        !is_exempt,
                        None,
                    );
                }
            }
            StmtKind::ImportFrom {
                level,
                module,
                names,
            } => self.check_import_from(level, module, names),
            StmtKind::TypeAlias {
                name, name_span, ..
            } => {
                self.bind_var(
                    name,
                    PyType::Any,
                    false,
                    name_span.clone(),
                    None,
                    false,
                    false,
                    None,
                );
            }
            StmtKind::Assign { targets, value } => {
                let val_ty = self.check_expr(value);
                let seq_len = literal_seq_len(value);
                for t in targets {
                    self.check_assign_target(t, &val_ty, &value.span, seq_len.clone());
                }
            }
            StmtKind::AnnAssign {
                target,
                annotation,
                value,
            } => {
                let tps = self.current_type_params();
                let ann_ty = self.proj.parse_type_expr(annotation, &tps);
                if let Some(val) = value {
                    let val_ty = self.check_expr(val);
                    self.check_annotated_value(&val_ty, val, &ann_ty, &annotation.span);
                    let seq_len = literal_seq_len(val);
                    if let ExprKind::Name(name) = &target.kind {
                        self.bind_var(
                            name,
                            ann_ty,
                            true,
                            target.span.clone(),
                            Some(annotation.span.clone()),
                            false,
                            false,
                            seq_len,
                        );
                    } else {
                        self.check_assign_target(target, &ann_ty, &val.span, seq_len);
                    }
                } else if let ExprKind::Name(name) = &target.kind {
                    self.bind_var(
                        name,
                        ann_ty,
                        true,
                        target.span.clone(),
                        Some(annotation.span.clone()),
                        false,
                        false,
                        None,
                    );
                }
            }
            StmtKind::AugAssign { target, op, value } => {
                let lhs_ty = self.check_expr(target);
                let rhs_ty = self.check_expr(value);
                let _ = self.check_binop_types(*op, &lhs_ty, &rhs_ty, &stmt.span, value);
                if let ExprKind::Name(n) = &target.kind {
                    self.mark_var_mutated(n);
                }
            }
            StmtKind::Delete(targets) => {
                for t in targets {
                    match &t.kind {
                        ExprKind::Subscript { value, slice } => {
                            self.check_expr(value);
                            self.check_expr(slice);
                            if let ExprKind::Name(n) = &value.kind {
                                self.mark_var_mutated(n);
                            }
                        }
                        ExprKind::Attribute { value, .. } => {
                            self.check_expr(value);
                        }
                        ExprKind::Name(_) => {}
                        _ => {
                            self.check_expr(t);
                        }
                    }
                }
            }
            StmtKind::Return(opt_val) => self.check_return(stmt, opt_val),
            StmtKind::Raise { exc, cause } => {
                if let Some(e) = exc {
                    self.check_expr(e);
                }
                if let Some(c) = cause {
                    self.check_expr(c);
                }
            }
            StmtKind::Assert { test, msg } => {
                self.check_expr(test);
                if let Some(m) = msg {
                    self.check_expr(m);
                }
            }
            StmtKind::If { test, body, orelse } => {
                if is_type_checking_guard(test) {
                    // Only check runtime else branch; TYPE_CHECKING is False at runtime
                    self.check_stmt_list(orelse);
                    return;
                }
                if !self.is_entry && is_main_name_guard(test) {
                    self.check_stmt_list(orelse);
                    return;
                }
                self.check_expr(test);
                if let Some(c) = eval_const_bool(test) {
                    self.proj.bag.push_boxed(Diagnostic::warning_with_span(
                        "W-PY-CONST-CONDITION",
                        "type_check",
                        format!(
                            "`if` condition is always `{}`",
                            if c { "True" } else { "False" }
                        ),
                        SourceSpan {
                            file: self.pm.file.clone(),
                            start: test.span.start,
                            end: test.span.end,
                        },
                        "simplify or remove the constant branch condition",
                    ));
                }
                self.check_stmt_list(body);
                self.check_stmt_list(orelse);
            }
            StmtKind::While { test, body, orelse } => {
                self.check_expr(test);
                if let Some(false) = eval_const_bool(test) {
                    self.proj.bag.push_boxed(Diagnostic::warning_with_span(
                        "W-PY-CONST-CONDITION",
                        "type_check",
                        "`while` condition is always `False`",
                        SourceSpan {
                            file: self.pm.file.clone(),
                            start: test.span.start,
                            end: test.span.end,
                        },
                        "remove the dead `while False:` loop",
                    ));
                }
                self.check_stmt_list(body);
                self.check_stmt_list(orelse);
            }
            StmtKind::For {
                target,
                iter,
                body,
                orelse,
            } => {
                let iter_ty = self.check_expr(iter);
                let elem_ty = iter_elem_type(&iter_ty);
                self.check_assign_target(target, &elem_ty, &iter.span, None);
                self.check_stmt_list(body);
                self.check_stmt_list(orelse);
            }
            StmtKind::With { items, body } => {
                for item in items {
                    self.check_expr(&item.context_expr);
                    if let Some(var) = &item.optional_vars {
                        self.check_assign_target(var, &PyType::Any, &item.context_expr.span, None);
                    }
                }
                self.check_stmt_list(body);
            }
            StmtKind::Try {
                body,
                handlers,
                orelse,
                finalbody,
            } => {
                let mut caught = BTreeSet::new();
                for h in handlers {
                    match &h.typ {
                        None => {
                            caught.insert("*".to_owned());
                        }
                        Some(t) => collect_exc_names(t, &mut caught),
                    }
                }
                let pushed = if let Some(fc) = self.func_stack.last_mut() {
                    fc.in_try_catches.push(caught.clone());
                    true
                } else {
                    // Module-level try
                    self.func_stack.push(FuncContext {
                        return_type: PyType::Any,
                        return_span: None,
                        is_generator: false,
                        in_try_catches: vec![caught],
                    });
                    false
                };
                self.check_stmt_list(body);
                if pushed {
                    if let Some(fc) = self.func_stack.last_mut() {
                        fc.in_try_catches.pop();
                    }
                } else {
                    self.func_stack.pop();
                }
                for h in handlers {
                    if let Some(t) = &h.typ {
                        self.check_expr(t);
                    }
                    if let Some((ename, esp)) = &h.name {
                        self.bind_var(
                            ename,
                            PyType::Any,
                            false,
                            esp.clone(),
                            None,
                            false,
                            false,
                            None,
                        );
                        // Exception variable binding may be intentionally unused in logging/rethrow
                        if let Some(b) = self.cur_scope_mut().bindings.get_mut(ename) {
                            b.reads += 1;
                        }
                    }
                    self.check_stmt_list(&h.body);
                }
                self.check_stmt_list(orelse);
                self.check_stmt_list(finalbody);
            }
            StmtKind::FunctionDef(fd) => self.check_funcdef(fd),
            StmtKind::ClassDef(cd) => self.check_classdef(cd),
        }
    }
}

// --- import_from ---
impl<'a, 'b> ModuleChecker<'a, 'b> {
    fn check_import_from(&mut self, level: &usize, module: &Option<String>, names: &[Alias]) {
        let is_future = *level == 0 && module.as_deref() == Some("__future__");
        let resolved_mod = resolve_relative_module(
            &self.pm.module_id,
            self.pm.is_pkg_init,
            *level,
            module.as_deref(),
        );
        for a in names {
            if a.name == "*" {
                if let Some(ref target) = resolved_mod {
                    if let Some(exps) = self.proj.mod_exports.get(target).cloned() {
                        for sym in exps {
                            if !sym.starts_with('_') {
                                self.bind_var(
                                    &sym,
                                    PyType::Any,
                                    false,
                                    a.span.clone(),
                                    None,
                                    false,
                                    false,
                                    None,
                                );
                            }
                        }
                    }
                }
                continue;
            }
            let bound = a.asname.clone().unwrap_or_else(|| a.name.clone());
            let is_exempt = is_future || self.pm.is_pkg_init || self.all_exports.contains(&bound);
            let mut sym_ty = PyType::Any;
            if let Some(ref target) = resolved_mod {
                if let Some(sig) = self
                    .proj
                    .mod_funcs
                    .get(target)
                    .and_then(|m| m.get(&a.name))
                    .cloned()
                {
                    self.imported_funcs.insert(bound.clone(), sig);
                    sym_ty = PyType::Callable;
                }
            }
            self.bind_var(
                &bound,
                sym_ty,
                false,
                a.span.clone(),
                None,
                false,
                !is_exempt,
                None,
            );
        }
    }
}

// --- nonlocal ---
impl<'a, 'b> ModuleChecker<'a, 'b> {
    fn check_nonlocal(&mut self, names: &[(String, Span)]) {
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

// --- return_stmt ---
impl<'a, 'b> ModuleChecker<'a, 'b> {
    fn check_return(&mut self, stmt: &Stmt, opt_val: &Option<Expr>) {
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

// --- collect_assigned_in_func_fn ---
fn collect_assigned_in_func(stmts: &[Stmt]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for s in stmts {
        match &s.kind {
            StmtKind::Assign { targets, .. } => {
                for t in targets {
                    collect_target_names(t, &mut out);
                }
            }
            StmtKind::AnnAssign { target, .. } | StmtKind::AugAssign { target, .. } => {
                collect_target_names(target, &mut out);
            }
            StmtKind::FunctionDef(fd) => {
                out.insert(fd.name.clone());
            }
            StmtKind::ClassDef(cd) => {
                out.insert(cd.name.clone());
            }
            StmtKind::Import(aliases) => {
                for a in aliases {
                    out.insert(
                        a.asname.clone().unwrap_or_else(|| {
                            a.name.split('.').next().unwrap_or(&a.name).to_owned()
                        }),
                    );
                }
            }
            StmtKind::ImportFrom { names, .. } => {
                for a in names {
                    if a.name != "*" {
                        out.insert(a.asname.clone().unwrap_or_else(|| a.name.clone()));
                    }
                }
            }
            StmtKind::For {
                target,
                body,
                orelse,
                ..
            } => {
                collect_target_names(target, &mut out);
                out.extend(collect_assigned_in_func(body));
                out.extend(collect_assigned_in_func(orelse));
            }
            StmtKind::If { body, orelse, .. } | StmtKind::While { body, orelse, .. } => {
                out.extend(collect_assigned_in_func(body));
                out.extend(collect_assigned_in_func(orelse));
            }
            StmtKind::With { items, body } => {
                for it in items {
                    if let Some(v) = &it.optional_vars {
                        collect_target_names(v, &mut out);
                    }
                }
                out.extend(collect_assigned_in_func(body));
            }
            StmtKind::Try {
                body,
                handlers,
                orelse,
                finalbody,
            } => {
                out.extend(collect_assigned_in_func(body));
                for h in handlers {
                    if let Some((n, _)) = &h.name {
                        out.insert(n.clone());
                    }
                    out.extend(collect_assigned_in_func(&h.body));
                }
                out.extend(collect_assigned_in_func(orelse));
                out.extend(collect_assigned_in_func(finalbody));
            }
            _ => {}
        }
    }
    out
}

pub fn stmts_contain_yield(stmts: &[Stmt]) -> bool {
    for s in stmts {
        match &s.kind {
            StmtKind::FunctionDef(_) | StmtKind::ClassDef(_) => {}
            StmtKind::Expr(e) | StmtKind::Return(Some(e)) => {
                if expr_contains_yield(e) {
                    return true;
                }
            }
            StmtKind::Assign { value, .. } | StmtKind::AugAssign { value, .. } => {
                if expr_contains_yield(value) {
                    return true;
                }
            }
            StmtKind::AnnAssign { value: Some(v), .. } => {
                if expr_contains_yield(v) {
                    return true;
                }
            }
            StmtKind::If { test, body, orelse } | StmtKind::While { test, body, orelse } => {
                if expr_contains_yield(test)
                    || stmts_contain_yield(body)
                    || stmts_contain_yield(orelse)
                {
                    return true;
                }
            }
            StmtKind::For {
                iter, body, orelse, ..
            } => {
                if expr_contains_yield(iter)
                    || stmts_contain_yield(body)
                    || stmts_contain_yield(orelse)
                {
                    return true;
                }
            }
            StmtKind::With { items, body } => {
                if items.iter().any(|i| expr_contains_yield(&i.context_expr))
                    || stmts_contain_yield(body)
                {
                    return true;
                }
            }
            StmtKind::Try {
                body,
                handlers,
                orelse,
                finalbody,
            } if (stmts_contain_yield(body)
                || handlers.iter().any(|h| stmts_contain_yield(&h.body))
                || stmts_contain_yield(orelse)
                || stmts_contain_yield(finalbody)) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

fn expr_contains_yield(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Yield(_) | ExprKind::YieldFrom(_) => true,
        ExprKind::Lambda { .. }
        | ExprKind::GeneratorExp { .. }
        | ExprKind::ListComp { .. }
        | ExprKind::SetComp { .. }
        | ExprKind::DictComp { .. } => false,
        ExprKind::BoolOp { values, .. } => values.iter().any(expr_contains_yield),
        ExprKind::NamedExpr { value, .. }
        | ExprKind::UnaryOp { operand: value, .. }
        | ExprKind::Starred(value)
        | ExprKind::Attribute { value, .. } => expr_contains_yield(value),
        ExprKind::BinOp { left, right, .. } => {
            expr_contains_yield(left) || expr_contains_yield(right)
        }
        ExprKind::IfExp { test, body, orelse } => {
            expr_contains_yield(test) || expr_contains_yield(body) || expr_contains_yield(orelse)
        }
        ExprKind::Compare {
            left, comparators, ..
        } => expr_contains_yield(left) || comparators.iter().any(expr_contains_yield),
        ExprKind::Call {
            func,
            args,
            keywords,
        } => {
            expr_contains_yield(func)
                || args.iter().any(expr_contains_yield)
                || keywords.iter().any(|k| expr_contains_yield(&k.value))
        }
        ExprKind::List(es) | ExprKind::Tuple(es) | ExprKind::Set(es) => {
            es.iter().any(expr_contains_yield)
        }
        ExprKind::Dict { keys, values } => {
            keys.iter().flatten().any(expr_contains_yield) || values.iter().any(expr_contains_yield)
        }
        ExprKind::Subscript { value, slice } => {
            expr_contains_yield(value) || expr_contains_yield(slice)
        }
        _ => false,
    }
}

fn is_stub_body(stmts: &[Stmt]) -> bool {
    if stmts.is_empty() {
        return true;
    }
    stmts.iter().all(|s| match &s.kind {
        StmtKind::Pass => true,
        StmtKind::Expr(e) => matches!(
            e.kind,
            ExprKind::Constant(Constant::Ellipsis | Constant::Str(_))
        ),
        StmtKind::Raise { exc: Some(e), .. } => matches!(
            &e.kind,
            ExprKind::Name(n) if n == "NotImplementedError"
        ) || matches!(
            &e.kind,
            ExprKind::Call { func, .. } if matches!(&func.kind, ExprKind::Name(n) if n == "NotImplementedError")
        ),
        _ => false,
    })
}

fn stmts_always_terminate(stmts: &[Stmt]) -> bool {
    stmts.iter().any(stmt_always_terminates)
}

fn stmt_always_terminates(stmt: &Stmt) -> bool {
    match &stmt.kind {
        StmtKind::Return(_) | StmtKind::Raise { .. } | StmtKind::Break | StmtKind::Continue => true,
        StmtKind::If { test, body, orelse } => match eval_const_bool(test) {
            Some(true) => stmts_always_terminate(body),
            Some(false) => stmts_always_terminate(orelse),
            None => {
                !orelse.is_empty() && stmts_always_terminate(body) && stmts_always_terminate(orelse)
            }
        },
        StmtKind::While { test, body, .. } => {
            eval_const_bool(test) == Some(true) && !stmts_contain_break(body)
        }
        StmtKind::With { body, .. } => stmts_always_terminate(body),
        StmtKind::Try {
            body,
            handlers,
            orelse,
            finalbody,
        } => {
            if stmts_always_terminate(finalbody) {
                return true;
            }
            let body_or_else = stmts_always_terminate(body) || stmts_always_terminate(orelse);
            body_or_else && handlers.iter().all(|h| stmts_always_terminate(&h.body))
        }
        _ => false,
    }
}

fn stmts_contain_break(stmts: &[Stmt]) -> bool {
    for s in stmts {
        match &s.kind {
            StmtKind::Break => return true,
            StmtKind::For { .. }
            | StmtKind::While { .. }
            | StmtKind::FunctionDef(_)
            | StmtKind::ClassDef(_) => {}
            StmtKind::If { body, orelse, .. } => {
                if stmts_contain_break(body) || stmts_contain_break(orelse) {
                    return true;
                }
            }
            StmtKind::With { body, .. } => {
                if stmts_contain_break(body) {
                    return true;
                }
            }
            StmtKind::Try {
                body,
                handlers,
                orelse,
                finalbody,
            } if (stmts_contain_break(body)
                || handlers.iter().any(|h| stmts_contain_break(&h.body))
                || stmts_contain_break(orelse)
                || stmts_contain_break(finalbody)) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

// --- collect_class_meta ---
impl<'a> ProjectChecker<'a> {
    fn collect_class_meta(&self, module_id: &str, file: &str, cd: &ClassDef) -> ClassMeta {
        let mut bases = Vec::new();
        let mut is_protocol = false;
        for b in &cd.bases {
            let bname = base_expr_name(b);
            if bname == "Protocol" {
                is_protocol = true;
            }
            if !bname.is_empty() {
                bases.push(bname);
            }
        }
        if bases.is_empty() {
            bases.push("object".to_owned());
        }
        let mut tp_set: BTreeSet<String> = cd.type_params.iter().map(|t| t.name.clone()).collect();
        let mut fields = BTreeMap::new();
        let mut methods = BTreeMap::new();
        for stmt in &cd.body {
            match &stmt.kind {
                StmtKind::AnnAssign {
                    target, annotation, ..
                } => {
                    if let ExprKind::Name(fname) = &target.kind {
                        fields.insert(fname.clone(), self.parse_type_expr(annotation, &tp_set));
                    }
                }
                StmtKind::FunctionDef(fd) => {
                    for tp in &fd.type_params {
                        tp_set.insert(tp.name.clone());
                    }
                    let sig = self.build_func_sig(file, fd, &tp_set);
                    methods.insert(fd.name.clone(), sig);
                }
                _ => {}
            }
        }
        ClassMeta {
            qualname: cd.name.clone(),
            module_id: module_id.to_owned(),
            file: file.to_owned(),
            span: cd.name_span.clone(),
            bases,
            mro: Vec::new(),
            fields,
            methods,
            is_protocol,
        }
    }

    fn solve_all_mros(&mut self) {
        let names: Vec<String> = self
            .classes
            .iter()
            .filter(|(_, c)| c.module_id != "builtins" && !c.qualname.contains('.'))
            .map(|(k, _)| k.clone())
            .collect();
        let mut resolved: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (k, c) in &self.classes {
            if !c.mro.is_empty() {
                resolved.insert(k.clone(), c.mro.clone());
            }
        }
        let mut visiting = BTreeSet::new();
        for name in &names {
            if !resolved.contains_key(name) {
                self.compute_c3_mro(name, &mut resolved, &mut visiting);
            }
        }
        for (name, mro) in resolved {
            if let Some(c) = self.classes.get_mut(&name) {
                c.mro = mro.clone();
                let full = format!("{}.{}", c.module_id, c.qualname);
                if let Some(fc) = self.classes.get_mut(&full) {
                    fc.mro = mro;
                }
            }
        }
    }

    fn compute_c3_mro(
        &mut self,
        name: &str,
        resolved: &mut BTreeMap<String, Vec<String>>,
        visiting: &mut BTreeSet<String>,
    ) -> Option<Vec<String>> {
        if let Some(existing) = resolved.get(name) {
            return Some(existing.clone());
        }
        let Some(cls) = self.classes.get(name).cloned() else {
            return Some(vec![name.to_owned(), "object".to_owned()]);
        };
        if !visiting.insert(name.to_owned()) {
            let diag = Diagnostic::user_source_with_span(
                "E-PY-MRO-INCONSISTENT",
                "type_check",
                format!("cyclic inheritance hierarchy involving class `{name}`"),
                SourceSpan {
                    file: cls.file.clone(),
                    start: cls.span.start,
                    end: cls.span.end,
                },
                "remove the circular base class inheritance",
            );
            self.bag.push_boxed(diag);
            return None;
        }

        let mut seqs: Vec<Vec<String>> = Vec::new();
        for base in &cls.bases {
            if let Some(bmro) = self.compute_c3_mro(base, resolved, visiting) {
                seqs.push(bmro);
            } else {
                visiting.remove(name);
                return None;
            }
        }
        seqs.push(cls.bases.clone());

        let mut out = vec![name.to_owned()];
        loop {
            seqs.retain(|s| !s.is_empty());
            if seqs.is_empty() {
                break;
            }
            let mut chosen: Option<String> = None;
            for seq in &seqs {
                let cand = &seq[0];
                let in_any_tail = seqs.iter().any(|s| s[1..].iter().any(|x| x == cand));
                if !in_any_tail {
                    chosen = Some(cand.clone());
                    break;
                }
            }
            if let Some(head) = chosen {
                if !out.contains(&head) {
                    out.push(head.clone());
                }
                for seq in &mut seqs {
                    if seq.first().is_some_and(|h| h == &head) {
                        seq.remove(0);
                    }
                }
            } else {
                let mut diag = Diagnostic::user_source_with_span(
                    "E-PY-MRO-INCONSISTENT",
                    "type_check",
                    format!(
                        "cannot create a consistent method resolution order (MRO) for class `{name}` with bases ({})",
                        cls.bases.join(", ")
                    ),
                    SourceSpan {
                        file: cls.file.clone(),
                        start: cls.span.start,
                        end: cls.span.end,
                    },
                    "reorder base classes so ancestor precedence is consistent across all parents",
                );
                for b in &cls.bases {
                    if let Some(bc) = self.classes.get(b) {
                        if bc.file != "<builtins>" {
                            diag.related.push(RelatedSpan::new(
                                bc.file.clone(),
                                bc.span.start,
                                bc.span.end,
                                format!("conflicting base class `{b}` defined here"),
                            ));
                        }
                    }
                }
                self.bag.push_boxed(diag);
                visiting.remove(name);
                return None;
            }
        }
        visiting.remove(name);
        resolved.insert(name.to_owned(), out.clone());
        Some(out)
    }

    fn build_func_sig(
        &self,
        file: &str,
        fd: &FunctionDef,
        outer_tps: &BTreeSet<String>,
    ) -> FuncSig {
        let mut tps = outer_tps.clone();
        for tp in &fd.type_params {
            tps.insert(tp.name.clone());
        }
        let total_pos = fd.args.positional_count();
        let def_start = total_pos.saturating_sub(fd.args.defaults.len());
        let mut pos_params = Vec::new();
        for (idx, a) in fd.args.all_positional().enumerate() {
            let ty = a
                .annotation
                .as_ref()
                .map(|e| self.parse_type_expr(e, &tps))
                .unwrap_or(PyType::Any);
            pos_params.push((a.name.clone(), ty, idx >= def_start));
        }
        let mut kwonly_params = Vec::new();
        for (a, d) in fd.args.kwonlyargs.iter().zip(&fd.args.kw_defaults) {
            let ty = a
                .annotation
                .as_ref()
                .map(|e| self.parse_type_expr(e, &tps))
                .unwrap_or(PyType::Any);
            kwonly_params.push((a.name.clone(), ty, d.is_some()));
        }
        let return_type = fd
            .returns
            .as_ref()
            .map(|e| self.parse_type_expr(e, &tps))
            .unwrap_or(PyType::Any);
        FuncSig {
            name: fd.name.clone(),
            file: file.to_owned(),
            span: fd.name_span.clone(),
            posonly_count: fd.args.posonlyargs.len(),
            pos_params,
            kwonly_params,
            has_vararg: fd.args.vararg.is_some(),
            has_kwarg: fd.args.kwarg.is_some(),
            return_type,
            is_decorated: !fd.decorators.is_empty(),
            is_generator: stmts_contain_yield(&fd.body),
        }
    }
}

// --- known_const_seq_len ---
impl<'a, 'b> ModuleChecker<'a, 'b> {
    fn known_const_seq_len(&self, expr: &Expr) -> Option<(usize, Span)> {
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

    fn infer_expr_quick(&self, expr: &Expr) -> PyType {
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

    fn emit_unused_imports_warning(&mut self) {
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

fn make_union(a: PyType, b: PyType) -> PyType {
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

fn iter_elem_type(iter_ty: &PyType) -> PyType {
    match iter_ty {
        PyType::List(t) | PyType::Set(t) => (**t).clone(),
        PyType::Dict(k, _) => (**k).clone(),
        PyType::Str => PyType::Str,
        PyType::Bytes => PyType::Int,
        PyType::Tuple(ts, true) => ts.first().cloned().unwrap_or(PyType::Any),
        _ => PyType::Any,
    }
}

fn literal_seq_len(expr: &Expr) -> Option<(usize, Span)> {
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

fn eval_const_i64(expr: &Expr) -> Option<i64> {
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

fn is_const_zero(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Constant(Constant::Int(s)) => s == "0",
        ExprKind::Constant(Constant::Float(f)) => *f == 0.0,
        ExprKind::Constant(Constant::Bool(false)) => true,
        _ => false,
    }
}

fn eval_const_bool(expr: &Expr) -> Option<bool> {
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

fn base_expr_name(expr: &Expr) -> String {
    match &expr.kind {
        ExprKind::Name(n) => n.clone(),
        ExprKind::Attribute { attr, .. } => attr.clone(),
        ExprKind::Subscript { value, .. } => base_expr_name(value),
        _ => String::new(),
    }
}

fn collect_exc_names(expr: &Expr, out: &mut BTreeSet<String>) {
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

fn collect_target_names(expr: &Expr, out: &mut BTreeSet<String>) {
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

// --- parse_type_expr ---
impl<'a> ProjectChecker<'a> {
    fn parse_type_expr(&self, expr: &Expr, type_params: &BTreeSet<String>) -> PyType {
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

    fn is_compatible(&self, actual: &PyType, expected: &PyType) -> bool {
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

    fn check_module(&mut self, pm: &ParsedModule) {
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

struct ModuleChecker<'a, 'b> {
    proj: &'a mut ProjectChecker<'b>,
    pm: &'a ParsedModule,
    is_entry: bool,
    scopes: Vec<Scope>,
    func_stack: Vec<FuncContext>,
    in_class_protocol: bool,
    all_exports: BTreeSet<String>,
    imported_funcs: BTreeMap<String, FuncSig>,
}

impl<'a, 'b> ModuleChecker<'a, 'b> {
    fn cur_scope(&self) -> &Scope {
        self.scopes.last().expect("at least module scope")
    }

    fn cur_scope_mut(&mut self) -> &mut Scope {
        self.scopes.last_mut().expect("at least module scope")
    }

    fn current_type_params(&self) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for s in &self.scopes {
            for tp in &s.type_params {
                out.insert(tp.clone());
            }
        }
        out
    }
}

// --- parsed_module ---
#[derive(Debug, Clone)]
pub struct ParsedModule {
    pub module_id: String,
    pub file: String,
    pub is_pkg_init: bool,
    pub ast: PyModule,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PyType {
    Any,
    None,
    Bool,
    Int,
    Float,
    Complex,
    Str,
    Bytes,
    List(Box<PyType>),
    Dict(Box<PyType>, Box<PyType>),
    Set(Box<PyType>),
    Tuple(Vec<PyType>, bool),
    Callable,
    Union(Vec<PyType>),
    Class(String),
    Error,
}

impl PyType {
    pub fn display(&self) -> String {
        match self {
            Self::Any => "Any".to_owned(),
            Self::None => "None".to_owned(),
            Self::Bool => "bool".to_owned(),
            Self::Int => "int".to_owned(),
            Self::Float => "float".to_owned(),
            Self::Complex => "complex".to_owned(),
            Self::Str => "str".to_owned(),
            Self::Bytes => "bytes".to_owned(),
            Self::List(t) => format!("list[{}]", t.display()),
            Self::Dict(k, v) => format!("dict[{}, {}]", k.display(), v.display()),
            Self::Set(t) => format!("set[{}]", t.display()),
            Self::Tuple(ts, variadic) => {
                if ts.is_empty() {
                    "tuple[()]".to_owned()
                } else if *variadic && ts.len() == 1 {
                    format!("tuple[{}, ...]", ts[0].display())
                } else {
                    let s: Vec<String> = ts.iter().map(Self::display).collect();
                    format!("tuple[{}]", s.join(", "))
                }
            }
            Self::Callable => "Callable".to_owned(),
            Self::Union(ms) => {
                let s: Vec<String> = ms.iter().map(Self::display).collect();
                s.join(" | ")
            }
            Self::Class(name) => name.clone(),
            Self::Error => "<error>".to_owned(),
        }
    }

    pub fn allows_none(&self) -> bool {
        match self {
            Self::Any | Self::None | Self::Error => true,
            Self::Union(ms) => ms.iter().any(Self::allows_none),
            _ => false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct FuncSig {
    pub name: String,
    pub file: String,
    pub span: Span,
    pub posonly_count: usize,
    pub pos_params: Vec<(String, PyType, bool)>, // (name, ann_ty, has_default)
    pub kwonly_params: Vec<(String, PyType, bool)>,
    pub has_vararg: bool,
    pub has_kwarg: bool,
    pub return_type: PyType,
    pub is_decorated: bool,
    pub is_generator: bool,
}

#[derive(Debug, Clone)]
pub struct ClassMeta {
    pub qualname: String,
    pub module_id: String,
    pub file: String,
    pub span: Span,
    pub bases: Vec<String>,
    pub mro: Vec<String>,
    pub fields: BTreeMap<String, PyType>,
    pub methods: BTreeMap<String, FuncSig>,
    pub is_protocol: bool,
}

#[derive(Debug, Clone)]
pub struct CheckOutput {
    pub import_order: Vec<String>,
    pub needed_stdlib: BTreeSet<String>,
    pub classes: BTreeMap<String, ClassMeta>,
    pub resolved_imports: BTreeMap<String, BTreeMap<String, String>>, // mod_id -> local_alias -> target_mod
}

#[derive(Debug, Clone)]
struct VarBinding {
    ty: PyType,
    annotated: bool,
    decl_span: Span,
    ann_span: Option<Span>,
    reads: usize,
    is_param: bool,
    is_import: bool,
    const_seq_len: Option<(usize, Span)>,
    mutated: bool,
}

#[derive(Debug, Clone)]
struct Scope {
    kind: ScopeKind,
    bindings: BTreeMap<String, VarBinding>,
    globals: BTreeSet<String>,
    nonlocals: BTreeSet<String>,
    all_assigned: BTreeSet<String>,
    type_params: BTreeSet<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScopeKind {
    Module,
    Class,
    Function,
}

#[derive(Debug, Clone)]
struct FuncContext {
    return_type: PyType,
    return_span: Option<Span>,
    is_generator: bool,
    in_try_catches: Vec<BTreeSet<String>>,
}

const UNSUPPORTED_BUILTINS: &[&str] = &["eval", "exec", "compile", "__import__", "open"];

// --- py_builtins_table ---
// CPython builtins tables for the deterministic `py3/0.1` checker profile.
//
// Hosts the builtin name table (FIX-10: includes the seeded builtin
// exception hierarchy), the seed routine that registers builtin classes,
// and the exception names that sit outside the profile (used to improve
// the `E-PY-BIND` help text).

fn seed_builtin_exception_table(classes: &mut BTreeMap<String, ClassMeta>) {
    let builtins: &[(&str, &[&str])] = &[
        ("object", &[]),
        ("type", &["object"]),
        ("int", &["object"]),
        ("bool", &["int"]),
        ("float", &["object"]),
        ("complex", &["object"]),
        ("str", &["object"]),
        ("bytes", &["object"]),
        ("list", &["object"]),
        ("tuple", &["object"]),
        ("dict", &["object"]),
        ("set", &["object"]),
        ("frozenset", &["object"]),
        ("Protocol", &["object"]),
        ("Generic", &["object"]),
        ("ABC", &["object"]),
        ("BaseException", &["object"]),
        ("Exception", &["BaseException"]),
        ("ArithmeticError", &["Exception"]),
        ("ZeroDivisionError", &["ArithmeticError"]),
        ("OverflowError", &["ArithmeticError"]),
        ("LookupError", &["Exception"]),
        ("IndexError", &["LookupError"]),
        ("KeyError", &["LookupError"]),
        ("ValueError", &["Exception"]),
        ("TypeError", &["Exception"]),
        ("AttributeError", &["Exception"]),
        ("StopIteration", &["Exception"]),
        ("RuntimeError", &["Exception"]),
        ("NotImplementedError", &["RuntimeError"]),
        ("RecursionError", &["RuntimeError"]),
        ("AssertionError", &["Exception"]),
        ("NameError", &["Exception"]),
        ("UnboundLocalError", &["NameError"]),
        ("Warning", &["Exception"]),
        ("DeprecationWarning", &["Warning"]),
        ("UserWarning", &["Warning"]),
        ("ImportError", &["Exception"]),
        ("ModuleNotFoundError", &["ImportError"]),
        ("OSError", &["Exception"]),
        ("IOError", &["OSError"]),
        ("EnvironmentError", &["OSError"]),
        ("FileNotFoundError", &["OSError"]),
        ("PermissionError", &["OSError"]),
        ("FileExistsError", &["OSError"]),
        ("NotADirectoryError", &["OSError"]),
        ("IsADirectoryError", &["OSError"]),
        ("InterruptedError", &["OSError"]),
        ("BlockingIOError", &["OSError"]),
        ("TimeoutError", &["OSError"]),
        ("ConnectionError", &["OSError"]),
        ("BrokenPipeError", &["ConnectionError"]),
        ("ConnectionResetError", &["ConnectionError"]),
        ("ConnectionRefusedError", &["ConnectionError"]),
        ("ConnectionAbortedError", &["ConnectionError"]),
        ("ChildProcessError", &["OSError"]),
        ("ProcessLookupError", &["OSError"]),
        ("EOFError", &["Exception"]),
        ("KeyboardInterrupt", &["BaseException"]),
        ("SystemExit", &["BaseException"]),
        ("GeneratorExit", &["BaseException"]),
        ("MemoryError", &["Exception"]),
        ("BufferError", &["Exception"]),
        ("StopAsyncIteration", &["Exception"]),
        ("UnicodeError", &["ValueError"]),
        ("UnicodeDecodeError", &["UnicodeError"]),
        ("UnicodeEncodeError", &["UnicodeError"]),
        ("UnicodeTranslateError", &["UnicodeError"]),
        ("SyntaxError", &["Exception"]),
        ("IndentationError", &["SyntaxError"]),
        ("TabError", &["IndentationError"]),
        ("SystemError", &["Exception"]),
        ("ReferenceError", &["Exception"]),
        ("PendingDeprecationWarning", &["Warning"]),
        ("RuntimeWarning", &["Warning"]),
        ("FutureWarning", &["Warning"]),
        ("SyntaxWarning", &["Warning"]),
        ("ImportWarning", &["Warning"]),
        ("UnicodeWarning", &["Warning"]),
        ("BytesWarning", &["Warning"]),
        ("ResourceWarning", &["Warning"]),
        ("EncodingWarning", &["Warning"]),
        ("JSONDecodeError", &["ValueError"]),
        ("FrozenInstanceError", &["AttributeError"]),
    ];
    for &(name, bases) in builtins {
        let mut mro = vec![name.to_owned()];
        let mut cur = bases.first().copied();
        while let Some(b) = cur {
            mro.push(b.to_owned());
            cur = builtins
                .iter()
                .find(|&&(n, _)| n == b)
                .and_then(|&(_, bs)| bs.first().copied());
        }
        classes.insert(
            name.to_owned(),
            ClassMeta {
                qualname: name.to_owned(),
                module_id: "builtins".to_owned(),
                file: "<builtins>".to_owned(),
                span: 0..0,
                bases: bases.iter().map(|s| (*s).to_owned()).collect(),
                mro,
                fields: BTreeMap::new(),
                methods: BTreeMap::new(),
                is_protocol: name == "Protocol",
            },
        );
    }
}

/// CPython builtin exceptions that exist upstream but are intentionally not
/// part of the deterministic `py3/0.1` profile; used to improve the
/// `E-PY-BIND` help text (FIX-10).
const KNOWN_CPYTHON_EXCEPTIONS_NOT_PROFILED: &[&str] = &[
    "FloatingPointError",
    "BaseExceptionGroup",
    "ExceptionGroup",
    "PythonFinalizationError",
];

const BUILTIN_NAMES: &[&str] = &[
    "object",
    "type",
    "int",
    "float",
    "bool",
    "complex",
    "str",
    "bytes",
    "bytearray",
    "list",
    "tuple",
    "dict",
    "set",
    "frozenset",
    "slice",
    "range",
    "super",
    "property",
    "staticmethod",
    "classmethod",
    "print",
    "len",
    "abs",
    "min",
    "max",
    "sum",
    "sorted",
    "reversed",
    "enumerate",
    "zip",
    "map",
    "filter",
    "any",
    "all",
    "iter",
    "next",
    "chr",
    "ord",
    "repr",
    "ascii",
    "hex",
    "bin",
    "oct",
    "pow",
    "divmod",
    "round",
    "hash",
    "id",
    "callable",
    "isinstance",
    "issubclass",
    "getattr",
    "setattr",
    "hasattr",
    "delattr",
    "dir",
    "vars",
    "format",
    "globals",
    "locals",
    "input",
    "True",
    "False",
    "None",
    "Ellipsis",
    "NotImplemented",
    "__name__",
    "__file__",
    "__debug__",
    "__all__",
    "__doc__",
    "__annotations__",
    "BaseException",
    "Exception",
    "ArithmeticError",
    "ZeroDivisionError",
    "OverflowError",
    "LookupError",
    "IndexError",
    "KeyError",
    "ValueError",
    "TypeError",
    "AttributeError",
    "StopIteration",
    "RuntimeError",
    "NotImplementedError",
    "RecursionError",
    "AssertionError",
    "NameError",
    "UnboundLocalError",
    "Warning",
    "DeprecationWarning",
    "UserWarning",
    "ImportError",
    "ModuleNotFoundError",
    "OSError",
    "IOError",
    "EnvironmentError",
    "FileNotFoundError",
    "PermissionError",
    "FileExistsError",
    "NotADirectoryError",
    "IsADirectoryError",
    "InterruptedError",
    "BlockingIOError",
    "TimeoutError",
    "ConnectionError",
    "BrokenPipeError",
    "ConnectionResetError",
    "ConnectionRefusedError",
    "ConnectionAbortedError",
    "ChildProcessError",
    "ProcessLookupError",
    "EOFError",
    "KeyboardInterrupt",
    "SystemExit",
    "GeneratorExit",
    "MemoryError",
    "BufferError",
    "StopAsyncIteration",
    "UnicodeError",
    "UnicodeDecodeError",
    "UnicodeEncodeError",
    "UnicodeTranslateError",
    "SyntaxError",
    "IndentationError",
    "TabError",
    "SystemError",
    "ReferenceError",
    "PendingDeprecationWarning",
    "RuntimeWarning",
    "FutureWarning",
    "SyntaxWarning",
    "ImportWarning",
    "UnicodeWarning",
    "BytesWarning",
    "ResourceWarning",
    "EncodingWarning",
    // Compiler intrinsics available to virtual stdlib
    "__utiny_write_stdout",
    "__utiny_write_stderr",
    "__utiny_math_sqrt",
    "__utiny_math_floor",
    "__utiny_math_ceil",
    "__utiny_math_trunc",
    "__utiny_math_fabs",
    "__utiny_math_pow",
    "__utiny_math_fmod",
    "__utiny_math_sin",
    "__utiny_math_cos",
    "__utiny_math_tan",
    "__utiny_math_atan2",
    "__utiny_math_log",
    "__utiny_math_exp",
    "__utiny_math_round",
    "__utiny_obj_set_raw",
];

// --- record_import_target ---
impl<'a> ProjectChecker<'a> {
    /// `defer_edge`: the import statement sits inside a function body, so it
    /// never executes at module-import time and must not join the module
    /// import graph (FIX-08: deferred imports do not close import cycles).
    fn record_import_target_ex(
        &mut self,
        from_mod: &str,
        file: &str,
        target: &str,
        span: &Span,
        defer_edge: bool,
    ) {
        if is_unsupported_host_py3_module(target) {
            self.push_unsupported(
                file,
                span.clone(),
                format!("module `{target}` requires host IO/OS/FFI and is excluded from deterministic `py3/0.1`"),
                "use pure deterministic logic or supported virtual stdlib modules (math, itertools, functools, collections, json, re, dataclasses, typing)",
            );
            return;
        }
        if self.modules.contains_key(target) {
            self.resolved_imports
                .entry(from_mod.to_owned())
                .or_default()
                .insert(target.to_owned(), target.to_owned());
            // FIX-08: CPython never re-executes a module that is already in
            // `sys.modules`. A child importing its own ancestor package (or a
            // prefix-package fallback hit on its own ancestor) is therefore
            // not a circular import and must not join the cycle graph.
            if !defer_edge && !is_ancestor_import(from_mod, target) {
                self.module_edges
                    .entry(from_mod.to_owned())
                    .or_default()
                    .push((target.to_owned(), file.to_owned(), span.clone()));
            }
            return;
        }
        if self.stdlib_enabled && is_virtual_py3_stdlib(target) {
            self.needed_stdlib.insert(target.to_owned());
            self.resolved_imports
                .entry(from_mod.to_owned())
                .or_default()
                .insert(target.to_owned(), target.to_owned());
            return;
        }
        // Check if a prefix package exists in workspace (e.g. `import pkg.sub`)
        let mut parts: Vec<&str> = target.split('.').collect();
        while parts.len() > 1 {
            parts.pop();
            let pref = parts.join(".");
            if self.modules.contains_key(&pref) {
                if !defer_edge && !is_ancestor_import(from_mod, &pref) {
                    self.module_edges
                        .entry(from_mod.to_owned())
                        .or_default()
                        .push((pref, file.to_owned(), span.clone()));
                }
                return;
            }
        }
        self.push_import_not_found(
            file,
            span.clone(),
            format!("no module named `{target}` in workspace or virtual standard library"),
        );
    }

    fn push_import_not_found(&mut self, file: &str, span: Span, msg: impl Into<String>) {
        let diag = Diagnostic::user_source_with_span(
            "E-PY-IMPORT-NOT-FOUND",
            "import",
            msg,
            SourceSpan {
                file: file.to_owned(),
                start: span.start,
                end: span.end,
            },
            "verify the module path exists in the workspace or supported virtual standard library",
        );
        self.bag.push_boxed(diag);
    }

    fn push_unsupported(
        &mut self,
        file: &str,
        span: Span,
        msg: impl Into<String>,
        help: impl Into<String>,
    ) {
        let mut diag = Diagnostic::user_source_with_span(
            "E-PY-UNSUPPORTED",
            "type_check",
            msg,
            SourceSpan {
                file: file.to_owned(),
                start: span.start,
                end: span.end,
            },
            help,
        );
        diag.category = "unsupported_feature".to_owned();
        diag.note.push("recognized_unsupported".to_owned());
        self.bag.push_boxed(diag);
    }

    fn detect_import_cycles(&mut self) {
        let mut color: BTreeMap<String, u8> = BTreeMap::new(); // 0=unvisited, 1=visiting, 2=done
        let mut stack: Vec<(String, Option<(String, Span)>)> = Vec::new();
        let mut reported_cycles: BTreeSet<String> = BTreeSet::new();

        let nodes: Vec<String> = self.modules.keys().cloned().collect();
        for n in nodes {
            if *color.get(&n).unwrap_or(&0) == 0 {
                self.dfs_cycles(&n, &mut color, &mut stack, &mut reported_cycles);
            }
        }
    }

    fn dfs_cycles(
        &mut self,
        u: &str,
        color: &mut BTreeMap<String, u8>,
        stack: &mut Vec<(String, Option<(String, Span)>)>,
        reported: &mut BTreeSet<String>,
    ) {
        color.insert(u.to_owned(), 1);
        stack.push((u.to_owned(), None));
        let edges = self.module_edges.get(u).cloned().unwrap_or_default();
        for (v, file, span) in edges {
            if let Some(last) = stack.last_mut() {
                last.1 = Some((file.clone(), span.clone()));
            }
            let c = *color.get(&v).unwrap_or(&0);
            if c == 1 {
                if let Some(pos) = stack.iter().position(|(m, _)| m == &v) {
                    let mut path: Vec<String> =
                        stack[pos..].iter().map(|(m, _)| m.clone()).collect();
                    let min_idx = path
                        .iter()
                        .enumerate()
                        .min_by(|(_, a), (_, b)| a.cmp(b))
                        .map_or(0, |(i, _)| i);
                    path.rotate_left(min_idx);
                    let key = path.join(" -> ");
                    if reported.insert(key.clone()) {
                        let full = format!("{key} -> {}", path[0]);
                        let mut diag = Diagnostic::user_source_with_span(
                            "E-PY-IMPORT-CYCLE",
                            "import",
                            format!("circular module import detected: {full}"),
                            SourceSpan {
                                file: file.clone(),
                                start: span.start,
                                end: span.end,
                            },
                            "break the import cycle by moving shared definitions to a separate module or guarding type-only imports with `if TYPE_CHECKING:`",
                        );
                        for (m, edge_opt) in &stack[pos..] {
                            if let Some((ef, es)) = edge_opt {
                                if ef != &file || es != &span {
                                    diag.related.push(RelatedSpan::new(
                                        ef.clone(),
                                        es.start,
                                        es.end,
                                        format!("module `{m}` participates in import cycle"),
                                    ));
                                }
                            }
                        }
                        self.bag.push_boxed(diag);
                    }
                }
            } else if c == 0 {
                self.dfs_cycles(&v, color, stack, reported);
            }
        }
        stack.pop();
        color.insert(u.to_owned(), 2);
    }

    fn topo_sort_modules(&self) -> Vec<String> {
        let mut visited = BTreeSet::new();
        let mut order = Vec::new();
        fn visit(
            u: &str,
            edges: &BTreeMap<String, Vec<(String, String, Span)>>,
            visited: &mut BTreeSet<String>,
            order: &mut Vec<String>,
        ) {
            if !visited.insert(u.to_owned()) {
                return;
            }
            if let Some(es) = edges.get(u) {
                for (v, _, _) in es {
                    visit(v, edges, visited, order);
                }
            }
            order.push(u.to_owned());
        }
        for mid in self.modules.keys() {
            visit(mid, &self.module_edges, &mut visited, &mut order);
        }
        order
    }

    fn collect_module_declarations(&mut self) {
        let mod_ids: Vec<String> = self.modules.keys().cloned().collect();
        for mid in mod_ids {
            let pm = &self.modules[&mid];
            let mut funcs = BTreeMap::new();
            let mut exports = BTreeSet::new();
            // FIX-10: defs nested in module-level `if`/`try`/`for`/`while`/
            // `with` blocks execute at import time in CPython, so they are
            // module declarations too (e.g. platform-guarded fallback defs).
            // Function bodies are not descended into.
            let mut pending: Vec<&Stmt> = pm.ast.body.iter().collect();
            while let Some(stmt) = pending.pop() {
                match &stmt.kind {
                    StmtKind::FunctionDef(fd) => {
                        exports.insert(fd.name.clone());
                        let sig = self.build_func_sig(&pm.file, fd, &BTreeSet::new());
                        funcs.insert(fd.name.clone(), sig);
                    }
                    StmtKind::ClassDef(cd) => {
                        exports.insert(cd.name.clone());
                        let meta = self.collect_class_meta(&pm.module_id, &pm.file, cd);
                        self.classes.insert(cd.name.clone(), meta.clone());
                        self.classes
                            .insert(format!("{}.{}", pm.module_id, cd.name), meta);
                    }
                    StmtKind::Assign { targets, .. } => {
                        for t in targets {
                            collect_target_names(t, &mut exports);
                        }
                    }
                    StmtKind::AnnAssign { target, .. } => {
                        collect_target_names(target, &mut exports);
                    }
                    StmtKind::TypeAlias { name, .. } => {
                        exports.insert(name.clone());
                    }
                    StmtKind::Import(aliases) => {
                        for a in aliases {
                            let bound = a.asname.clone().unwrap_or_else(|| {
                                a.name.split('.').next().unwrap_or(&a.name).to_owned()
                            });
                            exports.insert(bound);
                        }
                    }
                    StmtKind::ImportFrom { names, .. } => {
                        for a in names {
                            if a.name != "*" {
                                exports.insert(a.asname.clone().unwrap_or_else(|| a.name.clone()));
                            }
                        }
                    }
                    StmtKind::If { body, orelse, .. } => {
                        pending.extend(body.iter());
                        pending.extend(orelse.iter());
                    }
                    StmtKind::For { body, orelse, .. } | StmtKind::While { body, orelse, .. } => {
                        pending.extend(body.iter());
                        pending.extend(orelse.iter());
                    }
                    StmtKind::With { body, .. } => {
                        pending.extend(body.iter());
                    }
                    StmtKind::Try {
                        body,
                        handlers,
                        orelse,
                        finalbody,
                    } => {
                        pending.extend(body.iter());
                        for h in handlers {
                            pending.extend(h.body.iter());
                        }
                        pending.extend(orelse.iter());
                        pending.extend(finalbody.iter());
                    }
                    _ => {}
                }
            }
            self.mod_funcs.insert(mid.clone(), funcs);
            self.mod_exports.insert(mid, exports);
        }
    }
}

/// FIX-08: importing an ancestor package (or self) never closes a cycle; CPython keeps those modules in `sys.modules`.
fn is_ancestor_import(from_mod: &str, target: &str) -> bool {
    from_mod == target
        || (from_mod.len() > target.len()
            && from_mod.starts_with(target)
            && from_mod.as_bytes()[target.len()] == b'.')
}

// --- resolve_name_read ---
impl<'a, 'b> ModuleChecker<'a, 'b> {
    fn resolve_name_read(&mut self, name: &str, span: &Span) -> PyType {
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

// --- try_catches_exception ---
impl<'a, 'b> ModuleChecker<'a, 'b> {
    fn try_catches_exception(&self, exc_names: &[&str]) -> bool {
        let Some(fc) = self.func_stack.last() else {
            return false;
        };
        fc.in_try_catches
            .iter()
            .any(|set| set.contains("*") || exc_names.iter().any(|n| set.contains(*n)))
    }

    fn check_stmt_list(&mut self, stmts: &[Stmt]) {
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

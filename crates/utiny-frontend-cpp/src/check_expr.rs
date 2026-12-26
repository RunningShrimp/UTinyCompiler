//! ISO C++20/23 expression checking: name binding, overload resolution,
//! conversions, operators, and virtual STL call recognition (`SPEC-CPP-001`).

use crate::ast::FuncDecl;

use super::ast::{
    AssignOp, BinOp, CaptureDefault, CastKind, Expr, ExprKind, QualifiedName, Stmt, TemplateArg,
    UnaryOp,
};
use super::check::{Ck, substitute_tparam};
use super::lexer::{IntSuffix, Span};
use super::sema::{ConstVal, FreeFuncInfo, Sema, TemplateArgVal};
use super::types::CheckedStmt;
use super::types::{
    CheckedExpr, CheckedExprKind, CheckedLambda, CheckedParam, CppType, MethodInfo, StlCallOp,
    StlKind, ValueCat,
};
use std::collections::BTreeMap;

// --- binary_numeric ---
// ============================================================================
// Unary / binary / assignment operators
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn binary_numeric(
        &mut self,
        op: BinOp,
        l: CheckedExpr,
        r: CheckedExpr,
        span: &Span,
    ) -> CheckedExpr {
        // String comparisons and concatenation
        let l_is_str =
            matches!(&l.ty, CppType::Class(cn) if cn == "std::string" || cn == "std::string_view");
        let r_is_str =
            matches!(&r.ty, CppType::Class(cn) if cn == "std::string" || cn == "std::string_view");
        if l_is_str || r_is_str {
            let l2 = if l_is_str {
                l
            } else {
                self.to_string_type(l, span)
            };
            let r2 = if r_is_str {
                r
            } else {
                self.to_string_type(r, span)
            };
            let (result_ty, op_kind) = match op {
                BinOp::Add => (
                    CppType::Class("std::string".to_owned()),
                    StlCallOp::StrConcat,
                ),
                BinOp::Eq => (CppType::Bool, StlCallOp::StrEq),
                BinOp::Ne => (CppType::Bool, StlCallOp::StrNe),
                BinOp::Lt => (CppType::Bool, StlCallOp::StrLt),
                BinOp::Le => (CppType::Bool, StlCallOp::StrLe),
                BinOp::Gt => (CppType::Bool, StlCallOp::StrGt),
                BinOp::Ge => (CppType::Bool, StlCallOp::StrGe),
                _ => {
                    self.err(
                        "E-CPP-BIND",
                        span,
                        format!("unsupported operator for std::string operands: {op:?}"),
                        "use +, ==, !=, <, <=, >, >= with strings",
                    );
                    return self.error_expr(span);
                }
            };
            return CheckedExpr {
                kind: CheckedExprKind::StlOp {
                    op: op_kind,
                    args: vec![l2, r2],
                },
                ty: result_ty,
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        // Division by zero
        if matches!(op, BinOp::Div | BinOp::Mod) {
            if let CheckedExprKind::IntLit(0) = r.kind {
                self.err(
                    "E-CPP-DIV-ZERO",
                    span,
                    "division by compile-time constant zero",
                    "ensure the divisor is non-zero",
                );
            }
        }
        // Signed/unsigned comparison warning
        if matches!(
            op,
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
        ) {
            let l_unsigned = l.ty.is_unsigned_int();
            let r_unsigned = r.ty.is_unsigned_int();
            let l_signed = l.ty.is_signed_int();
            let r_signed = r.ty.is_signed_int();
            let literal_nonneg = matches!(r.kind, CheckedExprKind::IntLit(v) if v >= 0)
                || matches!(l.kind, CheckedExprKind::IntLit(v) if v >= 0);
            if ((l_signed && r_unsigned) || (l_unsigned && r_signed)) && !literal_nonneg {
                self.warn(
                    "W-CPP-SIGN-COMPARE",
                    span,
                    "comparison between signed and unsigned integer expressions",
                    "cast one operand to match the other's signedness",
                );
            }
        }
        // Pointer comparisons / nullptr
        if matches!(op, BinOp::Eq | BinOp::Ne)
            && (matches!(r.ty, CppType::NullptrT) || matches!(l.ty, CppType::NullptrT))
        {
            return CheckedExpr {
                kind: CheckedExprKind::Binary {
                    op,
                    lhs: Box::new(l),
                    rhs: Box::new(r),
                },
                ty: CppType::Bool,
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        // Pointer arithmetic
        if let CppType::Pointer { .. } = l.ty {
            if r.ty.is_int() && matches!(op, BinOp::Add | BinOp::Sub) {
                let ty = l.ty.clone();
                return CheckedExpr {
                    kind: CheckedExprKind::Binary {
                        op,
                        lhs: Box::new(l),
                        rhs: Box::new(r),
                    },
                    ty,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
            }
            if matches!(
                op,
                BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
            ) {
                return CheckedExpr {
                    kind: CheckedExprKind::Binary {
                        op,
                        lhs: Box::new(l),
                        rhs: Box::new(r),
                    },
                    ty: CppType::Bool,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
            }
        }
        let rt = common_type(&l.ty, &r.ty);
        let is_cmp = matches!(
            op,
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
        );
        let result_ty = if is_cmp { CppType::Bool } else { rt.clone() };
        let l = self.convert(l, &rt, span);
        let r = self.convert(r, &rt, span);
        CheckedExpr {
            kind: CheckedExprKind::Binary {
                op,
                lhs: Box::new(l),
                rhs: Box::new(r),
            },
            ty: result_ty,
            cat: ValueCat::PRValue,
            span: span.clone(),
        }
    }

    pub(crate) fn assign(
        &mut self,
        op: AssignOp,
        lhs: &Expr,
        rhs: &Expr,
        span: &Span,
    ) -> CheckedExpr {
        let l = self.expr(lhs);
        let r = self.expr(rhs);
        // Stream insertion is not assignment
        if !self.check_lvalue_write(&l, span) {
            return self.error_expr(span);
        }
        let r = self.convert(r, &l.ty.clone(), &rhs.span);
        // Narrowing warning on simple assignment
        if op == AssignOp::Assign {
            self.check_narrowing(&r, &l.ty, span);
            // Reset moved-from state on assignment
            if let CheckedExprKind::Var(n) = &l.kind {
                if let Some(v) = self.lookup_mut(n) {
                    v.moved = false;
                    v.init = true;
                }
            }
        }
        // Class compound assignment via operator
        if matches!(l.ty, CppType::Class(_)) && op != AssignOp::Assign {
            let bin_op = match op {
                AssignOp::AddAssign => BinOp::Add,
                AssignOp::SubAssign => BinOp::Sub,
                AssignOp::MulAssign => BinOp::Mul,
                AssignOp::DivAssign => BinOp::Div,
                AssignOp::ModAssign => BinOp::Mod,
                AssignOp::BitAndAssign => BinOp::BitAnd,
                AssignOp::BitOrAssign => BinOp::BitOr,
                AssignOp::BitXorAssign => BinOp::BitXor,
                AssignOp::ShlAssign => BinOp::Shl,
                AssignOp::ShrAssign => BinOp::Shr,
                AssignOp::Assign => unreachable!(),
            };
            if let Some(c) = self.try_operator_binary(bin_op, l.clone(), r.clone(), span) {
                return c;
            }
        }
        let ty = l.ty.strip_ref().clone();
        CheckedExpr {
            kind: CheckedExprKind::Assign {
                op,
                lhs: Box::new(l),
                rhs: Box::new(r),
            },
            ty,
            cat: ValueCat::LValue,
            span: span.clone(),
        }
    }

    pub(crate) fn check_narrowing(&mut self, from_e: &CheckedExpr, to: &CppType, span: &Span) {
        let from = &from_e.ty;
        let narrowing = (from.is_float() && to.is_int())
            || (from.is_int() && to.is_int() && from.bit_width() > to.bit_width());
        if narrowing && !matches!(from_e.kind, CheckedExprKind::Cast { .. }) {
            self.warn(
                "W-CPP-IMPLICIT-NARROWING",
                span,
                format!(
                    "implicit conversion from '{}' to '{}' may lose precision",
                    from.display(),
                    to.display()
                ),
                "use `static_cast` to acknowledge the narrowing conversion",
            );
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum OpKindRef {
    Deref,
    Inc,
    Dec,
    #[allow(dead_code)]
    Call,
}

// --- call ---
// ============================================================================
// Calls, overload resolution, member access, indexing, casts
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn call(&mut self, callee: &Expr, args: &[Expr], span: &Span) -> CheckedExpr {
        // std::make_unique<T>(args) / std::make_shared<T>(args) via qualified-id
        if let ExprKind::Ident(qn) = &callee.kind {
            if let Some(last) = qn.segments.last() {
                let is_make = last.name == "make_unique" || last.name == "make_shared";
                let is_std =
                    qn.segments.len() >= 2 && qn.segments[qn.segments.len() - 2].name == "std";
                if is_make && is_std && !last.template_args.is_empty() {
                    let elem = match &last.template_args[0] {
                        TemplateArg::Type(te) => self.s.resolve_type(te),
                        TemplateArg::Expr(_) => CppType::Error,
                    };
                    let checked: Vec<CheckedExpr> = args.iter().map(|x| self.expr(x)).collect();
                    return self.make_smart_ptr(&last.name.clone(), elem, checked, span);
                }
                // Explicit template args on a plain call: `branch_eval<4>(args)`
                if !last.template_args.is_empty() {
                    let name = qn
                        .segments
                        .iter()
                        .map(|s| s.name.clone())
                        .collect::<Vec<_>>()
                        .join("::");
                    if let Some(defs) = self.s.func_templates.get(&name).cloned() {
                        let explicit: Vec<TemplateArgVal> = last
                            .template_args
                            .iter()
                            .map(|a| match a {
                                TemplateArg::Type(te) => {
                                    TemplateArgVal::Type(self.s.resolve_type(te))
                                }
                                TemplateArg::Expr(e) => self
                                    .s
                                    .eval_const_expr(e)
                                    .and_then(|c| c.as_i64())
                                    .map(TemplateArgVal::Int)
                                    .unwrap_or(TemplateArgVal::Int(0)),
                            })
                            .collect();
                        let checked: Vec<CheckedExpr> = args.iter().map(|x| self.expr(x)).collect();
                        return self
                            .instantiate_func_template(&name, &defs, checked, span, &explicit);
                    }
                }
            }
        }
        // Unqualified member function call inside a member function: `tag()`
        // means `this->tag()`. Only when no local/free function claims the name.
        if let ExprKind::Ident(qn) = &callee.kind {
            if !qn.global && qn.segments.len() == 1 && qn.segments[0].template_args.is_empty() {
                let name = &qn.segments[0].name;
                let is_value_or_free = self.lookup(name).is_some()
                    || self.s.free_funcs.contains_key(name.as_str())
                    || self.s.func_templates.contains_key(name.as_str());
                if !is_value_or_free {
                    if let Some(cc) = self.this_class.clone() {
                        if !self.s.find_methods_in_class(&cc, name).is_empty() {
                            let this_e = CheckedExpr {
                                kind: CheckedExprKind::This,
                                ty: CppType::Pointer {
                                    pointee: Box::new(CppType::Class(cc)),
                                    is_const: self.this_const,
                                },
                                cat: ValueCat::PRValue,
                                span: span.clone(),
                            };
                            let checked: Vec<CheckedExpr> =
                                args.iter().map(|x| self.expr(x)).collect();
                            return self.member_on(this_e, name, Some(checked), span);
                        }
                    }
                }
            }
        }
        // std::make_unique<T>(args) / std::make_shared<T>(args) — template on callee name
        if let ExprKind::Member {
            base,
            name,
            template_args,
            ..
        } = &callee.kind
        {
            let is_std = matches!(&base.kind, ExprKind::Ident(qn) if qn.last_name() == "std");
            if is_std
                && (name == "make_unique" || name == "make_shared")
                && !template_args.is_empty()
            {
                let elem = match &template_args[0] {
                    TemplateArg::Type(te) => self.s.resolve_type(te),
                    TemplateArg::Expr(_) => CppType::Error,
                };
                let checked: Vec<CheckedExpr> = args.iter().map(|x| self.expr(x)).collect();
                return self.make_smart_ptr(name, elem, checked, span);
            }
            // Method call: base.name(args)
            return self.method_call(base, name, template_args, args, span);
        }
        // C++ [expr.cast] functional cast `T(args)` for type-alias names:
        // the parser cannot distinguish typedef/using names from value
        // names, so `uint32_t(x)` reaches here as a call to an identifier
        // that resolves to no value. When the name IS a known alias and
        // no value shadows it, rewrite to direct-initialization of a
        // prvalue of the aliased type ([dcl.init]).
        if let ExprKind::Ident(qn) = &callee.kind {
            let name = qn.last_name().to_owned();
            if self.lookup(&name).is_none() && self.s.type_aliases.contains_key(&name) {
                let checked: Vec<CheckedExpr> = args.iter().map(|x| self.expr(x)).collect();
                if checked.len() == 1 {
                    let target = self.s.type_aliases[&name].clone();
                    let mut arg = checked.into_iter().next().expect("single arg");
                    arg = self.convert(arg, &target, span);
                    arg.cat = ValueCat::PRValue;
                    return arg;
                }
                self.err(
                    "E-CPP-BIND",
                    span,
                    format!("functional cast to '{name}' expects exactly one argument"),
                    "scalar functional casts take a single initializer value",
                );
                return self.error_expr(span);
            }
        }
        let ce = self.expr(callee);
        let checked: Vec<CheckedExpr> = args.iter().map(|x| self.expr(x)).collect();
        match &ce.kind {
            CheckedExprKind::FuncRef(name) => {
                // std:: free functions
                if let Some(f) = self.call_std(name, checked.clone(), span) {
                    return f;
                }
                self.call_named(name, checked, span)
            }
            _ => {
                // Lambda / function pointer call
                let ce_ty = ce.ty.clone();
                match &ce_ty {
                    CppType::Closure { id, params, ret } => {
                        // Generic lambda: monomorphize with the concrete argument
                        // types and call the fresh instantiation instead.
                        if let Some(done) =
                            self.monomorphize_generic_lambda_call(&ce, &checked, span)
                        {
                            return done;
                        }
                        let _ = id;
                        let conv: Vec<CheckedExpr> = checked
                            .into_iter()
                            .zip(params.iter())
                            .map(|(a, p)| self.convert(a, p, span))
                            .collect();
                        CheckedExpr {
                            kind: CheckedExprKind::CallIndirect {
                                callee: Box::new(ce),
                                args: conv,
                            },
                            ty: (**ret).clone(),
                            cat: ValueCat::PRValue,
                            span: span.clone(),
                        }
                    }
                    CppType::FuncPtr { params, ret } => {
                        let conv: Vec<CheckedExpr> = checked
                            .into_iter()
                            .zip(params.iter())
                            .map(|(a, p)| self.convert(a, p, span))
                            .collect();
                        CheckedExpr {
                            kind: CheckedExprKind::CallIndirect {
                                callee: Box::new(ce),
                                args: conv,
                            },
                            ty: (**ret).clone(),
                            cat: ValueCat::PRValue,
                            span: span.clone(),
                        }
                    }
                    CppType::Class(_) => {
                        // operator()
                        let disp = ce.ty.display();
                        match self.try_operator_call(ce, checked, span) {
                            Some(c) => c,
                            None => {
                                self.err(
                                    "E-CPP-BIND",
                                    span,
                                    format!("type '{}' is not callable", disp),
                                    "only functions, lambdas, and classes with operator() can be called",
                                );
                                self.error_expr(span)
                            }
                        }
                    }
                    _ => {
                        self.err(
                            "E-CPP-BIND",
                            span,
                            format!("type '{}' is not callable", ce.ty.display()),
                            "only functions, lambdas, and classes with operator() can be called",
                        );
                        self.error_expr(span)
                    }
                }
            }
        }
    }

    pub(crate) fn call_named(
        &mut self,
        name: &str,
        args: Vec<CheckedExpr>,
        span: &Span,
    ) -> CheckedExpr {
        // 1. Exact free function overloads
        let overloads = self.s.free_funcs.get(name).cloned().unwrap_or_default();
        if !overloads.is_empty() {
            // With a same-name function template the first resolve is
            // speculative ([temp.deduct]): suppress NoMatch, deduce a fresh
            // instance, re-emit only if the fallback also fails.
            let has_template = self.s.func_templates.contains_key(name);
            if has_template {
                // [over.match.best]: a function-template specialization that
                // is an exact match beats a non-template overload that only
                // converts. Without this ordering the speculative resolve
                // silently picks the converted non-template candidate (probe
                // ov3: f(1) must resolve to template<T> f(T), not f(long)).
                let nt_rank = self.best_overload_rank(&overloads, &args);
                if nt_rank.is_some_and(|rank| rank > 0) {
                    if let Some(defs) = self.s.func_templates.get(name).cloned() {
                        let t =
                            self.instantiate_func_template(name, &defs, args.clone(), span, &[]);
                        if !matches!(t.ty, CppType::Error) {
                            return t;
                        }
                    }
                }
            }
            let r = self.resolve_overload(name, &overloads, args.clone(), span, !has_template);
            if has_template && matches!(r.ty, CppType::Error) {
                return self.deduce_fresh_instance(name, args, span);
            }
            return r;
        }
        // 2. Function templates
        if let Some(defs) = self.s.func_templates.get(name).cloned() {
            return self.instantiate_func_template(name, &defs, args, span, &[]);
        }
        // 3. Constructor call via FuncRef? (Class name used as function)
        if self.s.classes.contains_key(name) {
            return self.construct_value(&CppType::Class(name.to_owned()), args, span);
        }
        self.err(
            "E-CPP-BIND",
            span,
            format!("no function named '{name}' is declared"),
            "declare the function or include its header",
        );
        self.error_expr(span)
    }
}

// --- call_fallback ---
// [temp.deduct] implicit-instantiation fallback for `call_named`.
//
// When overload resolution misses but a function template of the same name
// exists, the first resolve was speculative: deduce a fresh instance from
// the call arguments and re-emit the NoMatch diagnostic only if deduction
// also fails (C++ [over.match.funcs] / [temp.deduct]).

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn deduce_fresh_instance(
        &mut self,
        name: &str,
        args: Vec<CheckedExpr>,
        span: &Span,
    ) -> CheckedExpr {
        let Some(defs) = self.s.func_templates.get(name).cloned() else {
            return self.error_expr(span);
        };
        let tys = args
            .iter()
            .map(|a| a.ty.display())
            .collect::<Vec<_>>()
            .join(", ");
        let r2 = self.instantiate_func_template(name, &defs, args, span, &[]);
        if matches!(r2.ty, CppType::Error) {
            self.emit_no_match(name, span, &tys);
        }
        r2
    }
}

// --- call_std ---
// ============================================================================
// std:: free function recognition (move, swap, make_*, algorithms, string utils)
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn call_std(
        &mut self,
        name: &str,
        args: Vec<CheckedExpr>,
        span: &Span,
    ) -> Option<CheckedExpr> {
        let short = name.strip_prefix("std::").unwrap_or(name);
        match short {
            "move" => {
                let inner = args.into_iter().next()?;
                let ty = inner.ty.strip_ref().clone();
                // Mark source variable as moved-from
                if let CheckedExprKind::Var(n) = &inner.kind {
                    if let Some(v) = self.lookup_mut(n) {
                        v.moved = true;
                    }
                }
                Some(CheckedExpr {
                    kind: CheckedExprKind::MoveExpr(Box::new(inner)),
                    ty,
                    cat: ValueCat::XValue,
                    span: span.clone(),
                })
            }
            "forward" => args.into_iter().next(),
            "swap" => {
                let mut it = args.into_iter();
                let a = it.next()?;
                let b = it.next()?;
                Some(CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op: StlCallOp::AlgoSwap(a.ty.clone()),
                        args: vec![a, b],
                    },
                    ty: CppType::Void,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                })
            }
            "make_pair" => {
                let mut it = args.into_iter();
                let a = it.next()?;
                let b = it.next()?;
                let ta = a.ty.strip_ref().clone();
                let tb = b.ty.strip_ref().clone();
                let pair_ty =
                    CppType::Class(format!("std::pair<{}, {}>", ta.display(), tb.display()));
                self.s
                    .ensure_stl_class(&pair_name(&ta, &tb), StlKind::Pair(ta.clone(), tb.clone()));
                Some(CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op: StlCallOp::PairMake(ta, tb),
                        args: vec![a, b],
                    },
                    ty: pair_ty,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                })
            }
            "make_unique" | "make_shared" => {
                // std::make_unique<T>(args...) / std::make_shared<T>(args...)
                // Template args are attached to the FuncRef callee name; handled in call().
                None
            }
            "to_string" => {
                let a = args.into_iter().next()?;
                let (op, target) = match a.ty {
                    CppType::Double | CppType::Float => (StlCallOp::ToStringF64, CppType::Double),
                    CppType::ULong | CppType::ULongLong => {
                        (StlCallOp::ToStringU64, CppType::ULongLong)
                    }
                    _ => (StlCallOp::ToStringI64, CppType::LongLong),
                };
                let a = self.convert(a, &target, span);
                Some(CheckedExpr {
                    kind: CheckedExprKind::StlOp { op, args: vec![a] },
                    ty: CppType::Class("std::string".to_owned()),
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                })
            }
            "stoi" => {
                let a = args.into_iter().next()?;
                Some(CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op: StlCallOp::Stoi,
                        args: vec![a],
                    },
                    ty: CppType::Int,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                })
            }
            "stod" => {
                let a = args.into_iter().next()?;
                Some(CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op: StlCallOp::Stod,
                        args: vec![a],
                    },
                    ty: CppType::Double,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                })
            }
            "sqrt" | "floor" | "ceil" | "fabs" | "sin" | "cos" | "tan" | "log" | "exp"
            | "round" | "trunc" => {
                let a = args.into_iter().next()?;
                let op = match short {
                    "sqrt" => "Sqrt",
                    "floor" => "Floor",
                    "ceil" => "Ceil",
                    "fabs" => "Fabs",
                    "sin" => "Sin",
                    "cos" => "Cos",
                    "tan" => "Tan",
                    "log" => "Log",
                    "exp" => "Exp",
                    "round" => "Round",
                    "trunc" => "Trunc",
                    _ => unreachable!(),
                };
                Some(self.math_call1(op, a, span))
            }
            "pow" | "fmod" | "atan2" => {
                let mut it = args.into_iter();
                let a = it.next()?;
                let b = it.next()?;
                Some(self.math_call2(short, a, b, span))
            }
            "abs" => {
                let a = args.into_iter().next()?;
                Some(self.math_call1("Fabs", a, span))
            }
            "isnan" | "isinf" => {
                let a = args.into_iter().next()?;
                let sym = if short == "isnan" {
                    "__utiny_cpp_isnan"
                } else {
                    "__utiny_cpp_isinf"
                };
                Some(CheckedExpr {
                    kind: CheckedExprKind::CallDirect {
                        mangled: sym.to_owned(),
                        args: vec![a],
                    },
                    ty: CppType::Bool,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                })
            }
            "min" | "max" | "clamp" => {
                let ty = args.first().map(|a| a.ty.clone())?;
                let op = match short {
                    "min" => StlCallOp::AlgoMin(ty.clone()),
                    "max" => StlCallOp::AlgoMax(ty.clone()),
                    _ => StlCallOp::AlgoClamp(ty.clone()),
                };
                Some(CheckedExpr {
                    kind: CheckedExprKind::StlOp { op, args },
                    ty,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                })
            }
            "sort" | "stable_sort" | "reverse" | "fill" | "copy" | "transform" | "find"
            | "find_if" | "count" | "count_if" | "lower_bound" | "upper_bound"
            | "binary_search" | "accumulate" => {
                let elem = args.first().and_then(|a| iter_elem_ty(&a.ty));
                let op = match short {
                    "sort" => StlCallOp::AlgoSort(elem.clone().unwrap_or(CppType::Int)),
                    "stable_sort" => {
                        StlCallOp::AlgoStableSort(elem.clone().unwrap_or(CppType::Int))
                    }
                    "reverse" => StlCallOp::AlgoReverse(elem.clone().unwrap_or(CppType::Int)),
                    "fill" => StlCallOp::AlgoFill(elem.clone().unwrap_or(CppType::Int)),
                    "copy" => StlCallOp::AlgoCopy(elem.clone().unwrap_or(CppType::Int)),
                    "transform" => StlCallOp::AlgoTransform(elem.clone().unwrap_or(CppType::Int)),
                    "find" => StlCallOp::AlgoFind(elem.clone().unwrap_or(CppType::Int)),
                    "find_if" => StlCallOp::AlgoFindIf(elem.clone().unwrap_or(CppType::Int)),
                    "count" => StlCallOp::AlgoCount(elem.clone().unwrap_or(CppType::Int)),
                    "count_if" => StlCallOp::AlgoCountIf(elem.clone().unwrap_or(CppType::Int)),
                    "lower_bound" => {
                        StlCallOp::AlgoLowerBound(elem.clone().unwrap_or(CppType::Int))
                    }
                    "upper_bound" => {
                        StlCallOp::AlgoUpperBound(elem.clone().unwrap_or(CppType::Int))
                    }
                    "binary_search" => {
                        StlCallOp::AlgoBinarySearch(elem.clone().unwrap_or(CppType::Int))
                    }
                    "accumulate" => StlCallOp::AlgoAccumulate(elem.clone().unwrap_or(CppType::Int)),
                    _ => unreachable!(),
                };
                let rt = match short {
                    "find" | "find_if" | "lower_bound" | "upper_bound" => {
                        args.first().map(|a| a.ty.clone())?
                    }
                    "count" | "count_if" => CppType::Long,
                    "binary_search" => CppType::Bool,
                    "accumulate" => args.get(2).map(|a| a.ty.clone())?,
                    _ => CppType::Void,
                };
                Some(CheckedExpr {
                    kind: CheckedExprKind::StlOp { op, args },
                    ty: rt,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                })
            }
            "back_inserter" => {
                let a = args.into_iter().next()?;
                let elem = match &a.ty {
                    CppType::Class(cn) => {
                        match self.s.classes.get(cn).and_then(|c| c.stl_kind.clone()) {
                            Some(StlKind::Vector(e)) => e,
                            _ => CppType::Error,
                        }
                    }
                    _ => CppType::Error,
                };
                Some(CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op: StlCallOp::BackInserter(elem.clone()),
                        args: vec![a],
                    },
                    ty: CppType::Class(format!("std::back_insert_iterator<{}>", elem.display())),
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                })
            }
            _ => None,
        }
    }

    pub(crate) fn math_call1(&mut self, op: &str, a: CheckedExpr, span: &Span) -> CheckedExpr {
        let sym = match op {
            "Sqrt" => "__utiny_cpp_sqrt",
            "Floor" => "__utiny_cpp_floor",
            "Ceil" => "__utiny_cpp_ceil",
            "Fabs" => "__utiny_cpp_fabs",
            "Sin" => "__utiny_cpp_sin",
            "Cos" => "__utiny_cpp_cos",
            "Tan" => "__utiny_cpp_tan",
            "Log" => "__utiny_cpp_log",
            "Exp" => "__utiny_cpp_exp",
            "Round" => "__utiny_cpp_round",
            "Trunc" => "__utiny_cpp_trunc",
            _ => "__utiny_cpp_fabs",
        };
        CheckedExpr {
            kind: CheckedExprKind::CallDirect {
                mangled: sym.to_owned(),
                args: vec![a],
            },
            ty: CppType::Double,
            cat: ValueCat::PRValue,
            span: span.clone(),
        }
    }
}

// --- ck ---
// ============================================================================
// Expression entry
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn expr(&mut self, e: &Expr) -> CheckedExpr {
        match &e.kind {
            ExprKind::IntLit { value, suffix } => {
                let v = *value;
                let (ty, signed) = match suffix {
                    IntSuffix::None => {
                        if v <= i32::MAX as u128 {
                            (CppType::Int, true)
                        } else {
                            (CppType::Long, true)
                        }
                    }
                    IntSuffix::U => (CppType::UInt, false),
                    IntSuffix::L => (CppType::Long, true),
                    IntSuffix::UL => (CppType::ULong, false),
                    IntSuffix::LL => (CppType::LongLong, true),
                    IntSuffix::ULL => (CppType::ULongLong, false),
                };
                let kind = if signed || v <= i64::MAX as u128 {
                    CheckedExprKind::IntLit(v as i64)
                } else {
                    CheckedExprKind::UIntLit(v as u64)
                };
                CheckedExpr {
                    kind,
                    ty,
                    cat: ValueCat::PRValue,
                    span: e.span.clone(),
                }
            }
            ExprKind::FloatLit { value, is_f32 } => CheckedExpr {
                kind: CheckedExprKind::FloatLit(*value),
                ty: if *is_f32 {
                    CppType::Float
                } else {
                    CppType::Double
                },
                cat: ValueCat::PRValue,
                span: e.span.clone(),
            },
            ExprKind::BoolLit(b) => CheckedExpr {
                kind: CheckedExprKind::BoolLit(*b),
                ty: CppType::Bool,
                cat: ValueCat::PRValue,
                span: e.span.clone(),
            },
            ExprKind::CharLit(c) => CheckedExpr {
                kind: CheckedExprKind::CharLit(*c),
                ty: CppType::Char,
                cat: ValueCat::PRValue,
                span: e.span.clone(),
            },
            ExprKind::StrLit(bytes) => CheckedExpr {
                kind: CheckedExprKind::StrLit(bytes.clone()),
                ty: CppType::Class("std::string".to_owned()),
                cat: ValueCat::PRValue,
                span: e.span.clone(),
            },
            ExprKind::Nullptr => CheckedExpr {
                kind: CheckedExprKind::Nullptr,
                ty: CppType::NullptrT,
                cat: ValueCat::PRValue,
                span: e.span.clone(),
            },
            ExprKind::This => {
                let Some(cc) = &self.this_class else {
                    self.err(
                        "E-CPP-BIND",
                        &e.span,
                        "`this` used outside of a non-static member function",
                        "use `this` only inside class member functions",
                    );
                    return self.error_expr(&e.span);
                };
                CheckedExpr {
                    kind: CheckedExprKind::This,
                    ty: CppType::Class(cc.clone()),
                    cat: ValueCat::PRValue,
                    span: e.span.clone(),
                }
            }
            ExprKind::Ident(qn) => self.ident(qn, &e.span),
            ExprKind::Unary { op, expr } => self.unary(*op, expr, &e.span),
            ExprKind::PostIncDec { is_inc, expr } => self.post_incdec(*is_inc, expr, &e.span),
            ExprKind::Binary { op, lhs, rhs } => self.binary(*op, lhs, rhs, &e.span),
            ExprKind::Assign { op, lhs, rhs } => self.assign(*op, lhs, rhs, &e.span),
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                let c = self.expr(cond);
                let c = self.to_bool(c, &cond.span);
                let t = self.expr(then_expr);
                let el = self.expr(else_expr);
                let rt = common_type(&t.ty, &el.ty);
                let t = self.convert(t, &rt, &then_expr.span);
                let el = self.convert(el, &rt, &else_expr.span);
                CheckedExpr {
                    kind: CheckedExprKind::Ternary {
                        cond: Box::new(c),
                        then_expr: Box::new(t),
                        else_expr: Box::new(el),
                    },
                    ty: rt,
                    cat: ValueCat::PRValue,
                    span: e.span.clone(),
                }
            }
            ExprKind::Call { callee, args } => self.call(callee, args, &e.span),
            ExprKind::Member {
                base,
                is_arrow,
                name,
                template_args: _,
                member_span,
            } => self.member(base, *is_arrow, name, member_span, &e.span, false),
            ExprKind::Index { base, index } => self.index(base, index, &e.span),
            ExprKind::Cast { kind, target, expr } => self.cast(kind, target, expr, &e.span),
            ExprKind::Construct {
                ty,
                args,
                is_brace: _,
            } => {
                let target = self.s.resolve_type(ty);
                let checked: Vec<CheckedExpr> = args.iter().map(|x| self.expr(x)).collect();
                self.construct_value(&target, checked, &e.span)
            }
            ExprKind::InitList(elems) => {
                let checked: Vec<CheckedExpr> = elems.iter().map(|x| self.expr(x)).collect();
                CheckedExpr {
                    kind: CheckedExprKind::InitList(checked),
                    ty: CppType::InitList(Box::new(CppType::Error)),
                    cat: ValueCat::PRValue,
                    span: e.span.clone(),
                }
            }
            ExprKind::New {
                ty,
                args,
                is_array,
                array_len,
            } => self.new_expr(ty, args, *is_array, array_len.as_deref(), &e.span),
            ExprKind::Delete { expr, is_array } => {
                let target = self.expr(expr);
                let elem = match &target.ty {
                    CppType::Pointer { pointee, .. } => (**pointee).clone(),
                    _ => CppType::Error,
                };
                let dtor = self.s.dtor_for_type(&elem);
                CheckedExpr {
                    kind: CheckedExprKind::DeleteObj {
                        expr: Box::new(target),
                        elem_ty: elem,
                        dtor_mangled: dtor,
                        is_virtual_dtor: false,
                        is_array: *is_array,
                    },
                    ty: CppType::Void,
                    cat: ValueCat::PRValue,
                    span: e.span.clone(),
                }
            }
            ExprKind::SizeofType(te) => {
                let t = self.s.resolve_type(te);
                let sz = self.s.approx_sizeof(&t);
                CheckedExpr {
                    kind: CheckedExprKind::IntLit(sz as i64),
                    ty: CppType::ULong,
                    cat: ValueCat::PRValue,
                    span: e.span.clone(),
                }
            }
            ExprKind::SizeofExpr(inner) => {
                let ce = self.expr(inner);
                let sz = self.s.approx_sizeof(&ce.ty);
                CheckedExpr {
                    kind: CheckedExprKind::IntLit(sz as i64),
                    ty: CppType::ULong,
                    cat: ValueCat::PRValue,
                    span: e.span.clone(),
                }
            }
            ExprKind::Lambda {
                capture_default,
                captures,
                params,
                ret_type,
                body,
            } => self.lambda(
                capture_default,
                captures,
                params,
                ret_type.as_ref(),
                body,
                &e.span,
            ),
            ExprKind::ThrowExpr(inner) => {
                let _ = inner;
                self.err(
                    "E-CPP-SYNTAX",
                    &e.span,
                    "`throw` is only supported as a statement",
                    "use a `throw expr;` statement",
                );
                self.error_expr(&e.span)
            }
        }
    }

    #[allow(clippy::wrong_self_convention)]
    pub(crate) fn to_bool(&mut self, e: CheckedExpr, span: &Span) -> CheckedExpr {
        if e.ty == CppType::Bool || e.ty == CppType::Error {
            return e;
        }
        // Class types with operator bool (unique_ptr/shared_ptr/optional)
        if let CppType::Class(cn) = &e.ty {
            let stl = self.s.classes.get(cn).and_then(|c| c.stl_kind.clone());
            let op = match stl {
                Some(StlKind::UniquePtr(inner)) => Some(StlCallOp::UniqueBool(inner)),
                Some(StlKind::SharedPtr(inner)) => Some(StlCallOp::SharedBool(inner)),
                Some(StlKind::Optional(inner)) => Some(StlCallOp::OptHasValue(inner)),
                _ => None,
            };
            if let Some(op) = op {
                return CheckedExpr {
                    kind: CheckedExprKind::StlOp { op, args: vec![e] },
                    ty: CppType::Bool,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
            }
        }
        if e.ty.is_arithmetic()
            || matches!(
                e.ty,
                CppType::Pointer { .. } | CppType::NullptrT | CppType::Enum(_)
            )
        {
            return CheckedExpr {
                kind: CheckedExprKind::Cast {
                    from: e.ty.clone(),
                    expr: Box::new(e),
                    to: CppType::Bool,
                },
                ty: CppType::Bool,
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        self.err(
            "E-CPP-BIND",
            span,
            format!(
                "expression of type '{}' is not convertible to bool",
                e.ty.display()
            ),
            "use a comparison or an arithmetic/pointer expression as the condition",
        );
        e
    }
}

// --- ck_fill_defaults ---
impl<'s, 'a> Ck<'s, 'a> {
    /// N-33 [dcl.fct.default]: check parameter default expressions with the
    /// full function environment and publish them on the MethodInfo —
    /// in-class registration runs before any expression environment exists,
    /// so `MethodInfo.default_args` starts empty and member calls cannot
    /// fill omitted trailing arguments.
    pub(crate) fn fill_param_defaults(&mut self, decl: &FuncDecl, method: Option<(&str, usize)>) {
        let Some((cname, midx)) = method else {
            return;
        };
        let defaults: Vec<Option<CheckedExpr>> = decl
            .params
            .iter()
            .map(|p| p.default.as_ref().map(|d| self.expr(d)))
            .collect();
        let Some(ci) = self.s.classes.get_mut(cname) else {
            return;
        };
        let Some(mi) = ci.methods.get_mut(midx) else {
            return;
        };
        if mi.default_args.is_empty() {
            mi.default_args = defaults;
        }
    }
}

// --- construct_value ---
// ============================================================================
// Conversions & construction
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn construct_value(
        &mut self,
        ty: &CppType,
        mut args: Vec<CheckedExpr>,
        span: &Span,
    ) -> CheckedExpr {
        match ty {
            CppType::Class(cn) => {
                // Abstract check
                if let Some(ci) = self.s.classes.get(cn) {
                    if ci.is_abstract() && ci.stl_kind.is_none() {
                        let related: Vec<utiny_base::diagnostic::RelatedSpan> = ci
                            .abstract_methods
                            .iter()
                            .map(|(m, sp)| {
                                utiny_base::diagnostic::RelatedSpan::new(
                                    self.s.file.to_owned(),
                                    sp.start,
                                    sp.end,
                                    format!("pure virtual function '{m}' declared here"),
                                )
                            })
                            .collect();
                        self.err_rel(
                            "E-CPP-ABSTRACT-INST",
                            span,
                            format!("cannot instantiate abstract class '{cn}'"),
                            "override all pure virtual functions or use a derived class",
                            related,
                        );
                        return self.error_expr(span);
                    }
                }
                // std::string from const char* or empty
                if cn == "std::string" {
                    if args.is_empty() {
                        return CheckedExpr {
                            kind: CheckedExprKind::StrLit(Vec::new()),
                            ty: ty.clone(),
                            cat: ValueCat::PRValue,
                            span: span.clone(),
                        };
                    }
                    if args.len() == 1 {
                        return self.to_string_type(args.remove(0), span);
                    }
                }
                // STL class special constructions
                let stl = self.s.classes.get(cn).and_then(|c| c.stl_kind.clone());
                match stl {
                    Some(StlKind::Vector(elem)) => {
                        if args.is_empty() {
                            return CheckedExpr {
                                kind: CheckedExprKind::StlOp {
                                    op: StlCallOp::VecNew(elem),
                                    args: vec![],
                                },
                                ty: ty.clone(),
                                cat: ValueCat::PRValue,
                                span: span.clone(),
                            };
                        }
                        if args.len() == 1 {
                            if let CheckedExprKind::InitList(elems) = &args[0].kind.clone() {
                                let conv: Vec<CheckedExpr> = elems
                                    .iter()
                                    .map(|e| self.convert(e.clone(), &elem, span))
                                    .collect();
                                return CheckedExpr {
                                    kind: CheckedExprKind::StlOp {
                                        op: StlCallOp::VecNew(elem),
                                        args: conv,
                                    },
                                    ty: ty.clone(),
                                    cat: ValueCat::PRValue,
                                    span: span.clone(),
                                };
                            }
                        }
                    }
                    Some(StlKind::Array(elem, _)) => {
                        if args.len() == 1 {
                            if let CheckedExprKind::InitList(elems) = &args[0].kind.clone() {
                                let conv: Vec<CheckedExpr> = elems
                                    .iter()
                                    .map(|e| self.convert(e.clone(), &elem, span))
                                    .collect();
                                return CheckedExpr {
                                    kind: CheckedExprKind::InitList(conv),
                                    ty: ty.clone(),
                                    cat: ValueCat::PRValue,
                                    span: span.clone(),
                                };
                            }
                        }
                    }
                    Some(StlKind::Map(k, v)) | Some(StlKind::UnorderedMap(k, v)) => {
                        if args.is_empty() {
                            return CheckedExpr {
                                kind: CheckedExprKind::StlOp {
                                    op: StlCallOp::MapNew(k, v),
                                    args: vec![],
                                },
                                ty: ty.clone(),
                                cat: ValueCat::PRValue,
                                span: span.clone(),
                            };
                        }
                    }
                    Some(StlKind::Optional(inner)) => {
                        if args.is_empty() {
                            return CheckedExpr {
                                kind: CheckedExprKind::StlOp {
                                    op: StlCallOp::OptNone(inner),
                                    args: vec![],
                                },
                                ty: ty.clone(),
                                cat: ValueCat::PRValue,
                                span: span.clone(),
                            };
                        }
                        if args.len() == 1 {
                            let a = self.convert(args.remove(0), &inner, span);
                            return CheckedExpr {
                                kind: CheckedExprKind::StlOp {
                                    op: StlCallOp::OptSome(inner),
                                    args: vec![a],
                                },
                                ty: ty.clone(),
                                cat: ValueCat::PRValue,
                                span: span.clone(),
                            };
                        }
                    }
                    Some(StlKind::UniquePtr(inner)) => {
                        if args.is_empty() {
                            return CheckedExpr {
                                kind: CheckedExprKind::StlOp {
                                    op: StlCallOp::UniqueNull(inner),
                                    args: vec![],
                                },
                                ty: ty.clone(),
                                cat: ValueCat::PRValue,
                                span: span.clone(),
                            };
                        }
                    }
                    Some(StlKind::SharedPtr(inner)) => {
                        if args.is_empty() {
                            return CheckedExpr {
                                kind: CheckedExprKind::StlOp {
                                    op: StlCallOp::SharedNull(inner),
                                    args: vec![],
                                },
                                ty: ty.clone(),
                                cat: ValueCat::PRValue,
                                span: span.clone(),
                            };
                        }
                    }
                    Some(StlKind::Pair(a, b)) if args.len() == 2 => {
                        let ca = self.convert(args.remove(0), &a, span);
                        let cb = self.convert(args.remove(0), &b, span);
                        return CheckedExpr {
                            kind: CheckedExprKind::StlOp {
                                op: StlCallOp::PairMake(a, b),
                                args: vec![ca, cb],
                            },
                            ty: ty.clone(),
                            cat: ValueCat::PRValue,
                            span: span.clone(),
                        };
                    }
                    _ => {}
                }
                // Aggregate initialization `FixedSum<int,3>{{1,2,3}}`
                if args.len() == 1 {
                    if let CheckedExprKind::InitList(elems) = &args[0].kind.clone() {
                        let ci = self.s.classes.get(cn).cloned();
                        if let Some(ci) = ci {
                            if ci.fields.len() == 1 && ci.methods.iter().all(|m| !m.is_ctor) {
                                let fty = ci.fields[0].ty.clone();
                                let conv: Vec<CheckedExpr> = elems
                                    .iter()
                                    .map(|e| self.convert(e.clone(), &fty_elem(&fty), span))
                                    .collect();
                                return CheckedExpr {
                                    kind: CheckedExprKind::Construct {
                                        class_name: cn.clone(),
                                        ctor_mangled: None,
                                        args: vec![CheckedExpr {
                                            kind: CheckedExprKind::InitList(conv),
                                            ty: fty,
                                            cat: ValueCat::PRValue,
                                            span: span.clone(),
                                        }],
                                        is_aggregate: true,
                                    },
                                    ty: ty.clone(),
                                    cat: ValueCat::PRValue,
                                    span: span.clone(),
                                };
                            }
                        }
                    }
                }
                let ctor = self.resolve_ctor(cn, &mut args, span);
                CheckedExpr {
                    kind: CheckedExprKind::Construct {
                        class_name: cn.clone(),
                        ctor_mangled: ctor,
                        args,
                        is_aggregate: false,
                    },
                    ty: ty.clone(),
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                }
            }
            CppType::Array { .. } => {
                if args.len() == 1 {
                    if let CheckedExprKind::InitList(_) = &args[0].kind {
                        return args.remove(0);
                    }
                }
                CheckedExpr {
                    kind: CheckedExprKind::InitList(args),
                    ty: ty.clone(),
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                }
            }
            _ => {
                // Scalar functional cast: int(x), double(x)
                if args.len() == 1 {
                    let a = args.remove(0);
                    return self.convert(a, ty, span);
                }
                self.zero_value(ty, span)
            }
        }
    }
}

// --- convert ---
/// What one conversion family did: either it produced the converted
/// expression, or the expression passed through and the caller keeps trying
/// the remaining families.
enum Converted {
    Done(CheckedExpr),
    Pass(CheckedExpr),
}

impl From<CheckedExpr> for Converted {
    fn from(expr: CheckedExpr) -> Self {
        Converted::Done(expr)
    }
}

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn convert(&mut self, e: CheckedExpr, to: &CppType, span: &Span) -> CheckedExpr {
        let from = e.ty.clone();
        // unique_ptr copy is always a hard error, even when types match exactly
        if let (CppType::Class(fc), CppType::Class(tc)) = (&from, to) {
            if fc == tc {
                if let Some(StlKind::UniquePtr(inner)) =
                    self.s.classes.get(fc).and_then(|c| c.stl_kind.clone())
                {
                    // Only lvalue copies are ill-formed; prvalue/xvalue results
                    // (e.g. from std::make_unique) move/elide.
                    if e.cat == ValueCat::LValue {
                        self.err(
                            "E-CPP-DELETED-FN",
                            span,
                            format!("cannot copy std::unique_ptr<{}>", inner.display()),
                            "use `std::move(...)` to transfer unique ownership",
                        );
                        return e;
                    }
                    // Move: steal the pointer
                    return CheckedExpr {
                        kind: CheckedExprKind::StlOp {
                            op: StlCallOp::UniqueGet(inner),
                            args: vec![e],
                        },
                        ty: to.clone(),
                        cat: ValueCat::PRValue,
                        span: span.clone(),
                    };
                }
            }
        }
        // Same-class copy/move construction: resolve the best ctor (copy for
        // lvalues, move for rvalues) whenever the class declares constructors.
        if from == *to {
            if let (CppType::Class(fc), CppType::Class(_)) = (&from, to) {
                let cn = fc.clone();
                // shared_ptr copies from an lvalue bump the strong refcount;
                // prvalue/xvalue results (e.g. make_shared) move, not clone.
                if e.cat == ValueCat::LValue {
                    if let Some(StlKind::SharedPtr(inner)) =
                        self.s.classes.get(&cn).and_then(|c| c.stl_kind.clone())
                    {
                        return CheckedExpr {
                            kind: CheckedExprKind::StlOp {
                                op: StlCallOp::SharedClone(inner),
                                args: vec![e],
                            },
                            ty: to.clone(),
                            cat: ValueCat::PRValue,
                            span: span.clone(),
                        };
                    }
                }
                let has_ctors = self
                    .s
                    .classes
                    .get(&cn)
                    .is_some_and(|ci| ci.methods.iter().any(|m| m.is_ctor));
                if has_ctors {
                    let mut args = vec![e];
                    if let Some(ctor) = self.resolve_ctor(&cn, &mut args, span) {
                        return CheckedExpr {
                            kind: CheckedExprKind::Construct {
                                class_name: cn.clone(),
                                ctor_mangled: Some(ctor),
                                args,
                                is_aggregate: false,
                            },
                            ty: to.clone(),
                            cat: ValueCat::PRValue,
                            span: span.clone(),
                        };
                    }
                    return args
                        .into_iter()
                        .next()
                        .unwrap_or_else(|| self.error_expr(span));
                }
            }
            return e;
        }
        if from == CppType::Error || *to == CppType::Error {
            return e;
        }
        let e = match self.convert_reference(e, &from, to, span) {
            Converted::Done(done) => return done,
            Converted::Pass(e) => e,
        };
        // Nullptr -> pointer
        if matches!(from, CppType::NullptrT) && matches!(to, CppType::Pointer { .. }) {
            return CheckedExpr {
                kind: CheckedExprKind::Cast {
                    expr: Box::new(e),
                    from,
                    to: to.clone(),
                },
                ty: to.clone(),
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        let from_b = from.strip_ref().clone();
        let e = match self.convert_smart_pointer_upcast(e, &from_b, to, span) {
            Converted::Done(done) => return done,
            Converted::Pass(e) => e,
        };
        // Same class: copy/move construction (strip source references)
        if let (CppType::Class(fc), CppType::Class(tc)) = (&from_b, to) {
            if fc == tc {
                if let CppType::Class(cn) = to {
                    let stl = self.s.classes.get(cn).and_then(|c| c.stl_kind.clone());
                    let _ = stl;
                    // Class copy: if source is xvalue/prvalue and no user copy ctor -> bitcopy OK
                    if e.cat == ValueCat::PRValue && !self.class_has_user_copy_ctor(cn) {
                        return e;
                    }
                    if e.cat == ValueCat::XValue && !self.class_has_user_copy_ctor(cn) {
                        return e;
                    }
                    // Otherwise invoke copy ctor
                    let mut args = vec![e];
                    if let Some(ctor) = self.resolve_ctor(cn, &mut args, span) {
                        return CheckedExpr {
                            kind: CheckedExprKind::Construct {
                                class_name: cn.clone(),
                                ctor_mangled: Some(ctor),
                                args,
                                is_aggregate: false,
                            },
                            ty: to.clone(),
                            cat: ValueCat::PRValue,
                            span: span.clone(),
                        };
                    }
                    return args
                        .into_iter()
                        .next()
                        .unwrap_or_else(|| self.error_expr(span));
                }
            }
            // Derived class -> base class value (pointer/ref slicing not allowed; pointers only)
        }
        let e = match self.convert_derived_ptr(e, &from, to, span) {
            Converted::Done(done) => return done,
            Converted::Pass(e) => e,
        };
        let e = match self.convert_optional(e, &from, to, span) {
            Converted::Done(done) => return done,
            Converted::Pass(e) => e,
        };
        let e = match self.convert_string(e, &from_b, to, span) {
            Converted::Done(done) => return done,
            Converted::Pass(e) => e,
        };
        match self.convert_numeric(e, &from, to, span) {
            Converted::Done(done) => done,
            Converted::Pass(e) => e,
        }
    }
}

// --- pointer ---
impl<'s, 'a> Ck<'s, 'a> {
    /// Binds a reference target directly: identity, derived-to-base, and the
    /// const-reference case that may bind a converted temporary.
    fn convert_reference(
        &mut self,
        e: CheckedExpr,
        from: &CppType,
        to: &CppType,
        span: &Span,
    ) -> Converted {
        // Reference target: bind directly
        if to.is_ref() {
            let inner = to.strip_ref();
            if from.strip_ref() == inner {
                return e.into();
            }
            // Derived -> base reference
            if let (CppType::Class(fc), CppType::Class(tc)) = (from.strip_ref(), inner) {
                if fc != tc {
                    if let Some(path) = self.s.find_base_path(fc, tc) {
                        let cat = e.cat;
                        return CheckedExpr {
                            kind: CheckedExprKind::DerivedToBasePtr {
                                expr: Box::new(e),
                                base_path: path,
                                target_ptr_ty: (*inner).clone(),
                            },
                            ty: to.clone(),
                            cat,
                            span: span.clone(),
                        }
                        .into();
                    }
                }
            }
            // const ref binds converted temporaries (e.g. const char* -> std::string)
            if let CppType::LValueRef { is_const: true, .. } = to {
                let conv = self.convert(e, inner, span);
                return conv.into();
            }
            return e.into();
        }
        Converted::Pass(e)
    }

    /// Upcasts std::unique_ptr<Derived> to std::unique_ptr<Base> and the shared
    /// pointer equivalent.
    fn convert_smart_pointer_upcast(
        &mut self,
        e: CheckedExpr,
        from_b: &CppType,
        to: &CppType,
        span: &Span,
    ) -> Converted {
        if let (CppType::Class(fc), CppType::Class(tc)) = (from_b, to) {
            if fc != tc {
                let from_stl = self.s.classes.get(fc).and_then(|c| c.stl_kind.clone());
                let to_stl = self.s.classes.get(tc).and_then(|c| c.stl_kind.clone());
                if let (Some(from_k), Some(to_k)) = (from_stl, to_stl) {
                    match (&from_k, &to_k) {
                        (StlKind::UniquePtr(fe), StlKind::UniquePtr(te))
                        | (StlKind::SharedPtr(fe), StlKind::SharedPtr(te)) => {
                            let fcn = match fe {
                                CppType::Class(n) => n.clone(),
                                _ => return e.into(),
                            };
                            let tcn = match te {
                                CppType::Class(n) => n.clone(),
                                _ => return e.into(),
                            };
                            if self.s.is_derived_from(&fcn, &tcn) {
                                let path = self.s.find_base_path(&fcn, &tcn).unwrap_or_default();
                                let op = if matches!(from_k, StlKind::UniquePtr(_)) {
                                    StlCallOp::UniqueUpcast {
                                        from_elem: fe.clone(),
                                        to_elem: te.clone(),
                                        base_field_path: path,
                                    }
                                } else {
                                    StlCallOp::SharedUpcast {
                                        from_elem: fe.clone(),
                                        to_elem: te.clone(),
                                        base_field_path: path,
                                    }
                                };
                                return CheckedExpr {
                                    kind: CheckedExprKind::StlOp { op, args: vec![e] },
                                    ty: to.clone(),
                                    cat: ValueCat::PRValue,
                                    span: span.clone(),
                                }
                                .into();
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        Converted::Pass(e)
    }

    /// Converts a pointer to a derived class into a pointer to a base class.
    fn convert_derived_ptr(
        &mut self,
        e: CheckedExpr,
        from: &CppType,
        to: &CppType,
        span: &Span,
    ) -> Converted {
        // Derived ptr -> base ptr (compare pointee classes)
        if let (CppType::Pointer { pointee: fp, .. }, CppType::Pointer { pointee: tp, .. }) =
            (from, to)
        {
            if let (CppType::Class(fc), CppType::Class(tc)) = ((**fp).clone(), (**tp).clone()) {
                if fc != tc {
                    if let Some(path) = self.s.find_base_path(&fc, &tc) {
                        return CheckedExpr {
                            kind: CheckedExprKind::DerivedToBasePtr {
                                expr: Box::new(e),
                                base_path: path,
                                target_ptr_ty: to.clone(),
                            },
                            ty: to.clone(),
                            cat: ValueCat::PRValue,
                            span: span.clone(),
                        }
                        .into();
                    }
                }
            }
            return e.into();
        }
        Converted::Pass(e)
    }
}

// --- scalar ---
impl<'s, 'a> Ck<'s, 'a> {
    /// Wraps a value into std::optional<T> or builds nullopt.
    fn convert_optional(
        &mut self,
        e: CheckedExpr,
        from: &CppType,
        to: &CppType,
        span: &Span,
    ) -> Converted {
        // std::optional<T> from T or nullopt
        if let CppType::Class(cn) = to {
            if let Some(StlKind::Optional(inner)) =
                self.s.classes.get(cn).and_then(|c| c.stl_kind.clone())
            {
                if matches!(from, CppType::Class(rc) if rc == "std::nullopt_t") {
                    return CheckedExpr {
                        kind: CheckedExprKind::StlOp {
                            op: StlCallOp::OptNone(inner),
                            args: vec![],
                        },
                        ty: to.clone(),
                        cat: ValueCat::PRValue,
                        span: span.clone(),
                    }
                    .into();
                }
                if from.strip_ref() != &inner {
                    let _ = inner;
                } else {
                    let conv = self.convert(e, &inner, span);
                    return CheckedExpr {
                        kind: CheckedExprKind::StlOp {
                            op: StlCallOp::OptSome(inner.clone()),
                            args: vec![conv],
                        },
                        ty: to.clone(),
                        cat: ValueCat::PRValue,
                        span: span.clone(),
                    }
                    .into();
                }
            }
        }
        Converted::Pass(e)
    }

    /// Converts std::string to const char* and back.
    fn convert_string(
        &mut self,
        e: CheckedExpr,
        from_b: &CppType,
        to: &CppType,
        span: &Span,
    ) -> Converted {
        // std::string -> const char*
        let from_is_str =
            matches!(from_b, CppType::Class(cn) if cn == "std::string" || cn == "std::string_view");
        let to_is_cstr =
            matches!(to, CppType::Pointer { pointee, .. } if matches!(**pointee, CppType::Char));
        if from_is_str && to_is_cstr {
            return CheckedExpr {
                kind: CheckedExprKind::StlOp {
                    op: StlCallOp::StrCStr,
                    args: vec![e],
                },
                ty: to.clone(),
                cat: ValueCat::PRValue,
                span: span.clone(),
            }
            .into();
        }
        // const char* -> std::string
        let to_is_string =
            matches!(to, CppType::Class(cn) if cn == "std::string" || cn == "std::string_view");
        if to_is_string {
            let from_is_str = matches!(from_b, CppType::Class(cn) if cn == "std::string" || cn == "std::string_view");
            if from_is_str {
                return e.into();
            }
            return self.to_string_type(e, span).into();
        }
        Converted::Pass(e)
    }

    /// Converts between arithmetic, enum, and pointer-to-bool targets and warns
    /// about implicit narrowing.
    fn convert_numeric(
        &mut self,
        e: CheckedExpr,
        from: &CppType,
        to: &CppType,
        span: &Span,
    ) -> Converted {
        // Numeric/enum conversions
        if (from.is_arithmetic() && to.is_arithmetic())
            || (matches!(from, CppType::Enum(_)) && to.is_int())
            || (from.is_int() && matches!(to, CppType::Enum(_)))
            || (matches!(from, CppType::Pointer { .. }) && *to == CppType::Bool)
        {
            // Implicit narrowing warning (explicit static_cast is exempt)
            let narrowing = (from.is_float() && to.is_int())
                || (from.is_int()
                    && to.is_int()
                    && from.bit_width() > to.bit_width()
                    && *to != CppType::Bool);
            if narrowing
                && !matches!(
                    e.kind,
                    CheckedExprKind::Cast { .. }
                        | CheckedExprKind::IntLit(_)
                        | CheckedExprKind::UIntLit(_)
                )
            {
                self.warn(
                    "W-CPP-IMPLICIT-NARROWING",
                    span,
                    format!(
                        "implicit conversion from '{}' to '{}' may lose precision",
                        from.display(),
                        to.display()
                    ),
                    "use `static_cast` to acknowledge the narrowing conversion",
                );
            }
            return CheckedExpr {
                kind: CheckedExprKind::Cast {
                    expr: Box::new(e),
                    from: from.clone(),
                    to: to.clone(),
                },
                ty: to.clone(),
                cat: ValueCat::PRValue,
                span: span.clone(),
            }
            .into();
        }
        Converted::Pass(e)
    }
}

// --- convert_recv_to_base ---
// ============================================================================
// Calls, overload resolution, member access, indexing, casts
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn convert_recv_to_base(
        &mut self,
        recv: CheckedExpr,
        owner: &str,
        span: &Span,
    ) -> CheckedExpr {
        let recv_base = recv.ty.strip_ref().clone();
        let recv_cls: Option<&str> = match &recv_base {
            CppType::Class(rc) => Some(rc.as_str()),
            CppType::Pointer { pointee, .. } => match &**pointee {
                CppType::Class(rc) => Some(rc.as_str()),
                _ => None,
            },
            _ => None,
        };
        if let Some(rc) = recv_cls {
            if rc != owner {
                if let Some(path) = self.s.find_base_path(rc, owner) {
                    let is_ptr = matches!(recv_base, CppType::Pointer { .. });
                    return CheckedExpr {
                        kind: CheckedExprKind::DerivedToBasePtr {
                            expr: Box::new(recv),
                            base_path: path,
                            target_ptr_ty: CppType::Class(owner.to_owned()),
                        },
                        ty: if is_ptr {
                            CppType::Pointer {
                                pointee: Box::new(CppType::Class(owner.to_owned())),
                                is_const: self.this_const,
                            }
                        } else {
                            CppType::Class(owner.to_owned())
                        },
                        cat: if is_ptr {
                            ValueCat::PRValue
                        } else {
                            ValueCat::LValue
                        },
                        span: span.clone(),
                    };
                }
            }
        }
        recv
    }

    pub(crate) fn index(&mut self, base: &Expr, index: &Expr, span: &Span) -> CheckedExpr {
        let b = self.expr(base);
        let i = self.expr(index);
        match b.ty.strip_ref().clone() {
            CppType::Array { elem, len } => {
                // Constant bounds check
                if let CheckedExprKind::IntLit(v) = i.kind {
                    if v < 0 || v as u64 >= len {
                        self.err(
                            "E-CPP-ARRAY-BOUNDS",
                            span,
                            format!("array index {v} is out of bounds for array of size {len}"),
                            "keep the index within [0, N - 1]",
                        );
                    }
                }
                CheckedExpr {
                    kind: CheckedExprKind::ArrayIndex {
                        base: Box::new(b),
                        index: Box::new(i),
                    },
                    ty: (*elem).clone(),
                    cat: ValueCat::LValue,
                    span: span.clone(),
                }
            }
            CppType::Pointer { pointee, .. } => CheckedExpr {
                kind: CheckedExprKind::ArrayIndex {
                    base: Box::new(b),
                    index: Box::new(i),
                },
                ty: (*pointee).clone(),
                cat: ValueCat::LValue,
                span: span.clone(),
            },
            CppType::Class(cn) => {
                let stl = self.s.classes.get(&cn).and_then(|c| c.stl_kind.clone());
                match stl {
                    Some(StlKind::Vector(elem)) => CheckedExpr {
                        kind: CheckedExprKind::StlOp {
                            op: StlCallOp::VecIndex(elem.clone()),
                            args: vec![b, i],
                        },
                        ty: elem,
                        cat: ValueCat::LValue,
                        span: span.clone(),
                    },
                    Some(StlKind::Array(elem, len)) => CheckedExpr {
                        kind: CheckedExprKind::StlOp {
                            op: StlCallOp::ArrIndex(elem.clone(), len),
                            args: vec![b, i],
                        },
                        ty: elem,
                        cat: ValueCat::LValue,
                        span: span.clone(),
                    },
                    Some(StlKind::Map(k, v)) | Some(StlKind::UnorderedMap(k, v)) => {
                        let kc = self.convert(i, &k, span);
                        CheckedExpr {
                            kind: CheckedExprKind::StlOp {
                                op: StlCallOp::MapIndexGetOrInsert(k.clone(), v.clone()),
                                args: vec![b, kc],
                            },
                            ty: v,
                            cat: ValueCat::LValue,
                            span: span.clone(),
                        }
                    }
                    Some(StlKind::String) | Some(StlKind::StringView) => CheckedExpr {
                        kind: CheckedExprKind::StlOp {
                            op: StlCallOp::StrIndex,
                            args: vec![b, i],
                        },
                        ty: CppType::Char,
                        cat: ValueCat::LValue,
                        span: span.clone(),
                    },
                    _ => {
                        // operator[]
                        if let Some(c) = self.try_operator_subscript(b, vec![i], span) {
                            return c;
                        }
                        self.err(
                            "E-CPP-BIND",
                            span,
                            format!("type '{cn}' does not support subscripting"),
                            "provide operator[] or use an array/vector/map/string",
                        );
                        self.error_expr(span)
                    }
                }
            }
            t => {
                self.err(
                    "E-CPP-BIND",
                    span,
                    format!("type '{}' does not support subscripting", t.display()),
                    "subscript requires an array, pointer, vector, map, or string",
                );
                self.error_expr(span)
            }
        }
    }

    pub(crate) fn cast(
        &mut self,
        kind: &CastKind,
        target: &super::ast::TypeExpr,
        expr: &Expr,
        span: &Span,
    ) -> CheckedExpr {
        let to = self.s.resolve_type(target);
        let e = self.expr(expr);
        let from = e.ty.clone();
        match kind {
            CastKind::Const => {
                // const_cast: only adjusts cv-qualifiers
                CheckedExpr {
                    kind: CheckedExprKind::Cast {
                        expr: Box::new(e),
                        from,
                        to: to.clone(),
                    },
                    ty: to,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                }
            }
            CastKind::Reinterpret => {
                if matches!(to, CppType::Pointer { .. }) || matches!(from, CppType::Pointer { .. })
                {
                    CheckedExpr {
                        kind: CheckedExprKind::Cast {
                            expr: Box::new(e),
                            from,
                            to: to.clone(),
                        },
                        ty: to,
                        cat: ValueCat::PRValue,
                        span: span.clone(),
                    }
                } else {
                    self.s.emit_unsupported(
                        span.clone(),
                        "reinterpret_cast_non_pointer",
                        "reinterpret_cast between non-pointer types is outside deterministic VM scope",
                    );
                    self.error_expr(span)
                }
            }
            CastKind::Dynamic => {
                self.s.emit_unsupported(
                    span.clone(),
                    "dynamic_cast",
                    "dynamic_cast (RTTI) is outside deterministic VM scope; use static polymorphism or checked downcasts",
                );
                self.error_expr(span)
            }
            _ => {
                // static_cast / C-style / functional
                // Any type can be cast to void (discarded, e.g. `(void)expr;`).
                if matches!(to, CppType::Void) {
                    return CheckedExpr {
                        kind: CheckedExprKind::Cast {
                            expr: Box::new(e),
                            from,
                            to: to.clone(),
                        },
                        ty: to,
                        cat: ValueCat::PRValue,
                        span: span.clone(),
                    };
                }
                let valid = from.is_arithmetic() && to.is_arithmetic()
                    || matches!(from, CppType::Enum(_)) && to.is_int()
                    || from.is_int() && matches!(to, CppType::Enum(_))
                    || matches!(from, CppType::Pointer { .. })
                        && matches!(to, CppType::Pointer { .. } | CppType::Bool)
                    || matches!(from, CppType::NullptrT) && matches!(to, CppType::Pointer { .. })
                    || from.is_int() && matches!(to, CppType::Pointer { .. })
                    || matches!(from, CppType::Pointer { .. }) && to.is_int()
                    || from == to;
                if !valid {
                    // derived->base or base->derived pointers
                    let fb = from.strip_ref();
                    let tb = to.strip_ref();
                    if let (CppType::Class(fc), CppType::Class(tc)) = (fb, tb) {
                        if self.s.is_derived_from(fc, tc) || self.s.is_derived_from(tc, fc) {
                            return CheckedExpr {
                                kind: CheckedExprKind::Cast {
                                    expr: Box::new(e),
                                    from,
                                    to: to.clone(),
                                },
                                ty: to,
                                cat: ValueCat::PRValue,
                                span: span.clone(),
                            };
                        }
                    }
                    self.err(
                        "E-CPP-BIND",
                        span,
                        format!(
                            "invalid static_cast from '{}' to '{}'",
                            from.display(),
                            to.display()
                        ),
                        "check that the conversion is valid",
                    );
                    return self.error_expr(span);
                }
                CheckedExpr {
                    kind: CheckedExprKind::Cast {
                        expr: Box::new(e),
                        from,
                        to: to.clone(),
                    },
                    ty: to,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                }
            }
        }
    }
}

// --- field_of ---
// ============================================================================
// STL member calls
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn field_of(&mut self, e: CheckedExpr, field: &str, span: &Span) -> CheckedExpr {
        if let CppType::Class(cn) = e.ty.strip_ref() {
            if let Some((owner, fi, path)) = self.s.find_field_in_class(cn, field) {
                let fty = fi.ty.clone();
                let fidx = fi.field_idx;
                let base_path: Vec<usize> = path.clone();
                return CheckedExpr {
                    kind: CheckedExprKind::FieldAccess {
                        base: Box::new(e),
                        is_arrow: false,
                        owner_class: owner,
                        field_idx: fidx,
                        base_path,
                    },
                    // Reference members read transparently: the *value* of
                    // `r` is the value of its bound object (C++ [expr.ref]),
                    // so the checked type strips the reference. Lowering
                    // materializes the deref (lower_field_access Value path).
                    ty: fty.strip_ref().clone(),
                    cat: ValueCat::LValue,
                    span: span.clone(),
                };
            }
        }
        self.error_expr(span)
    }
}

// ============================================================================
// Operator overloading
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn try_operator_method(
        &mut self,
        recv: CheckedExpr,
        op: OpKindRef,
        args: Vec<CheckedExpr>,
        span: &Span,
    ) -> Option<CheckedExpr> {
        let CppType::Class(cname) = recv.ty.strip_ref().clone() else {
            return None;
        };
        let ok = match op {
            OpKindRef::Deref => super::ast::OpKind::Deref,
            OpKindRef::Inc => super::ast::OpKind::Inc,
            OpKindRef::Dec => super::ast::OpKind::Dec,
            OpKindRef::Call => super::ast::OpKind::Call,
        };
        let (mut found, pending_raw): (Vec<MethodInfo>, Vec<Vec<Option<crate::ast::Expr>>>) = {
            let ci = self.s.classes.get(&cname)?;
            let filtered: Vec<(usize, MethodInfo)> = ci
                .methods
                .iter()
                .enumerate()
                .filter(|(_, m)| m.op_kind == Some(ok))
                .map(|(i, m)| (i, m.clone()))
                .collect();
            let raws: Vec<Vec<Option<crate::ast::Expr>>> = filtered
                .iter()
                .map(|(i, m)| {
                    if !m.default_args.is_empty() {
                        return Vec::new();
                    }
                    self.s
                        .pending_method_bodies
                        .iter()
                        .find(|pm| pm.class_name == cname && pm.method_idx == *i)
                        .map(|pm| pm.decl.params.iter().map(|p| p.default.clone()).collect())
                        .unwrap_or_default()
                })
                .collect();
            (filtered.into_iter().map(|(_, m)| m).collect(), raws)
        };
        if found.is_empty() {
            return None;
        }
        // N-33 [dcl.fct.default]: operator() clones are snapshots of the
        // class table; methods whose bodies are still pending carry empty
        // default_args until their body check runs. Check the raw defaults
        // here so implicit-object calls see them immediately.
        for (m, raw) in found.iter_mut().zip(pending_raw) {
            if raw.is_empty() {
                continue;
            }
            let defs: Vec<Option<CheckedExpr>> = raw
                .iter()
                .map(|d| d.as_ref().map(|e| self.expr(e)))
                .collect();
            m.default_args = defs;
        }
        let mname = match op {
            OpKindRef::Deref => "operator*",
            OpKindRef::Inc => "operator++",
            OpKindRef::Dec => "operator--",
            OpKindRef::Call => "operator()",
        };
        Some(self.resolve_method_overload(recv, &cname, mname, found, args, span))
    }

    pub(crate) fn try_operator_binary(
        &mut self,
        op: BinOp,
        l: CheckedExpr,
        r: CheckedExpr,
        span: &Span,
    ) -> Option<CheckedExpr> {
        // Member operator on l (e.g. a + b, a == b, a << b)
        if let CppType::Class(cname) = l.ty.strip_ref().clone() {
            let ok = binop_opkind(op);
            let ci = self.s.classes.get(&cname)?;
            let found: Vec<MethodInfo> = ci
                .methods
                .iter()
                .filter(|m| m.op_kind == Some(ok))
                .cloned()
                .collect();
            if !found.is_empty() {
                let mname = format!("operator{}", binop_symbol(op));
                return Some(self.resolve_method_overload(l, &cname, &mname, found, vec![r], span));
            }
        }
        None
    }
}

fn binop_symbol(op: BinOp) -> &'static str {
    match op {
        BinOp::Add => "+",
        BinOp::Sub => "-",
        BinOp::Mul => "*",
        BinOp::Div => "/",
        BinOp::Mod => "%",
        BinOp::Eq => "==",
        BinOp::Ne => "!=",
        BinOp::Lt => "<",
        BinOp::Le => "<=",
        BinOp::Gt => ">",
        BinOp::Ge => ">=",
        BinOp::Shl => "<<",
        BinOp::Shr => ">>",
        BinOp::BitAnd => "&",
        BinOp::BitOr => "|",
        BinOp::BitXor => "^",
        _ => "?",
    }
}

fn binop_opkind(op: BinOp) -> super::ast::OpKind {
    match op {
        BinOp::Add => super::ast::OpKind::Add,
        BinOp::Sub => super::ast::OpKind::Sub,
        BinOp::Mul => super::ast::OpKind::Mul,
        BinOp::Div => super::ast::OpKind::Div,
        BinOp::Mod => super::ast::OpKind::Mod,
        BinOp::Eq => super::ast::OpKind::Eq,
        BinOp::Ne => super::ast::OpKind::Ne,
        BinOp::Lt => super::ast::OpKind::Lt,
        BinOp::Le => super::ast::OpKind::Le,
        BinOp::Gt => super::ast::OpKind::Gt,
        BinOp::Ge => super::ast::OpKind::Ge,
        BinOp::Shl => super::ast::OpKind::Shl,
        BinOp::Shr => super::ast::OpKind::Shr,
        _ => super::ast::OpKind::Add,
    }
}

// --- ident ---
// ============================================================================
// Identifier resolution
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn ident(&mut self, qn: &QualifiedName, span: &Span) -> CheckedExpr {
        // Single unqualified name: locals, params, captures
        if !qn.global && qn.segments.len() == 1 && qn.segments[0].template_args.is_empty() {
            let name = &qn.segments[0].name;
            return self.ident_unqualified(name, qn, span);
        }
        self.ident_qualified(qn, span)
    }
}

// --- qualified ---
impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn ident_qualified(&mut self, qn: &QualifiedName, span: &Span) -> CheckedExpr {
        // Qualified name: Namespace::member, Class::static, Enum::variant
        let full = qn
            .segments
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>()
            .join("::");
        // Template-id qualified name e.g. `Recur<100>::value`: instantiate the
        // owner class template, then resolve the static member.
        if qn.segments.len() >= 2 && qn.segments.iter().any(|s| !s.template_args.is_empty()) {
            let member_name = qn.segments.last().expect("segments").name.clone();
            let owner_qn = QualifiedName {
                global: qn.global,
                segments: qn.segments[..qn.segments.len() - 1].to_vec(),
                span: qn.span.clone(),
            };
            let owner_ty = self.s.resolve_named_type(&owner_qn);
            if let CppType::Class(cname) = owner_ty {
                if let Some(cv) = self
                    .s
                    .static_class_consts
                    .get(&(cname.clone(), member_name.clone()))
                    .cloned()
                {
                    let ival = cv.as_i64().unwrap_or(0);
                    return CheckedExpr {
                        kind: CheckedExprKind::StaticConst(ival),
                        ty: CppType::Int,
                        cat: ValueCat::PRValue,
                        span: span.clone(),
                    };
                }
            }
            self.err(
                "E-CPP-BIND",
                span,
                format!("use of undeclared qualified name '{full}'"),
                "check namespace qualification and template arguments",
            );
            return self.error_expr(span);
        }
        // std::cout etc.
        match full.as_str() {
            "std::cout" => {
                return CheckedExpr {
                    kind: CheckedExprKind::OStreamRef { is_err: false },
                    ty: CppType::Class("std::ostream".to_owned()),
                    cat: ValueCat::LValue,
                    span: span.clone(),
                };
            }
            "std::cerr" => {
                return CheckedExpr {
                    kind: CheckedExprKind::OStreamRef { is_err: true },
                    ty: CppType::Class("std::ostream".to_owned()),
                    cat: ValueCat::LValue,
                    span: span.clone(),
                };
            }
            "std::endl" => {
                return CheckedExpr {
                    kind: CheckedExprKind::Endl,
                    ty: CppType::Class("std::ostream".to_owned()),
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
            }
            "std::nullopt" => {
                return CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op: StlCallOp::OptNone(CppType::Error),
                        args: vec![],
                    },
                    ty: CppType::Class("std::nullopt_t".to_owned()),
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
            }
            _ => {}
        }
        // Scoped enum constant  e.g. Color::Blue
        let (parent, last) = full
            .rsplit_once("::")
            .map(|(p, l)| (p.to_owned(), l.to_owned()))
            .unwrap_or((String::new(), full.clone()));
        // Enum lookup, honoring using-namespaces (e.g. `Color::Blue` after `using namespace outer::inner`)
        let parent_qn = QualifiedName {
            global: qn.global,
            segments: qn.segments[..qn.segments.len().saturating_sub(1)].to_vec(),
            span: qn.span.clone(),
        };
        let mut enum_parents = vec![parent.clone()];
        enum_parents.extend(self.s.candidate_qualified_names(&parent_qn));
        for ep in &enum_parents {
            if let Some(ei) = self.s.enums.get(ep).cloned() {
                if let Some(v) = ei.variants.get(&last) {
                    return CheckedExpr {
                        kind: CheckedExprKind::StaticConst(*v),
                        ty: CppType::Enum(ep.clone()),
                        cat: ValueCat::PRValue,
                        span: span.clone(),
                    };
                }
            }
        }
        if let Some((en, val)) = self.s.enum_consts.get(&full).cloned() {
            return CheckedExpr {
                kind: CheckedExprKind::StaticConst(val),
                ty: CppType::Enum(en),
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        // Static class constants e.g. std::string::npos. The parent may be
        // a type alias (`using T1 = std::integral_constant<bool, true>`), so
        // resolve it to the underlying class name first ([basic.lookup.qual]).
        let mut const_parent = parent.clone();
        if !self
            .s
            .static_class_consts
            .contains_key(&(const_parent.clone(), last.clone()))
        {
            if let Some(CppType::Class(cls)) = self.s.type_aliases.get(&const_parent) {
                const_parent = cls.clone();
            }
        }
        if let Some(v) = self
            .s
            .static_class_consts
            .get(&(const_parent.clone(), last.clone()))
            .cloned()
        {
            let ty = if matches!(v, ConstVal::UInt(_)) {
                CppType::ULong
            } else {
                CppType::Int
            };
            let ival = v.as_i64().unwrap_or(0);
            return CheckedExpr {
                kind: CheckedExprKind::StaticConst(ival),
                ty,
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        // Class name in construct/call position (e.g., std::runtime_error("x"))
        if self.s.classes.contains_key(&full) {
            return CheckedExpr {
                kind: CheckedExprKind::FuncRef(full.clone()),
                ty: CppType::Error,
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        // std:: free functions (move, make_pair, make_unique, make_shared, sort...)
        if let Some(f) = self.std_free_function(&full, span) {
            return f;
        }
        // Function name (possibly namespace-qualified)
        for cand in self.s.candidate_qualified_names(qn) {
            if self.s.free_funcs.contains_key(cand.as_str())
                || self.s.func_templates.contains_key(cand.as_str())
            {
                return CheckedExpr {
                    kind: CheckedExprKind::FuncRef(cand),
                    ty: CppType::Error,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
            }
        }
        if self.s.free_funcs.contains_key(&full) || self.s.func_templates.contains_key(&full) {
            return CheckedExpr {
                kind: CheckedExprKind::FuncRef(full),
                ty: CppType::Error,
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        self.err(
            "E-CPP-BIND",
            span,
            format!("use of undeclared qualified name '{full}'"),
            "check namespace qualification and #include directives",
        );
        self.error_expr(span)
    }
}

// --- unqualified ---
impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn ident_unqualified(
        &mut self,
        name: &str,
        qn: &QualifiedName,
        span: &Span,
    ) -> CheckedExpr {
        // Well-known std stream objects
        match name {
            "cout" | "std::cout" => {
                return CheckedExpr {
                    kind: CheckedExprKind::OStreamRef { is_err: false },
                    ty: CppType::Class("std::ostream".to_owned()),
                    cat: ValueCat::LValue,
                    span: span.clone(),
                };
            }
            "cerr" | "std::cerr" => {
                return CheckedExpr {
                    kind: CheckedExprKind::OStreamRef { is_err: true },
                    ty: CppType::Class("std::ostream".to_owned()),
                    cat: ValueCat::LValue,
                    span: span.clone(),
                };
            }
            "endl" => {
                return CheckedExpr {
                    kind: CheckedExprKind::Endl,
                    ty: CppType::Class("std::ostream".to_owned()),
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
            }
            _ => {}
        }
        if let Some(a) = self.lookup_alias(name).cloned() {
            let it = CheckedExpr {
                kind: CheckedExprKind::Var(a.container.clone()),
                ty: a.iter_ty.clone(),
                cat: ValueCat::LValue,
                span: span.clone(),
            };
            return CheckedExpr {
                kind: CheckedExprKind::StlOp {
                    op: StlCallOp::IterDeref(a.elem_ty.clone()),
                    args: vec![it],
                },
                ty: a.elem_ty.clone(),
                cat: ValueCat::LValue,
                span: span.clone(),
            };
        }
        if let Some(v) = self.lookup(name) {
            let ty = v.ty.clone();
            let init = v.init;
            let moved = v.moved;
            let known_null = v.known_null;
            let is_param = v.is_param;
            let vspan = v.span.clone();
            if !init {
                self.err_rel(
                    "E-CPP-UNINIT-MEMBER",
                    span,
                    format!("local variable '{name}' is used before it is initialized"),
                    "initialize the variable at declaration",
                    vec![utiny_base::diagnostic::RelatedSpan::new(
                        self.s.file.to_owned(),
                        vspan.start,
                        vspan.end,
                        "declared here without initializer".to_owned(),
                    )],
                );
            }
            if moved {
                let _ = is_param;
                self.warn(
                    "W-CPP-USE-AFTER-MOVE",
                    span,
                    format!("local variable '{name}' is used after being moved from"),
                    "reassign the variable before reading it again",
                );
            }
            let _ = known_null;
            if let Some(v) = self.lookup_mut(name) {
                v.ever_read = true;
            }
            return CheckedExpr {
                kind: CheckedExprKind::Var(name.to_owned()),
                ty,
                cat: ValueCat::LValue,
                span: span.clone(),
            };
        }
        // `this` member implicit access
        if let Some(cc) = &self.this_class.clone() {
            if let Some((owner, fi, path)) = self.s.find_field_in_class(cc, name) {
                let fty = fi.ty.clone();
                let fidx = fi.field_idx;
                let faccess = fi.access;
                let fspan = fi.span;
                let owner_c = owner.clone();
                self.s
                    .check_member_access(&owner, faccess, name, span.clone(), fspan);
                let base_path: Vec<usize> = path.clone();
                return CheckedExpr {
                    kind: CheckedExprKind::FieldAccess {
                        base: Box::new(CheckedExpr {
                            kind: CheckedExprKind::This,
                            ty: CppType::Class(cc.clone()),
                            cat: ValueCat::PRValue,
                            span: span.clone(),
                        }),
                        is_arrow: true,
                        owner_class: owner_c,
                        field_idx: fidx,
                        base_path,
                    },
                    // Reference members read transparently: the *value* of
                    // `r` is the value of its bound object (C++ [expr.ref]),
                    // same as explicit `obj.r` in field_of.rs. Lowering
                    // materializes the deref (lower_field_access ref tails).
                    ty: fty.strip_ref().clone(),
                    cat: ValueCat::LValue,
                    span: span.clone(),
                };
            }
        }
        // Non-type template parameters (e.g., `size_t N` in a template body)
        if let Some(TemplateArgVal::Int(v)) = self.tsubst.get(name) {
            let vv = *v;
            let ty = self
                .tsubst_types
                .get(name)
                .cloned()
                .unwrap_or(CppType::LongLong);
            return CheckedExpr {
                kind: CheckedExprKind::StaticConst(vv),
                ty,
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        // Global variables
        if let Some(gv) = self.s.global_vars.get(name).cloned() {
            return CheckedExpr {
                kind: CheckedExprKind::Var(gv.qualified_name.clone()),
                ty: gv.ty.clone(),
                cat: ValueCat::LValue,
                span: span.clone(),
            };
        }
        // Enum constants (unscoped or scoped via Class::)
        if let Some((en, val)) = self.s.enum_consts.get(name).cloned() {
            return CheckedExpr {
                kind: CheckedExprKind::StaticConst(val),
                ty: CppType::Enum(en),
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        // Static class constants
        let sc = self
            .s
            .static_class_consts
            .iter()
            .find(|((_, m), _)| m == name)
            .map(|((c, _), v)| (c.clone(), v.clone()));
        if let Some((_c, v)) = sc {
            let ival = v.as_i64().unwrap_or(0);
            return CheckedExpr {
                kind: CheckedExprKind::StaticConst(ival),
                ty: CppType::Int,
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        // Function name as value (for direct call handling in `call`)
        if self.s.free_funcs.contains_key(name)
            || self.s.func_templates.contains_key(name)
            || self
                .s
                .using_decls
                .get(name)
                .is_some_and(|q| self.s.free_funcs.contains_key(q.as_str()))
        {
            return CheckedExpr {
                kind: CheckedExprKind::FuncRef(name.to_owned()),
                ty: CppType::Error,
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        // Qualified std:: names without std:: prefix under `using namespace std`
        for cand in self.s.candidate_qualified_names(qn) {
            if let Some(f) = self.std_free_function(&cand, span) {
                return f;
            }
            if self.s.free_funcs.contains_key(cand.as_str())
                || self.s.func_templates.contains_key(cand.as_str())
            {
                return CheckedExpr {
                    kind: CheckedExprKind::FuncRef(cand),
                    ty: CppType::Error,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
            }
        }
        // Class name in construct/call position
        if self.s.classes.contains_key(name) {
            return CheckedExpr {
                kind: CheckedExprKind::FuncRef(name.to_owned()),
                ty: CppType::Error,
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        for cand in self.s.candidate_qualified_names(qn) {
            if self.s.classes.contains_key(cand.as_str()) {
                return CheckedExpr {
                    kind: CheckedExprKind::FuncRef(cand),
                    ty: CppType::Error,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
            }
        }
        if let Some(f) = self.std_free_function(name, span) {
            return f;
        }
        // Typo suggestion (Levenshtein <= 2)
        let mut candidates: Vec<String> = Vec::new();
        for scope in &self.scopes {
            candidates.extend(scope.keys().cloned());
        }
        candidates.extend(self.s.free_funcs.keys().cloned());
        candidates.extend(self.s.global_vars.keys().cloned());
        let best = candidates
            .iter()
            .filter(|c| levenshtein(c, name) <= 2 && c.as_str() != name)
            .min_by_key(|c| levenshtein(c, name))
            .cloned();
        let (msg, help) = match best {
            Some(b) => (
                format!("use of undeclared identifier '{name}'; did you mean '{b}'?"),
                format!("change '{name}' to '{b}'"),
            ),
            None => (
                format!("use of undeclared identifier '{name}'"),
                "declare the identifier before use or check for typos".to_owned(),
            ),
        };
        self.err("E-CPP-BIND", span, msg, help);
        self.error_expr(span)
    }
}

// --- instantiate_func_template ---
// ============================================================================
// Calls, overload resolution, member access, indexing, casts
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn instantiate_func_template(
        &mut self,
        name: &str,
        defs: &[super::sema::FuncTemplateDef],
        args: Vec<CheckedExpr>,
        span: &Span,
        explicit_args: &[TemplateArgVal],
    ) -> CheckedExpr {
        // Deduce template arguments from call arguments
        for def in defs {
            let decl = &def.decl;
            let tparams = &decl.template_params;
            let mut subst: BTreeMap<String, TemplateArgVal> = BTreeMap::new();
            // A trailing parameter whose type is a bare template type
            // parameter is the function parameter pack ([dcl.fct]); it
            // absorbs any number of extra arguments.
            let pack_like = decl
                .params
                .last()
                .map(|p| match &p.ty.kind {
                    // `Ts&&...` parses as RValueRef(Named(Ts)); unwrap one
                    // reference layer before the bare-parameter test.
                    crate::ast::TypeExprKind::RValueRef(inner)
                    | crate::ast::TypeExprKind::LValueRef(inner) => match &inner.kind {
                        crate::ast::TypeExprKind::Named(qn)
                            if qn.segments.len() == 1
                                && qn.segments[0].template_args.is_empty() =>
                        {
                            tparams.iter().any(|t| {
                                matches!(
                                    t,
                                    crate::ast::TemplateParam::Type { name, .. }
                                        if *name == qn.segments[0].name
                                )
                            })
                        }
                        _ => false,
                    },
                    _ => false,
                })
                .unwrap_or(false);
            let min_args = decl.params.iter().filter(|p| p.default.is_none()).count();
            let mut ok = args.len() >= min_args && (args.len() <= decl.params.len() || pack_like);
            if !ok {
                continue;
            }
            for (i, p) in decl.params.iter().enumerate() {
                let Some(a) = args.get(i) else { break };
                collect_deduction(&p.ty, &a.ty, &mut subst);
            }
            // Fill template params: explicit args first, then defaults.
            for (pi, tp) in tparams.iter().enumerate() {
                let pname = match tp {
                    super::ast::TemplateParam::Type { name, .. }
                    | super::ast::TemplateParam::NonType { name, .. } => name,
                };
                if subst.contains_key(pname) {
                    continue;
                }
                if let Some(v) = explicit_args.get(pi) {
                    subst.insert(pname.clone(), v.clone());
                    continue;
                }
                match tp {
                    super::ast::TemplateParam::Type {
                        default: Some(d), ..
                    } => {
                        let t = self.s.resolve_type(d);
                        subst.insert(pname.clone(), TemplateArgVal::Type(t));
                    }
                    super::ast::TemplateParam::NonType {
                        default: Some(d), ..
                    } => {
                        if let Some(v) = self.s.eval_const_expr(d).and_then(|c| c.as_i64()) {
                            subst.insert(pname.clone(), TemplateArgVal::Int(v));
                        } else {
                            ok = false;
                        }
                    }
                    _ => {
                        ok = false;
                    }
                }
            }
            if !ok {
                continue;
            }
            // Canonical instantiated key
            let key_args: Vec<String> = tparams
                .iter()
                .map(|tp| {
                    let pname = match tp {
                        super::ast::TemplateParam::Type { name, .. }
                        | super::ast::TemplateParam::NonType { name, .. } => name,
                    };
                    subst
                        .get(pname)
                        .map(|v| v.display())
                        .unwrap_or_else(|| "?".to_owned())
                })
                .collect();
            let key = format!("{name}<{}>", key_args.join(", "));
            let existing = self.s.instantiated_fn_templates.get(&key).cloned();
            if let Some(mangled) = existing {
                // Cache hit: signature types still carry template-param names (e.g. a
                // trailing `-> T`), so resolve them under this instantiation's subst
                // before the final substitute_tparam pass (double substitution no-ops).
                let prev_cache = std::mem::replace(&mut self.s.current_tsubst, subst.clone());
                let params: Vec<CppType> = decl
                    .params
                    .iter()
                    .map(|p| substitute_tparam(&self.s.resolve_type(&p.ty), &subst))
                    .collect();
                let conv: Vec<CheckedExpr> = args
                    .into_iter()
                    .enumerate()
                    .map(|(i, a)| self.convert(a, &params[i], span))
                    .collect();
                let ret = decl
                    .return_type
                    .as_ref()
                    .map(|t| substitute_tparam(&self.s.resolve_type(t), &subst))
                    .unwrap_or(CppType::Void);
                self.s.current_tsubst = prev_cache;
                return CheckedExpr {
                    kind: CheckedExprKind::CallDirect {
                        mangled: mangled.clone(),
                        args: conv,
                    },
                    ty: ret,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
            }
            // Register a new instantiation
            let prev = std::mem::replace(&mut self.s.current_tsubst, subst.clone());
            let mut params: Vec<CppType> = decl
                .params
                .iter()
                .map(|p| self.s.resolve_type(&p.ty))
                .collect();
            // Pad the trailing pack to the argument count; each absorbed
            // argument uses its own type (independent-type approximation of
            // the pack expansion).
            if pack_like {
                for a in args.iter().skip(params.len()) {
                    params.push(a.ty.strip_ref().clone());
                }
            }
            let ret = decl
                .return_type
                .as_ref()
                .map(|t| self.s.resolve_type(t))
                .unwrap_or(CppType::Void);
            // Idempotent qualification ([basic.namespace.scope]): a name that
            // already carries the declaring namespace prefix must not double.
            let qname = if def.namespace.is_empty() {
                name.to_owned()
            } else {
                let ns = def.namespace.join("::");
                if name == ns || name.starts_with(&format!("{ns}::")) {
                    name.to_owned()
                } else {
                    format!("{ns}::{name}")
                }
            };
            let mangled = super::types::mangle_function(
                &format!("{qname}<{}>", key_args.join(", ")),
                &params,
                false,
                false,
                false,
                self.s.file,
            );
            self.s
                .instantiated_fn_templates
                .insert(key.clone(), mangled.clone());
            self.s
                .free_funcs
                .entry(qname.clone())
                .or_default()
                .push(super::sema::FreeFuncInfo {
                    qualified_name: qname.clone(),
                    simple_name: name.to_owned(),
                    namespace: def.namespace.clone(),
                    op_kind: None,
                    params: params.clone(),
                    param_names: decl.params.iter().map(|p| p.name.clone()).collect(),
                    param_maybe_unused: decl.params.iter().map(|p| p.is_maybe_unused).collect(),
                    param_spans: decl.params.iter().map(|p| p.span.clone()).collect(),
                    min_args: decl.params.iter().filter(|p| p.default.is_none()).count(),
                    default_args: decl.params.iter().map(|p| p.default.clone()).collect(),
                    ret_type: ret.clone(),
                    mangled: mangled.clone(),
                    display_sig: format!(
                        "{key}({})",
                        params
                            .iter()
                            .map(CppType::display)
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    is_defined: true,
                    is_inline: true,
                    is_static: false,
                    is_constexpr: decl.is_constexpr,
                    is_deleted: false,
                    is_extern_c: false,
                    is_public: false,
                    body_ast: Some(decl.clone()),
                    span: decl.span.clone(),
                });
            let idx = self.s.free_funcs[&qname].len() - 1;
            self.s
                .pending_free_bodies
                .push((qname, idx, def.namespace.clone(), subst.clone()));
            self.s.current_tsubst = prev;
            let conv: Vec<CheckedExpr> = args
                .into_iter()
                .enumerate()
                .map(|(i, a)| self.convert(a, &params[i], span))
                .collect();
            return CheckedExpr {
                kind: CheckedExprKind::CallDirect {
                    mangled,
                    args: conv,
                },
                ty: ret,
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        let args_disp = args
            .iter()
            .map(|a| a.ty.display())
            .collect::<Vec<_>>()
            .join(", ");
        self.err(
            "E-CPP-TEMPLATE-INST",
            span,
            format!("no matching function template '{name}' for arguments ({args_disp})"),
            "check the template parameter constraints and argument types",
        );
        self.error_expr(span)
    }

    pub(crate) fn method_call(
        &mut self,
        base: &Expr,
        name: &str,
        template_args: &[TemplateArg],
        args: &[Expr],
        span: &Span,
    ) -> CheckedExpr {
        // Determine base expression; member() handles both . and ->
        let checked: Vec<CheckedExpr> = args.iter().map(|x| self.expr(x)).collect();
        self.member_full(base, name, template_args, Some(checked), span)
    }

    pub(crate) fn member(
        &mut self,
        base: &Expr,
        is_arrow: bool,
        name: &str,
        member_span: &Span,
        span: &Span,
        _unused: bool,
    ) -> CheckedExpr {
        let _ = is_arrow;
        let _ = member_span;
        self.member_full(base, name, &[], None, span)
    }

    pub(crate) fn member_full(
        &mut self,
        base: &Expr,
        name: &str,
        _template_args: &[TemplateArg],
        args: Option<Vec<CheckedExpr>>,
        span: &Span,
    ) -> CheckedExpr {
        let b = self.expr(base);
        self.member_on(b, name, args, span)
    }
}

// --- instantiate_generic_lambda ---
// ============================================================================
// Conversions & construction
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    /// Monomorphize a generic lambda for concrete argument types (memoized).
    pub(crate) fn instantiate_generic_lambda(
        &mut self,
        gid: usize,
        arg_tys: &[CppType],
        span: &Span,
    ) -> usize {
        let key = format!(
            "{}:{}",
            gid,
            arg_tys
                .iter()
                .map(|t| t.display())
                .collect::<Vec<_>>()
                .join(",")
        );
        if let Some(id) = self.s.generic_lambda_inst.get(&key) {
            return *id;
        }
        let def = self
            .s
            .generic_lambdas
            .get(&gid)
            .cloned()
            .expect("generic lambda def");
        let new_id = self.s.next_lambda_id;
        self.s.next_lambda_id += 1;
        let mangled = format!("__cpp_lambda_{new_id}");
        self.push_scope();
        for (n, t, _br) in &def.captures {
            self.declare(
                n,
                super::check::VInfo {
                    ty: t.clone(),
                    is_const: false,
                    span: def.span.clone(),
                    ever_read: true,
                    init: true,
                    moved: false,
                    maybe_unused: true,
                    has_dtor: false,
                    known_null: false,
                    is_param: false,
                },
            );
        }
        let mut cparams: Vec<CheckedParam> = Vec::new();
        for (i, p) in def.params.iter().enumerate() {
            let ty = if matches!(p.ty.kind, super::ast::TypeExprKind::Auto) {
                arg_tys.get(i).cloned().unwrap_or(CppType::Error)
            } else {
                self.s.resolve_type(&p.ty)
            };
            let name = p.name.clone().unwrap_or_default();
            self.declare(
                &name,
                super::check::VInfo {
                    ty: ty.clone(),
                    is_const: false,
                    span: p.span.clone(),
                    ever_read: false,
                    init: true,
                    moved: false,
                    maybe_unused: p.is_maybe_unused,
                    has_dtor: false,
                    known_null: false,
                    is_param: true,
                },
            );
            cparams.push(CheckedParam {
                name,
                ty,
                is_const: p.ty.is_const,
                is_this: false,
                span: p.span.clone(),
            });
        }
        let saved_ret = std::mem::replace(
            &mut self.ret_ty,
            def.ret_type
                .as_ref()
                .map(|t| self.s.resolve_type(t))
                .unwrap_or(CppType::Error),
        );
        let saved_term = self.terminated;
        self.terminated = false;
        let mut body_stmts = Vec::new();
        for s in &def.body {
            body_stmts.push(self.stmt(s));
        }
        let mut rt = self.ret_ty.clone();
        if matches!(rt, CppType::Error) {
            rt = body_stmts
                .iter()
                .find_map(|s| {
                    if let CheckedStmt::Return(Some(e), _) = s {
                        Some(e.ty.clone())
                    } else {
                        None
                    }
                })
                .unwrap_or(CppType::Void);
        }
        self.terminated = saved_term;
        self.ret_ty = saved_ret;
        self.pop_scope();
        let lam = CheckedLambda {
            id: new_id,
            mangled,
            captures: def.captures.clone(),
            params: cparams,
            ret_type: rt,
            body: body_stmts,
            span: def.span.clone(),
        };
        self.lambdas.push(lam);
        self.s.generic_lambda_inst.insert(key, new_id);
        let _ = span;
        new_id
    }
}

fn fty_elem(ty: &CppType) -> CppType {
    match ty {
        CppType::Array { elem, .. } => (**elem).clone(),
        other => other.clone(),
    }
}

// ============================================================================
// operator() and operator[] resolution
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn try_operator_call(
        &mut self,
        recv: CheckedExpr,
        args: Vec<CheckedExpr>,
        span: &Span,
    ) -> Option<CheckedExpr> {
        let CppType::Class(cname) = recv.ty.strip_ref().clone() else {
            return None;
        };
        let (mut found, pending_raw): (Vec<MethodInfo>, Vec<Vec<Option<crate::ast::Expr>>>) = {
            let ci = self.s.classes.get(&cname)?;
            let filtered: Vec<(usize, MethodInfo)> = ci
                .methods
                .iter()
                .enumerate()
                .filter(|(_, m)| m.op_kind == Some(super::ast::OpKind::Call))
                .map(|(i, m)| (i, m.clone()))
                .collect();
            // N-33 [dcl.fct.default]: clones snapshot the class table where
            // default_args are still empty until the body check runs; carry
            // the raw defaults so the overload step can check them now.
            let raws: Vec<Vec<Option<crate::ast::Expr>>> = filtered
                .iter()
                .map(|(i, m)| {
                    if !m.default_args.is_empty() {
                        return Vec::new();
                    }
                    self.s
                        .pending_method_bodies
                        .iter()
                        .find(|pm| pm.class_name == cname && pm.method_idx == *i)
                        .map(|pm| pm.decl.params.iter().map(|p| p.default.clone()).collect())
                        .unwrap_or_default()
                })
                .collect();
            (filtered.into_iter().map(|(_, m)| m).collect(), raws)
        };
        if found.is_empty() {
            return None;
        }
        for (m, raw) in found.iter_mut().zip(pending_raw) {
            if raw.is_empty() {
                continue;
            }
            let defs: Vec<Option<CheckedExpr>> = raw
                .iter()
                .map(|d| d.as_ref().map(|e| self.expr(e)))
                .collect();
            m.default_args = defs;
        }
        Some(self.resolve_method_overload(recv, &cname, "operator()", found, args, span))
    }

    pub(crate) fn try_operator_subscript(
        &mut self,
        recv: CheckedExpr,
        args: Vec<CheckedExpr>,
        span: &Span,
    ) -> Option<CheckedExpr> {
        let CppType::Class(cname) = recv.ty.strip_ref().clone() else {
            return None;
        };
        // [class.member.lookup]: inherited operator[] participates.
        let found: Vec<MethodInfo> = self
            .s
            .find_methods_by_op_kind(&cname, super::ast::OpKind::Subscript);
        if found.is_empty() {
            return None;
        }
        Some(self.resolve_method_overload(recv, &cname, "operator[]", found, args, span))
    }
}

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn make_smart_ptr(
        &mut self,
        name: &str,
        elem: CppType,
        args: Vec<CheckedExpr>,
        span: &Span,
    ) -> CheckedExpr {
        let elem_cls = match &elem {
            CppType::Class(cn) => Some(cn.clone()),
            _ => None,
        };
        let dtor = elem_cls.and_then(|cn| self.s.dtor_for_type(&CppType::Class(cn)));
        let (op, ret_ty) = if name == "make_unique" {
            (
                StlCallOp::UniqueMake(elem.clone(), dtor),
                CppType::Class(format!("std::unique_ptr<{}>", elem.display())),
            )
        } else {
            (
                StlCallOp::SharedMake(elem.clone(), dtor),
                CppType::Class(format!("std::shared_ptr<{}>", elem.display())),
            )
        };
        if let CppType::Class(cn) = &ret_ty {
            let kind = if name == "make_unique" {
                StlKind::UniquePtr(elem.clone())
            } else {
                StlKind::SharedPtr(elem.clone())
            };
            self.s.ensure_stl_class(cn, kind);
        }
        CheckedExpr {
            kind: CheckedExprKind::StlOp { op, args },
            ty: ret_ty,
            cat: ValueCat::PRValue,
            span: span.clone(),
        }
    }
}

impl<'s, 'a> Ck<'s, 'a> {
    /// Category-aware overload ranking (ISO [over.ics.rank]):
    /// rvalue refs win for rvalues, lvalue refs win for lvalues.
    pub(crate) fn conv_rank_cat(
        &mut self,
        from: &CppType,
        to: &CppType,
        cat: ValueCat,
    ) -> Option<u8> {
        let is_rref = matches!(to, CppType::RValueRef { .. });
        let is_lref = matches!(to, CppType::LValueRef { .. });
        match cat {
            ValueCat::LValue => {
                if is_rref {
                    return None;
                }
            }
            ValueCat::XValue | ValueCat::PRValue => {
                let from_b = from.strip_ref();
                let to_b = to.strip_ref();
                if from_b == to_b {
                    // Exact-class binding: prefer move for rvalues.
                    if is_rref {
                        return Some(0);
                    }
                    if is_lref {
                        return Some(1);
                    }
                }
            }
        }
        // Derived class -> base class (pointer or reference)
        let from_b = from.strip_ref();
        let to_b = to.strip_ref();
        if let (CppType::Class(fc), CppType::Class(tc)) = (from_b, to_b) {
            if fc != tc && self.s.is_derived_from(fc, tc) {
                return Some(2);
            }
        }
        conversion_rank_raw(from, to)
    }
}

// --- lambda ---
// ============================================================================
// Conversions & construction
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn lambda(
        &mut self,
        capture_default: &CaptureDefault,
        captures: &[super::ast::LambdaCapture],
        params: &[super::ast::ParamDecl],
        ret_type: Option<&super::ast::TypeExpr>,
        body: &[Stmt],
        span: &Span,
    ) -> CheckedExpr {
        let id = self.s.next_lambda_id;
        self.s.next_lambda_id += 1;
        let mangled = format!("__cpp_lambda_{id}");
        // Captures
        let mut cap_infos: Vec<(String, CppType, bool)> = Vec::new();
        for c in captures {
            let by_ref = c.by_ref;
            if let Some(init) = &c.init {
                let ce = self.expr(init);
                cap_infos.push((c.name.clone(), ce.ty.clone(), by_ref));
            } else if let Some(v) = self.lookup(&c.name) {
                cap_infos.push((c.name.clone(), v.ty.clone(), by_ref));
                if let Some(v) = self.lookup_mut(&c.name) {
                    v.ever_read = true;
                }
            } else {
                self.err(
                    "E-CPP-BIND",
                    &c.span,
                    format!("cannot capture undeclared variable '{}'", c.name),
                    "capture only variables visible in the enclosing scope",
                );
            }
        }
        // Default captures: scan body for used enclosing variables (approximate: capture all locals by default)
        if *capture_default != CaptureDefault::None {
            let by_ref = *capture_default == CaptureDefault::ByRef;
            let outer: Vec<(String, CppType)> = self
                .scopes
                .iter()
                .flat_map(|s| s.iter().map(|(n, v)| (n.clone(), v.ty.clone())))
                .collect();
            for (n, t) in outer {
                if !cap_infos.iter().any(|(cn, _, _)| *cn == n) && n != "this" {
                    cap_infos.push((n, t, by_ref));
                }
            }
        }
        // Push a capture scope and check the body
        self.push_scope();
        for (n, t, _br) in &cap_infos {
            let ty = t.clone();
            self.declare(
                n,
                super::check::VInfo {
                    ty,
                    is_const: false,
                    span: span.clone(),
                    ever_read: true,
                    init: true,
                    moved: false,
                    maybe_unused: true,
                    has_dtor: false,
                    known_null: false,
                    is_param: false,
                },
            );
        }
        let mut cparams: Vec<CheckedParam> = Vec::new();
        let mut is_generic = false;
        for p in params {
            let mut ty = self.s.resolve_type(&p.ty);
            if matches!(p.ty.kind, super::ast::TypeExprKind::Auto) {
                is_generic = true;
                ty = CppType::Class(format!(
                    "__auto_{id}_{}",
                    p.name.clone().unwrap_or_default()
                ));
            }
            let name = p.name.clone().unwrap_or_default();
            self.declare(
                &name,
                super::check::VInfo {
                    ty: ty.clone(),
                    is_const: false,
                    span: p.span.clone(),
                    ever_read: false,
                    init: true,
                    moved: false,
                    maybe_unused: p.is_maybe_unused,
                    has_dtor: false,
                    known_null: false,
                    is_param: true,
                },
            );
            cparams.push(CheckedParam {
                name,
                ty,
                is_const: p.ty.is_const,
                is_this: false,
                span: p.span.clone(),
            });
        }
        // Generic lambda (has `auto` params): defer body checking to call sites,
        // where it is monomorphized with concrete argument types. Emit a stub
        // function so the stored closure value remains valid if never called.
        if is_generic {
            self.pop_scope();
            let stub_rt = ret_type
                .map(|t| self.s.resolve_type(t))
                .unwrap_or(CppType::LongLong);
            let stub_ret = CheckedExpr {
                kind: CheckedExprKind::IntLit(0),
                ty: stub_rt.clone(),
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
            let lam = CheckedLambda {
                id,
                mangled: mangled.clone(),
                captures: cap_infos.clone(),
                params: cparams.clone(),
                ret_type: stub_rt.clone(),
                body: vec![CheckedStmt::Return(Some(stub_ret), span.clone())],
                span: span.clone(),
            };
            self.lambdas.push(lam);
            self.s.generic_lambdas.insert(
                id,
                super::sema::GenericLambdaDef {
                    captures: cap_infos.clone(),
                    params: params.to_vec(),
                    ret_type: ret_type.cloned(),
                    body: body.to_vec(),
                    span: span.clone(),
                },
            );
            let ptys: Vec<CppType> = cparams.iter().map(|p| p.ty.clone()).collect();
            return CheckedExpr {
                kind: CheckedExprKind::MakeLambda {
                    lambda_id: id,
                    captures: cap_infos,
                },
                ty: CppType::Closure {
                    id,
                    params: ptys,
                    ret: Box::new(stub_rt),
                },
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        let saved_ret = std::mem::replace(
            &mut self.ret_ty,
            ret_type
                .map(|t| self.s.resolve_type(t))
                .unwrap_or(CppType::Error),
        );
        let saved_term = self.terminated;
        self.terminated = false;
        let mut body_stmts = Vec::new();
        for s in body {
            body_stmts.push(self.stmt(s));
        }
        // Deduce return type if auto
        let mut rt = self.ret_ty.clone();
        if matches!(rt, CppType::Error) {
            rt = body_stmts
                .iter()
                .find_map(|s| {
                    if let CheckedStmt::Return(Some(e), _) = s {
                        Some(e.ty.clone())
                    } else {
                        None
                    }
                })
                .unwrap_or(CppType::Void);
        }
        self.terminated = saved_term;
        self.ret_ty = saved_ret;
        self.pop_scope();
        let lam = CheckedLambda {
            id,
            mangled: mangled.clone(),
            captures: cap_infos.clone(),
            params: cparams.clone(),
            ret_type: rt.clone(),
            body: body_stmts,
            span: span.clone(),
        };
        self.lambdas.push(lam);
        let ptys: Vec<CppType> = cparams.iter().map(|p| p.ty.clone()).collect();
        CheckedExpr {
            kind: CheckedExprKind::MakeLambda {
                lambda_id: id,
                captures: cap_infos,
            },
            ty: CppType::Closure {
                id,
                params: ptys,
                ret: Box::new(rt),
            },
            cat: ValueCat::PRValue,
            span: span.clone(),
        }
    }
}

// --- levenshtein_fn ---
fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (prev[j] + usize::from(ca != cb))
                .min(prev[j + 1] + 1)
                .min(cur[j] + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

fn common_type(a: &CppType, b: &CppType) -> CppType {
    if a == b {
        return a.clone();
    }
    if a.is_arithmetic() && b.is_arithmetic() {
        let fa = a.is_float();
        let fb = b.is_float();
        if fa || fb {
            return if *a == CppType::Double || *b == CppType::Double {
                CppType::Double
            } else {
                CppType::Float
            };
        }
        let (ra, rb) = (a.int_rank(), b.int_rank());
        if ra >= rb {
            return a.clone();
        }
        return b.clone();
    }
    a.clone()
}

// ============================================================================
// std:: free function recognition (move, swap, make_*, algorithms, string utils)
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn std_free_function(&mut self, name: &str, _span: &Span) -> Option<CheckedExpr> {
        // These are recognized in `call` by FuncRef name; here we only mark existence.
        let short = name.strip_prefix("std::").unwrap_or(name);
        let known = matches!(
            short,
            "move"
                | "forward"
                | "swap"
                | "make_pair"
                | "make_unique"
                | "make_shared"
                | "to_string"
                | "stoi"
                | "stod"
                | "sort"
                | "stable_sort"
                | "min"
                | "max"
                | "clamp"
                | "find"
                | "find_if"
                | "count"
                | "count_if"
                | "reverse"
                | "copy"
                | "fill"
                | "transform"
                | "accumulate"
                | "lower_bound"
                | "upper_bound"
                | "binary_search"
                | "sqrt"
                | "floor"
                | "ceil"
                | "fabs"
                | "abs"
                | "pow"
                | "fmod"
                | "sin"
                | "cos"
                | "tan"
                | "atan2"
                | "log"
                | "exp"
                | "round"
                | "trunc"
                | "isnan"
                | "isinf"
                | "back_inserter"
        );
        if known {
            Some(CheckedExpr {
                kind: CheckedExprKind::FuncRef(name.to_owned()),
                ty: CppType::Error,
                cat: ValueCat::PRValue,
                span: 0..0,
            })
        } else {
            None
        }
    }
}

// --- math_call2 ---
// ============================================================================
// std:: free function recognition (move, swap, make_*, algorithms, string utils)
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn math_call2(
        &mut self,
        op: &str,
        a: CheckedExpr,
        b: CheckedExpr,
        span: &Span,
    ) -> CheckedExpr {
        let sym = match op {
            "pow" => "__utiny_cpp_pow",
            "fmod" => "__utiny_cpp_fmod",
            "atan2" => "__utiny_cpp_atan2",
            _ => "__utiny_cpp_pow",
        };
        CheckedExpr {
            kind: CheckedExprKind::CallDirect {
                mangled: sym.to_owned(),
                args: vec![a, b],
            },
            ty: CppType::Double,
            cat: ValueCat::PRValue,
            span: span.clone(),
        }
    }
}

fn iter_elem_ty(ty: &CppType) -> Option<CppType> {
    match ty {
        CppType::Class(cn) => {
            // __iter_TAG synthesized iterator type; elem stored via name is unavailable,
            // so iterators carry their elem type in the alias info instead.
            let _ = cn.starts_with("__iter_");
            None
        }
        _ => None,
    }
}

fn pair_name(a: &CppType, b: &CppType) -> String {
    format!("std::pair<{}, {}>", a.display(), b.display())
}

// ============================================================================
// Unary / binary / assignment operators
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn unary(&mut self, op: UnaryOp, inner: &Expr, span: &Span) -> CheckedExpr {
        match op {
            UnaryOp::Deref => {
                // `*this` yields the object itself as an lvalue
                if matches!(inner.kind, ExprKind::This) {
                    let e = self.expr(inner);
                    let ty = e.ty.clone();
                    return CheckedExpr {
                        kind: CheckedExprKind::Unary {
                            op,
                            expr: Box::new(e),
                        },
                        ty,
                        cat: ValueCat::LValue,
                        span: span.clone(),
                    };
                }
                let e = self.expr(inner);
                let e_ty = e.ty.clone();
                match &e_ty {
                    CppType::Pointer { pointee, .. } => {
                        let known_null = match &e.kind {
                            CheckedExprKind::Nullptr => true,
                            CheckedExprKind::Var(n) => self.lookup(n).is_some_and(|v| v.known_null),
                            _ => false,
                        };
                        if known_null {
                            self.err(
                                "E-CPP-NULL-DEREF",
                                span,
                                "dereferencing a pointer that is statically known to be nullptr",
                                "initialize the pointer before dereferencing it",
                            );
                        }
                        CheckedExpr {
                            kind: CheckedExprKind::Unary {
                                op,
                                expr: Box::new(e),
                            },
                            ty: (**pointee).clone(),
                            cat: ValueCat::LValue,
                            span: span.clone(),
                        }
                    }
                    CppType::Class(cn) => {
                        // STL: *optional, *unique_ptr, *shared_ptr, *iterator
                        let stl = self.s.classes.get(cn).and_then(|c| c.stl_kind.clone());
                        match stl {
                            Some(StlKind::Optional(t)) => CheckedExpr {
                                kind: CheckedExprKind::StlOp {
                                    op: StlCallOp::OptValue(t.clone()),
                                    args: vec![e],
                                },
                                ty: t,
                                cat: ValueCat::LValue,
                                span: span.clone(),
                            },
                            Some(StlKind::UniquePtr(t)) => CheckedExpr {
                                kind: CheckedExprKind::StlOp {
                                    op: StlCallOp::UniqueDeref(t.clone()),
                                    args: vec![e],
                                },
                                ty: t,
                                cat: ValueCat::LValue,
                                span: span.clone(),
                            },
                            Some(StlKind::SharedPtr(t)) => CheckedExpr {
                                kind: CheckedExprKind::StlOp {
                                    op: StlCallOp::SharedDeref(t.clone()),
                                    args: vec![e],
                                },
                                ty: t,
                                cat: ValueCat::LValue,
                                span: span.clone(),
                            },
                            Some(StlKind::VectorIter(t)) | Some(StlKind::ArrayIter(t, _)) => {
                                CheckedExpr {
                                    kind: CheckedExprKind::StlOp {
                                        op: StlCallOp::IterDeref(t.clone()),
                                        args: vec![e],
                                    },
                                    ty: t,
                                    cat: ValueCat::LValue,
                                    span: span.clone(),
                                }
                            }
                            Some(StlKind::MapIter(k, v)) => {
                                let pair = CppType::Class(pair_name(&k, &v));
                                CheckedExpr {
                                    kind: CheckedExprKind::StlOp {
                                        op: StlCallOp::IterDeref(pair.clone()),
                                        args: vec![e],
                                    },
                                    ty: pair,
                                    cat: ValueCat::LValue,
                                    span: span.clone(),
                                }
                            }
                            Some(StlKind::BackInsertIter(t)) => CheckedExpr {
                                kind: CheckedExprKind::StlOp {
                                    op: StlCallOp::IterDeref(t),
                                    args: vec![e],
                                },
                                ty: CppType::Class(cn.clone()),
                                cat: ValueCat::LValue,
                                span: span.clone(),
                            },
                            _ => {
                                // overloaded operator*
                                if let Some(call) =
                                    self.try_operator_method(e, OpKindRef::Deref, vec![], span)
                                {
                                    return call;
                                }
                                self.err(
                                    "E-CPP-BIND",
                                    span,
                                    format!("cannot dereference expression of type '{}'", cn),
                                    "only pointers, iterators, optional, and smart pointers support `*`",
                                );
                                self.error_expr(span)
                            }
                        }
                    }
                    _ => {
                        self.err(
                            "E-CPP-BIND",
                            span,
                            format!("cannot dereference expression of type '{}'", e.ty.display()),
                            "unary `*` requires a pointer operand",
                        );
                        self.error_expr(span)
                    }
                }
            }
            UnaryOp::AddrOf => {
                let e = self.expr(inner);
                if e.cat == ValueCat::PRValue && !matches!(e.ty, CppType::Class(_)) {
                    // &rvalue only allowed for class temporaries
                }
                let pt = CppType::Pointer {
                    pointee: Box::new(e.ty.strip_ref().clone()),
                    is_const: false,
                };
                CheckedExpr {
                    kind: CheckedExprKind::Unary {
                        op,
                        expr: Box::new(e),
                    },
                    ty: pt,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                }
            }
            UnaryOp::PreInc | UnaryOp::PreDec => {
                let e = self.expr(inner);
                let e_ty_c = e.ty.clone();
                if let CppType::Class(cn) = &e_ty_c {
                    if self
                        .s
                        .classes
                        .get(cn)
                        .and_then(|c| c.stl_kind.clone())
                        .is_some()
                    {
                        let elem = iter_elem_of_class(self.s, cn);
                        let op = if op == UnaryOp::PreInc {
                            StlCallOp::IterInc(elem.unwrap_or(CppType::Error))
                        } else {
                            StlCallOp::IterDec(elem.unwrap_or(CppType::Error))
                        };
                        let ty = e.ty.clone();
                        return CheckedExpr {
                            kind: CheckedExprKind::StlOp { op, args: vec![e] },
                            ty,
                            cat: ValueCat::LValue,
                            span: span.clone(),
                        };
                    }
                    if let Some(c) = self.try_operator_method(
                        e.clone(),
                        if op == UnaryOp::PreInc {
                            OpKindRef::Inc
                        } else {
                            OpKindRef::Dec
                        },
                        vec![],
                        span,
                    ) {
                        return c;
                    }
                }
                if !self.check_lvalue_write(&e, span) {
                    return self.error_expr(span);
                }
                let rt = e.ty.strip_ref().clone();
                CheckedExpr {
                    kind: CheckedExprKind::Unary {
                        op,
                        expr: Box::new(e),
                    },
                    ty: rt,
                    cat: ValueCat::LValue,
                    span: span.clone(),
                }
            }
            UnaryOp::Neg | UnaryOp::Pos | UnaryOp::BitNot | UnaryOp::LogNot => {
                let e = self.expr(inner);
                if op == UnaryOp::LogNot {
                    let b = self.to_bool(e, span);
                    return CheckedExpr {
                        kind: CheckedExprKind::Unary {
                            op,
                            expr: Box::new(b),
                        },
                        ty: CppType::Bool,
                        cat: ValueCat::PRValue,
                        span: span.clone(),
                    };
                }
                let rt = e.ty.clone();
                CheckedExpr {
                    kind: CheckedExprKind::Unary {
                        op,
                        expr: Box::new(e),
                    },
                    ty: rt,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                }
            }
        }
    }
}

// --- member_on ---
// ============================================================================
// Calls, overload resolution, member access, indexing, casts
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn member_on(
        &mut self,
        b: CheckedExpr,
        name: &str,
        args: Option<Vec<CheckedExpr>>,
        span: &Span,
    ) -> CheckedExpr {
        let base_ty = b.ty.strip_ref().clone();
        // Pointer member access (ptr->name)
        let (obj_ty, is_arrow) = match &base_ty {
            CppType::Pointer { pointee, .. } => ((**pointee).clone(), true),
            _ => (base_ty.clone(), false),
        };
        let CppType::Class(cname) = &obj_ty else {
            // Enum member access? Namespace via member? Not supported here.
            self.err(
                "E-CPP-BIND",
                span,
                format!("member access on non-class type '{}'", obj_ty.display()),
                "member access requires a class, struct, or pointer to one",
            );
            return self.error_expr(span);
        };
        let cname = cname.clone();
        let stl = self.s.classes.get(&cname).and_then(|c| c.stl_kind.clone());
        if let Some(sk) = stl {
            if let Some(res) =
                self.stl_member_call(b.clone(), &cname, sk.clone(), name, args.clone(), span)
            {
                return res;
            }
            // smart pointer operator-> : forward member access to the pointee
            let elem = match &sk {
                StlKind::UniquePtr(t) | StlKind::SharedPtr(t) => Some(t.clone()),
                _ => None,
            };
            if let Some(elem) = elem {
                let get_op = match &sk {
                    StlKind::UniquePtr(_) => StlCallOp::UniqueGet(elem.clone()),
                    _ => StlCallOp::SharedGet(elem.clone()),
                };
                let ptr_expr = CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op: get_op,
                        args: vec![b],
                    },
                    ty: CppType::Pointer {
                        pointee: Box::new(elem),
                        is_const: false,
                    },
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
                return self.member_on(ptr_expr, name, args, span);
            }
        }
        // Field access
        if args.is_none() {
            if let Some((owner, fi, path)) = self.s.find_field_in_class(&cname, name) {
                let fty = fi.ty.clone();
                let fidx = fi.field_idx;
                let faccess = fi.access;
                let fspan = fi.span;
                let owner_c = owner.clone();
                self.s
                    .check_member_access(&owner, faccess, name, span.clone(), fspan);
                let base_path: Vec<usize> = path.clone();
                return CheckedExpr {
                    kind: CheckedExprKind::FieldAccess {
                        base: Box::new(b),
                        is_arrow,
                        owner_class: owner_c,
                        field_idx: fidx,
                        base_path,
                    },
                    // Reference members read transparently: the *value* of
                    // `r` is the value of its bound object (C++ [expr.ref]),
                    // so the checked type strips the reference. Lowering
                    // materializes the deref (lower_field_access Value path).
                    ty: fty.strip_ref().clone(),
                    cat: ValueCat::LValue,
                    span: span.clone(),
                };
            }
        }
        // Method access
        let methods = self.s.find_methods_in_class(&cname, name);
        if !methods.is_empty() {
            let args = args.unwrap_or_default();
            return self.resolve_method_overload(b, &cname, name, methods, args, span);
        }
        self.err(
            "E-CPP-BIND",
            span,
            format!("no member named '{name}' in class '{cname}'"),
            "check the member name and class definition",
        );
        self.error_expr(span)
    }

    pub(crate) fn resolve_method_overload(
        &mut self,
        recv: CheckedExpr,
        cname: &str,
        mname: &str,
        methods: Vec<MethodInfo>,
        args: Vec<CheckedExpr>,
        span: &Span,
    ) -> CheckedExpr {
        // Virtual dispatch when receiver is a polymorphic base and method is virtual
        let mut viable: Vec<(u8, MethodInfo)> = Vec::new();
        let mut rejected: Vec<(MethodInfo, String)> = Vec::new();
        for m in &methods {
            if m.is_static {
                rejected.push((
                    m.clone(),
                    "static method cannot be called on an object".to_owned(),
                ));
                continue;
            }
            if !m.is_const && self.this_const && matches!(recv.kind, CheckedExprKind::This) {
                rejected.push((m.clone(), "non-const method on const object".to_owned()));
                continue;
            }
            if args.len() < m.min_args || args.len() > m.params.len() {
                rejected.push((
                    m.clone(),
                    format!("expects {} argument(s), got {}", m.params.len(), args.len()),
                ));
                continue;
            }
            let mut worst = 0u8;
            let mut ok = true;
            for (i, a) in args.iter().enumerate() {
                // C++ [conv.array]/[lex.string]: string literal decays to a
                // pointer to its char element type — same rule the free-function
                // overload path applies in overload_helpers.rs.
                let rank = if is_strlit_to_char_pointer(a, &m.params[i])
                    || is_array_to_pointer_param(a, &m.params[i])
                {
                    Some(2u8)
                } else if Self::udc_target_class(&m.params[i]).is_some()
                    && self.udc_ctor_viable(a, &m.params[i])
                {
                    Some(4u8)
                } else {
                    self.conv_rank_cat(&a.ty, &m.params[i], a.cat)
                };
                match rank {
                    Some(r) => worst = worst.max(r),
                    None => {
                        rejected.push((
                            m.clone(),
                            format!(
                                "argument {} ('{}') cannot convert to '{}'",
                                i + 1,
                                a.ty.display(),
                                m.params[i].display()
                            ),
                        ));
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                viable.push((worst, m.clone()));
            }
        }
        viable.sort_by_key(|(r, _)| *r);
        let best = viable.first().map(|(r, _)| *r);
        let mut top: Vec<MethodInfo> = viable
            .into_iter()
            .filter(|(r, _)| Some(*r) == best)
            .map(|(_, m)| m)
            .collect();
        // [over.match.funcs]: the implicit object parameter carries the
        // receiver's const qualification. Local-object constness lives in
        // the symbol table (VInfo.is_const); `this` mirrors this_const;
        // temporaries and call results are non-const values.
        let recv_is_const = match &recv.kind {
            CheckedExprKind::This => self.this_const,
            CheckedExprKind::Var(name) => self.lookup(name).map(|v| v.is_const).unwrap_or(false),
            _ => false,
        };
        tie_break_by_recv_const(&mut top, recv.cat, recv_is_const);
        if top.len() > 1 {
            let related = related_candidates(self.s.file, &top, "candidate: ");
            self.err_rel(
                "E-CPP-OVERLOAD-AMBIGUOUS",
                span,
                format!("call to overloaded member function '{cname}::{mname}' is ambiguous"),
                "cast an argument or add an exact overload to disambiguate",
                related,
            );
            return self.error_expr(span);
        }
        let Some(m) = top.into_iter().next() else {
            let related = not_viable_related(
                self.s.file,
                rejected
                    .iter()
                    .map(|(m, why)| (&m.span, m.display_sig.as_str(), why.as_str())),
            );
            self.err_rel(
                "E-CPP-OVERLOAD-NO-MATCH",
                span,
                format!("no matching member function '{cname}::{mname}' for the given arguments"),
                "inspect the listed candidate signatures and mismatch reasons",
                related,
            );
            return self.error_expr(span);
        };
        // Access check
        let owner_for_access = m.owner_class.clone();
        let mac = m.access;
        let mspan = m.span.clone();
        self.s
            .check_member_access(&owner_for_access, mac, mname, span.clone(), mspan);
        if m.is_deleted {
            self.err_rel(
                "E-CPP-DELETED-FN",
                span,
                format!("call to deleted function '{}'", m.display_sig),
                "choose a non-deleted overload (e.g., move instead of copy)",
                vec![utiny_base::diagnostic::RelatedSpan::new(
                    self.s.file.to_owned(),
                    m.span.start,
                    m.span.end,
                    "marked `= delete` here".to_owned(),
                )],
            );
            return self.error_expr(span);
        }
        // Default args
        let mut args = args;
        for (_, d) in m.default_args.iter().enumerate().skip(args.len()) {
            if let Some(dx) = d {
                args.push(dx.clone());
            }
        }
        let mut conv: Vec<CheckedExpr> = args
            .into_iter()
            .enumerate()
            .map(|(i, a)| {
                if let Some(udc) = self.udc_convert_arg(&a, &m.params[i], span) {
                    return udc;
                }
                self.convert(a, &m.params[i], span)
            })
            .collect();
        let recv_conv = self.convert_recv_to_base(recv, &m.owner_class, span);
        // Virtual dispatch?
        let is_poly = self
            .s
            .classes
            .get(&m.owner_class)
            .is_some_and(|c| c.is_polymorphic);

        if m.is_virtual && is_poly {
            if let Some(slot) = m.vtable_slot {
                let mut vargs = vec![recv_conv];
                vargs.append(&mut conv);
                return CheckedExpr {
                    kind: CheckedExprKind::CallVirtual {
                        receiver: Box::new(vargs.remove(0)),
                        base_class: m.owner_class.clone(),
                        vtable_slot: slot,
                        args: vargs,
                    },
                    ty: m.ret_type.clone(),
                    cat: call_result_cat(&m.ret_type),
                    span: span.clone(),
                };
            }
        }
        let mut all_args = vec![recv_conv];
        all_args.append(&mut conv);
        CheckedExpr {
            kind: CheckedExprKind::CallDirect {
                mangled: m.mangled.clone(),
                args: all_args,
            },
            ty: m.ret_type.clone(),
            cat: call_result_cat(&m.ret_type),
            span: span.clone(),
        }
    }
}

// --- new_expr ---
// ============================================================================
// Calls, overload resolution, member access, indexing, casts
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn new_expr(
        &mut self,
        ty: &super::ast::TypeExpr,
        args: &[Expr],
        _is_array: bool,
        array_len: Option<&Expr>,
        span: &Span,
    ) -> CheckedExpr {
        let elem = self.s.resolve_type(ty);
        let checked: Vec<CheckedExpr> = args.iter().map(|x| self.expr(x)).collect();
        let ctor = if let CppType::Class(cn) = &elem {
            self.resolve_ctor(cn, &mut checked.clone(), span)
        } else {
            None
        };
        let len = array_len.map(|e| {
            let ce = self.expr(e);
            Box::new(ce)
        });
        CheckedExpr {
            kind: CheckedExprKind::NewObj {
                elem_ty: elem.clone(),
                ctor_mangled: ctor,
                args: checked,
                array_len: len,
            },
            ty: CppType::Pointer {
                pointee: Box::new(elem),
                is_const: false,
            },
            cat: ValueCat::PRValue,
            span: span.clone(),
        }
    }
}

fn iter_elem_of_class(sema: &Sema, cn: &str) -> Option<CppType> {
    match sema.classes.get(cn).and_then(|c| c.stl_kind.clone())? {
        StlKind::Vector(e) | StlKind::Array(e, _) => Some(e),
        StlKind::Map(k, v) | StlKind::UnorderedMap(k, v) => Some(CppType::Class(pair_name(&k, &v))),
        StlKind::VectorIter(e) | StlKind::ArrayIter(e, _) => Some(e),
        _ => None,
    }
}

/// Overload conversion ranking: Exact(0) > Promotion(1) > Standard(2) > User(3).
pub(crate) fn conversion_rank_raw(from: &CppType, to: &CppType) -> Option<u8> {
    if from == to {
        return Some(0);
    }
    let from_b = from.strip_ref();
    let to_b = to.strip_ref();
    if from_b == to_b {
        return Some(0);
    }
    // Reference binding: const T& binds anything of type T
    // (unqualified compare: the referent's top-level const must not block
    // binding feasibility; from_b is already unqualified via strip_ref)
    if let CppType::LValueRef {
        inner,
        is_const: true,
    } = to
    {
        let inner_b = (**inner).strip_ref();
        if inner_b == from_b {
            return Some(0);
        }
    }
    // RValue ref binds rvalues of same type
    if let CppType::RValueRef { inner, .. } = to {
        if **inner == *from_b {
            return Some(0);
        }
    }
    // Nullptr to any pointer
    if matches!(from, CppType::NullptrT) && matches!(to_b, CppType::Pointer { .. }) {
        return Some(2);
    }
    // Bool/promotions
    if from_b.is_int() && to_b.is_int() {
        let promo = (from_b.int_rank() < CppType::Int.int_rank() && *to_b == CppType::Int)
            || (*from_b == CppType::Bool);
        if promo && to_b.is_signed_int() {
            return Some(1);
        }
        return Some(2);
    }
    if from_b.is_float() && to_b.is_float() {
        return Some(1);
    }
    if from_b.is_int() && to_b.is_float() {
        return Some(2);
    }
    if from_b.is_float() && to_b.is_int() {
        return Some(2);
    }
    // Enum <-> int
    if matches!(from_b, CppType::Enum(_)) && to_b.is_int() {
        return Some(2);
    }
    // Derived -> base pointer/ref
    if let (CppType::Class(fc), CppType::Class(tc)) = (from_b, to_b) {
        if fc == tc {
            return Some(0);
        }
    }
    // std::string literal conversions
    let to_is_string =
        matches!(to_b, CppType::Class(cn) if cn == "std::string" || cn == "std::string_view");
    if to_is_string {
        let from_is_string =
            matches!(from_b, CppType::Class(cn) if cn == "std::string" || cn == "std::string_view");
        if from_is_string {
            return Some(0);
        }
        // const char* -> std::string
        if matches!(from_b, CppType::Pointer { pointee, .. } if matches!(**pointee, CppType::Char))
        {
            return Some(3);
        }
    }
    // const char* <-> const char*
    if matches!(from_b, CppType::Pointer { .. }) && matches!(to_b, CppType::Pointer { .. }) {
        return Some(2);
    }
    None
}

fn collect_deduction(
    param_ty: &super::ast::TypeExpr,
    arg_ty: &CppType,
    subst: &mut BTreeMap<String, TemplateArgVal>,
) {
    match &param_ty.kind {
        super::ast::TypeExprKind::Named(qn) => {
            if qn.segments.len() == 1 && qn.segments[0].template_args.is_empty() {
                let name = &qn.segments[0].name;
                if name.chars().next().is_some_and(|c| c.is_uppercase()) {
                    subst
                        .entry(name.clone())
                        .or_insert_with(|| TemplateArgVal::Type(arg_ty.strip_ref().clone()));
                }
            } else if let Some(last) = qn.segments.last() {
                // C++ [temp.deduct.type]: `Box<T>` pattern deduces T from the argument's
                // class-template specialization. Resolved instances carry the mangled
                // name "ns::Box<args>" inside CppType::Class, so compare the last
                // namespace segment's base name and split the angle-bracket payload.
                if !last.template_args.is_empty() {
                    if let CppType::Class(arg_name) = arg_ty.strip_ref() {
                        let seg = arg_name.rsplit("::").next().unwrap_or(arg_name);
                        if let Some((base, payload)) = seg.split_once('<') {
                            if base == last.name {
                                let payload = payload.strip_suffix('>').unwrap_or(payload);
                                for (i, pa) in last.template_args.iter().enumerate() {
                                    let Some(one) =
                                        split_top_level_args(payload).into_iter().nth(i)
                                    else {
                                        break;
                                    };
                                    match pa {
                                        super::ast::TemplateArg::Type(te) => {
                                            collect_deduction(te, &parse_type_atom(one), subst);
                                        }
                                        super::ast::TemplateArg::Expr(_) => {
                                            // NonType deduction (e.g. Array<T, N>) not yet
                                            // supported: pattern-side Array{len} matching is
                                            // required first; leave unset so the def is
                                            // skipped rather than mis-deduced.
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        super::ast::TypeExprKind::Pointer { pointee, .. } => {
            if let CppType::Pointer { pointee: pp, .. } = arg_ty {
                collect_deduction(pointee, pp, subst);
            }
        }
        super::ast::TypeExprKind::LValueRef(inner) | super::ast::TypeExprKind::RValueRef(inner) => {
            collect_deduction(inner, arg_ty.strip_ref(), subst);
        }
        _ => {}
    }
}

/// Split a template argument payload on top-level commas (angle/paren aware).
fn split_top_level_args(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (i, c) in s.char_indices() {
        match c {
            '<' | '(' | '[' => depth += 1,
            '>' | ')' | ']' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                out.push(s[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    if !s[start..].trim().is_empty() {
        out.push(s[start..].trim());
    }
    out
}

/// Resolve a spelled type name from a template payload to a CppType atom.
/// Primitive spellings map to their variants; anything else stays a
/// qualified `Class(name)` so later substitution keeps the full name.
fn parse_type_atom(s: &str) -> CppType {
    let s = s.trim();
    let s = s.strip_prefix("const ").unwrap_or(s);
    match s {
        "void" => CppType::Void,
        "bool" => CppType::Bool,
        "char" => CppType::Char,
        "signed char" => CppType::SChar,
        "unsigned char" => CppType::UChar,
        "short" | "short int" => CppType::Short,
        "unsigned short" => CppType::UShort,
        "int" => CppType::Int,
        "unsigned" | "unsigned int" => CppType::UInt,
        "long" | "long int" => CppType::Long,
        "unsigned long" => CppType::ULong,
        "long long" => CppType::LongLong,
        "unsigned long long" => CppType::ULongLong,
        "float" => CppType::Float,
        "double" => CppType::Double,
        other => CppType::Class(other.to_owned()),
    }
}

// --- overload_helpers ---
// ============================================================================
// Call-resolution shared helpers ([over.match.best], generic-lambda calls)
// ============================================================================

/// [expr.call]: a call whose return type is a reference is an lvalue.
pub(crate) fn call_result_cat(ret: &CppType) -> ValueCat {
    if matches!(ret, CppType::LValueRef { .. } | CppType::RValueRef { .. }) {
        ValueCat::LValue
    } else {
        ValueCat::PRValue
    }
}

/// [over.match.funcs]: the implicit object parameter carries the receiver's
/// const qualification — a const lvalue receiver prefers the const overload;
/// an rvalue (or non-const lvalue) receiver prefers the non-const one.
pub(crate) fn tie_break_by_recv_const(
    top: &mut Vec<MethodInfo>,
    recv_cat: ValueCat,
    recv_const: bool,
) {
    if top.len() < 2 {
        return;
    }
    let want_const = recv_const && matches!(recv_cat, ValueCat::LValue);
    let pref: Vec<MethodInfo> = top
        .iter()
        .filter(|m| m.is_const == want_const)
        .cloned()
        .collect();
    if pref.len() == 1 {
        *top = pref;
    }
}

/// RelatedSpan list for ambiguous-candidate diagnostics.
pub(crate) fn related_candidates(
    file: &str,
    ms: &[MethodInfo],
    prefix: &str,
) -> Vec<utiny_base::diagnostic::RelatedSpan> {
    ms.iter()
        .map(|m| {
            utiny_base::diagnostic::RelatedSpan::new(
                file.to_owned(),
                m.span.start,
                m.span.end,
                format!("{prefix}{}", m.display_sig),
            )
        })
        .collect()
}

/// StrLit actual participating in char-pointer parameter matching
/// (C++ [conv.array]/[lex.string]: a string literal decays to a pointer to
/// its char element type). Shared with the member-call path.
pub(crate) fn is_strlit_to_char_pointer(a: &CheckedExpr, param: &CppType) -> bool {
    matches!(a.kind, CheckedExprKind::StrLit(_))
        && matches!(param, CppType::Pointer { pointee, .. } if matches!(**pointee, CppType::Char))
}

/// Array argument decaying to a pointer-to-element parameter
/// (C++ [conv.array]/[temp.deduct.call]): rank-2 decay like string literals.
pub(crate) fn is_array_to_pointer_param(a: &CheckedExpr, param: &CppType) -> bool {
    if let CppType::Array { elem, .. } = &a.ty {
        matches!(param, CppType::Pointer { pointee, .. } if **pointee == **elem)
    } else {
        false
    }
}

/// Build "not viable" related spans for a rejected-candidate list (shared by
/// free-function and member overload resolution).
pub(crate) fn not_viable_related<
    'a,
    I: Iterator<Item = (&'a ::std::ops::Range<usize>, &'a str, &'a str)>,
>(
    file: &str,
    rejected: I,
) -> Vec<utiny_base::diagnostic::RelatedSpan> {
    rejected
        .map(|(span, sig, why)| {
            utiny_base::diagnostic::RelatedSpan::new(
                file.to_owned(),
                span.start,
                span.end,
                format!("not viable: {sig} — {why}"),
            )
        })
        .collect()
}

impl<'s, 'a> Ck<'s, 'a> {
    /// Generic-lambda call monomorphization ([expr.call]): a call through a
    /// generic closure instantiates it with the concrete argument types and
    /// calls the fresh instance. `None` = not a generic lambda call.
    pub(crate) fn monomorphize_generic_lambda_call(
        &mut self,
        ce: &CheckedExpr,
        checked: &[CheckedExpr],
        span: &Span,
    ) -> Option<CheckedExpr> {
        let gid = match &ce.kind {
            CheckedExprKind::MakeLambda { lambda_id, .. } => Some(*lambda_id),
            CheckedExprKind::Var(n) => self.generic_lambda_vars.get(n).copied(),
            _ => None,
        };
        let gid = gid?;
        if !self.s.generic_lambdas.contains_key(&gid) {
            return None;
        }
        let arg_tys: Vec<CppType> = checked.iter().map(|a| a.ty.clone()).collect();
        let new_id = self.instantiate_generic_lambda(gid, &arg_tys, span);
        let inst = self
            .lambdas
            .iter()
            .find(|l| l.id == new_id)
            .cloned()
            .expect("instantiated lambda");
        let caps = inst.captures.clone();
        let ptys: Vec<CppType> = inst.params.iter().map(|p| p.ty.clone()).collect();
        let rt = inst.ret_type.clone();
        let conv: Vec<CheckedExpr> = checked
            .iter()
            .zip(ptys.iter())
            .map(|(a, p)| self.convert(a.clone(), p, span))
            .collect();
        let callee = CheckedExpr {
            kind: CheckedExprKind::MakeLambda {
                lambda_id: new_id,
                captures: caps,
            },
            ty: CppType::Closure {
                id: new_id,
                params: ptys,
                ret: Box::new(rt.clone()),
            },
            cat: ValueCat::PRValue,
            span: span.clone(),
        };
        Some(CheckedExpr {
            kind: CheckedExprKind::CallIndirect {
                callee: Box::new(callee),
                args: conv,
            },
            ty: rt,
            cat: ValueCat::PRValue,
            span: span.clone(),
        })
    }
}

// --- post_incdec ---
// ============================================================================
// Unary / binary / assignment operators
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn post_incdec(&mut self, is_inc: bool, inner: &Expr, span: &Span) -> CheckedExpr {
        let e = self.expr(inner);
        if !self.check_lvalue_write(&e, span) {
            return self.error_expr(span);
        }
        let ty = e.ty.clone();
        CheckedExpr {
            kind: CheckedExprKind::PostIncDec {
                is_inc,
                expr: Box::new(e),
            },
            ty,
            cat: ValueCat::PRValue,
            span: span.clone(),
        }
    }

    pub(crate) fn check_lvalue_write(&mut self, e: &CheckedExpr, span: &Span) -> bool {
        if e.cat == ValueCat::PRValue {
            self.err(
                "E-CPP-BIND",
                span,
                "expression is not assignable (rvalue)",
                "assignment requires a modifiable lvalue on the left",
            );
            return false;
        }
        // const check
        if let CheckedExprKind::Var(n) = &e.kind {
            if let Some(v) = self.lookup(n) {
                if v.is_const {
                    self.err_rel(
                        "E-CPP-CONST-WRITE",
                        span,
                        format!("cannot assign to const variable '{n}'"),
                        "remove `const` from the declaration if mutation is intended",
                        vec![utiny_base::diagnostic::RelatedSpan::new(
                            self.s.file.to_owned(),
                            v.span.start,
                            v.span.end,
                            "declared const here".to_owned(),
                        )],
                    );
                    return false;
                }
            }
        }
        if let CheckedExprKind::FieldAccess {
            base,
            owner_class,
            field_idx,
            ..
        } = &e.kind
        {
            if base.ty == CppType::Class("std::string".to_owned()) && self.this_const {
                let _ = (owner_class, field_idx);
            }
            // field-level const
            if let Some(ci) = self.s.classes.get(owner_class) {
                if let Some(f) = ci.fields.iter().find(|f| f.field_idx == *field_idx) {
                    if f.is_const {
                        self.err(
                            "E-CPP-CONST-WRITE",
                            span,
                            format!("cannot assign to const member '{}'", f.name),
                            "remove `const` from the member declaration",
                        );
                        return false;
                    }
                }
            }
            // const receiver
            if self.this_const && matches!(base.kind, CheckedExprKind::This) {
                self.err(
                    "E-CPP-CONST-WRITE",
                    span,
                    "cannot modify member through `const this`",
                    "drop the `const` qualifier from the member function",
                );
                return false;
            }
        }
        true
    }

    pub(crate) fn binary(&mut self, op: BinOp, lhs: &Expr, rhs: &Expr, span: &Span) -> CheckedExpr {
        // Stream insertion: cout << x, oss << x
        if op == BinOp::Shl {
            let l = self.expr(lhs);
            let l_is_ostream = matches!(&l.kind, CheckedExprKind::OStreamRef { .. })
                || matches!(&l.ty, CppType::Class(cn) if cn == "std::ostream");
            if l_is_ostream {
                let is_err = match &l.kind {
                    CheckedExprKind::OStreamRef { is_err } => *is_err,
                    _ => false,
                };
                let r = self.expr(rhs);
                return CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op: StlCallOp::StreamWrite { is_err },
                        args: vec![l, r],
                    },
                    ty: CppType::Class("std::ostream".to_owned()),
                    cat: ValueCat::LValue,
                    span: span.clone(),
                };
            }
            let is_oss_chain = matches!(&l.ty, CppType::Class(cn) if cn == "std::ostringstream")
                || matches!(&l.ty, CppType::Pointer { pointee, .. } if matches!(**pointee, CppType::Class(ref cn) if cn == "std::ostringstream"));
            if is_oss_chain {
                let r = self.expr(rhs);
                return CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op: StlCallOp::OStringStreamWrite,
                        args: vec![l, r],
                    },
                    // Chain marker: an oss* so further `<<` inserts (and value
                    // contexts) see a plain pointer value.
                    ty: CppType::Pointer {
                        pointee: Box::new(CppType::Class("std::ostringstream".to_owned())),
                        is_const: false,
                    },
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
            }
            // Fall through to normal shift handling with l already checked
            let r = self.expr(rhs);
            return self.binary_numeric(op, l, r, span);
        }
        let l = self.expr(lhs);
        let r = self.expr(rhs);
        // Logical operators
        if op == BinOp::LogAnd || op == BinOp::LogOr {
            let lb = self.to_bool(l, &lhs.span);
            let rb = self.to_bool(r, &rhs.span);
            return CheckedExpr {
                kind: CheckedExprKind::Binary {
                    op,
                    lhs: Box::new(lb),
                    rhs: Box::new(rb),
                },
                ty: CppType::Bool,
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        // Class operator overloading
        if matches!(l.ty, CppType::Class(_)) || matches!(r.ty, CppType::Class(_)) {
            if let Some(c) = self.try_operator_binary(op, l.clone(), r.clone(), span) {
                return c;
            }
        }
        self.binary_numeric(op, l, r, span)
    }
}

// --- resolve_overload ---
// ============================================================================
// Calls, overload resolution, member access, indexing, casts
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn resolve_overload(
        &mut self,
        label: &str,
        overloads: &[FreeFuncInfo],
        args: Vec<CheckedExpr>,
        span: &Span,
        emit: bool,
    ) -> CheckedExpr {
        let mut viable: Vec<(u8, &FreeFuncInfo)> = Vec::new();
        let mut rejected: Vec<(&FreeFuncInfo, String)> = Vec::new();
        for f in overloads {
            if f.is_deleted {
                // Deleted functions participate and produce E-CPP-DELETED-FN if chosen.
            }
            if args.len() < f.min_args || args.len() > f.params.len() {
                rejected.push((
                    f,
                    format!("expects {} argument(s), got {}", f.params.len(), args.len()),
                ));
                continue;
            }
            let mut worst: u8 = 0;
            let mut ok = true;
            for (i, a) in args.iter().enumerate() {
                // [conv.array]/[lex.string]: a string literal decays to a
                // pointer to its char element type — rank as an exact-ish
                // match (2) ahead of arbitrary pointer conversions.
                let r = if is_strlit_to_char_pointer(a, &f.params[i])
                    || is_array_to_pointer_param(a, &f.params[i])
                {
                    Some(2u8)
                } else if Self::udc_target_class(&f.params[i]).is_some()
                    && self.udc_ctor_viable(a, &f.params[i])
                {
                    // [class.conv.ctor]: literal strings arrive pre-typed
                    // std::string, so the usable-kind gate lives inside
                    // udc_ctor_viable; the door only needs a target class
                    // (bare or reference-wrapped).
                    Some(4u8)
                } else {
                    self.conv_rank_cat(&a.ty, &f.params[i], a.cat)
                };
                match r {
                    Some(rank) => worst = worst.max(rank),
                    None => {
                        rejected.push((
                            f,
                            format!(
                                "argument {} ('{}') cannot convert to '{}'",
                                i + 1,
                                a.ty.display(),
                                f.params[i].display()
                            ),
                        ));
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                viable.push((worst, f));
            }
        }
        viable.sort_by_key(|(r, _)| *r);
        let best = viable.first().map(|(r, _)| *r);
        let top: Vec<&FreeFuncInfo> = viable
            .iter()
            .filter(|(r, _)| Some(*r) == best)
            .map(|(_, f)| *f)
            .collect();
        if top.len() > 1 {
            let related: Vec<utiny_base::diagnostic::RelatedSpan> = top
                .iter()
                .map(|f| {
                    utiny_base::diagnostic::RelatedSpan::new(
                        self.s.file.to_owned(),
                        f.span.start,
                        f.span.end,
                        format!("candidate: {}", f.display_sig),
                    )
                })
                .collect();
            self.err_rel(
                "E-CPP-OVERLOAD-AMBIGUOUS",
                span,
                format!("call to overloaded function '{label}' is ambiguous"),
                "cast an argument or add an exact overload to disambiguate",
                related,
            );
            return self.error_expr(span);
        }
        let Some(f) = top.first() else {
            let args_disp = args
                .iter()
                .map(|a| a.ty.display())
                .collect::<Vec<_>>()
                .join(", ");
            if emit {
                self.emit_no_match(label, span, &args_disp);
            }
            return self.error_expr(span);
        };
        let f = *f;
        if f.is_deleted {
            self.err_rel(
                "E-CPP-DELETED-FN",
                span,
                format!("call to deleted function '{}'", f.display_sig),
                "choose a non-deleted overload (e.g., move instead of copy)",
                vec![utiny_base::diagnostic::RelatedSpan::new(
                    self.s.file.to_owned(),
                    f.span.start,
                    f.span.end,
                    "marked `= delete` here".to_owned(),
                )],
            );
            return self.error_expr(span);
        }
        // Default arguments
        let mut args = args;
        for (i, d) in f.default_args.iter().enumerate().skip(args.len()) {
            if let Some(dexpr) = d {
                let ce = self.expr(dexpr);
                args.push(self.convert(ce, &f.params[i], span));
            }
        }
        let conv: Vec<CheckedExpr> = args
            .into_iter()
            .enumerate()
            .map(|(i, a)| {
                if let Some(udc) = self.udc_convert_arg(&a, &f.params[i], span) {
                    return udc;
                }
                if is_strlit_to_char_pointer(&a, &f.params[i])
                    || is_array_to_pointer_param(&a, &f.params[i])
                {
                    // Retag only: lowering emits ConstString, whose value is
                    // already the address of the literal's char storage; a
                    // decayed array field load likewise yields its base
                    // address through the pointer-typed view.
                    return CheckedExpr {
                        ty: f.params[i].clone(),
                        ..a
                    };
                }
                self.convert(a, &f.params[i], span)
            })
            .collect();
        CheckedExpr {
            kind: CheckedExprKind::CallDirect {
                mangled: f.mangled.clone(),
                args: conv,
            },
            ty: f.ret_type.clone(),
            cat: ValueCat::PRValue,
            span: span.clone(),
        }
    }

    /// Shared [temp.deduct] miss emission: one canonical message for the
    /// speculative suppress-and-reemit flow in `call_named`.
    pub(crate) fn emit_no_match(&mut self, label: &str, span: &Span, tys: &str) {
        self.err_rel(
            "E-CPP-OVERLOAD-NO-MATCH",
            span,
            format!("no matching overload of '{label}' for arguments ({tys})"),
            "inspect the candidate signatures and mismatch reasons",
            vec![],
        );
    }
}

impl<'s, 'a> Ck<'s, 'a> {
    /// Best conversion rank over all viable non-template overloads,
    /// computed read-only (no diagnostics). Some(0) = an exact match
    /// exists; None = no viable overload. Used by `call_named` for the
    /// [over.match.best] template-vs-non-template ordering probe.
    pub(crate) fn best_overload_rank(
        &mut self,
        overloads: &[FreeFuncInfo],
        args: &[CheckedExpr],
    ) -> Option<u8> {
        let mut best: Option<u8> = None;
        for f in overloads {
            if args.len() < f.min_args || args.len() > f.params.len() {
                continue;
            }
            let mut worst: u8 = 0;
            let mut ok = true;
            for (i, a) in args.iter().enumerate() {
                let r = if is_strlit_to_char_pointer(a, &f.params[i])
                    || is_array_to_pointer_param(a, &f.params[i])
                {
                    Some(2u8)
                } else if Self::udc_target_class(&f.params[i]).is_some()
                    && self.udc_ctor_viable(a, &f.params[i])
                {
                    Some(4u8)
                } else {
                    self.conv_rank_cat(&a.ty, &f.params[i], a.cat)
                };
                match r {
                    Some(rank) => worst = worst.max(rank),
                    None => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                best = Some(match best {
                    Some(b) => b.min(worst),
                    None => worst,
                });
            }
        }
        best
    }

    pub(crate) fn udc_ctor_viable(&mut self, a: &CheckedExpr, param: &CppType) -> bool {
        let Some(cname) = Self::udc_target_class(param) else {
            return false;
        };
        let usable = matches!(a.ty, CppType::Pointer { .. } | CppType::Bool)
            || matches!(a.kind, CheckedExprKind::StrLit(_));
        if !usable {
            return false;
        }
        let mut probe = vec![a.clone()];
        self.resolve_ctor(&cname, &mut probe, &a.span).is_some()
    }
}

/// UDC conversion ([over.matches.funcs]): wrap the argument in the class
/// parameter's single-argument constructor (`Construct` mirrors the explicit
/// ctor-call path, C++ [conv.array]/[class.conv.ctor]).
impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn udc_convert_arg(
        &mut self,
        a: &CheckedExpr,
        param: &CppType,
        span: &Span,
    ) -> Option<CheckedExpr> {
        let cname = Self::udc_target_class(param)?;
        if !self.udc_ctor_viable(a, param) {
            return None;
        }
        let mut cargs = vec![a.clone()];
        let ctor = self.resolve_ctor(&cname, &mut cargs, span)?;
        Some(CheckedExpr {
            kind: CheckedExprKind::Construct {
                class_name: cname.clone(),
                ctor_mangled: Some(ctor),
                args: cargs,
                is_aggregate: false,
            },
            ty: param.clone(),
            cat: ValueCat::PRValue,
            span: a.span.clone(),
        })
    }

    /// Unwraps reference wrappers to the target class name for UDC matching
    /// (`const SV&` params participate in ctor conversion, C++
    /// [over.ics.ref]/[class.conv.ctor]).
    pub(crate) fn udc_target_class(param: &CppType) -> Option<String> {
        match param {
            CppType::Class(c) => Some(c.clone()),
            CppType::LValueRef { inner, .. } => match &**inner {
                CppType::Class(c) => Some(c.clone()),
                _ => None,
            },
            CppType::RValueRef { inner, .. } => match &**inner {
                CppType::Class(c) => Some(c.clone()),
                _ => None,
            },
            _ => None,
        }
    }
}

// --- stl_member_call ---
// ============================================================================
// STL member calls
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn stl_member_call(
        &mut self,
        recv: CheckedExpr,
        cname: &str,
        kind: StlKind,
        name: &str,
        args: Option<Vec<CheckedExpr>>,
        span: &Span,
    ) -> Option<CheckedExpr> {
        let mut args = args.unwrap_or_default();
        let stl_op = |op: StlCallOp, ty: CppType, a: Vec<CheckedExpr>| CheckedExpr {
            kind: CheckedExprKind::StlOp { op, args: a },
            ty,
            cat: ValueCat::PRValue,
            span: span.clone(),
        };
        let with_recv = |extra: Vec<CheckedExpr>| {
            let mut v = vec![recv.clone()];
            v.extend(extra);
            v
        };
        match kind {
            StlKind::String | StlKind::StringView => self.stl_string_call(&recv, name, args, span),
            StlKind::Vector(elem) => self.stl_vector_call(&recv, cname, elem, name, args, span),
            StlKind::Array(elem, len) => {
                self.stl_array_call(&recv, cname, elem, len, name, args, span)
            }
            StlKind::Map(k, v) | StlKind::UnorderedMap(k, v) => {
                self.stl_map_call(&recv, cname, k, v, name, args, span)
            }
            StlKind::Optional(inner) => match name {
                "has_value" => Some(stl_op(
                    StlCallOp::OptHasValue(inner),
                    CppType::Bool,
                    with_recv(vec![]),
                )),
                "value" => Some(stl_op(
                    StlCallOp::OptValue(inner.clone()),
                    inner,
                    with_recv(vec![]),
                )),
                "value_or" => {
                    let d = self.convert(args.remove(0), &inner, span);
                    Some(stl_op(
                        StlCallOp::OptValueOr(inner.clone()),
                        inner,
                        with_recv(vec![d]),
                    ))
                }
                "reset" => Some(stl_op(
                    StlCallOp::OptReset(inner),
                    CppType::Void,
                    with_recv(vec![]),
                )),
                _ => None,
            },
            StlKind::UniquePtr(inner) => match name {
                "get" => Some(stl_op(
                    StlCallOp::UniqueGet(inner.clone()),
                    CppType::Pointer {
                        pointee: Box::new(inner),
                        is_const: false,
                    },
                    with_recv(vec![]),
                )),
                "release" => Some(stl_op(
                    StlCallOp::UniqueRelease(inner.clone()),
                    CppType::Pointer {
                        pointee: Box::new(inner),
                        is_const: false,
                    },
                    with_recv(vec![]),
                )),
                "reset" => Some(stl_op(
                    StlCallOp::UniqueReset(inner, None),
                    CppType::Void,
                    with_recv(vec![]),
                )),
                _ => None,
            },
            StlKind::SharedPtr(inner) => match name {
                "get" => Some(stl_op(
                    StlCallOp::SharedGet(inner.clone()),
                    CppType::Pointer {
                        pointee: Box::new(inner),
                        is_const: false,
                    },
                    with_recv(vec![]),
                )),
                "use_count" => Some(stl_op(
                    StlCallOp::SharedUseCount(inner),
                    CppType::Long,
                    with_recv(vec![]),
                )),
                "reset" => Some(stl_op(
                    StlCallOp::SharedReset(inner),
                    CppType::Void,
                    with_recv(vec![]),
                )),
                _ => None,
            },
            StlKind::OStringStream => match name {
                "str" => Some(stl_op(
                    StlCallOp::OStringStreamStr,
                    CppType::Class("std::string".to_owned()),
                    with_recv(vec![]),
                )),
                _ => None,
            },
            StlKind::VectorIter(_)
            | StlKind::ArrayIter(_, _)
            | StlKind::MapIter(_, _)
            | StlKind::StringIter
            | StlKind::BackInsertIter(_) => None,
            StlKind::OStream { .. }
            | StlKind::NulloptT
            | StlKind::InitializerList(_)
            | StlKind::Pair(_, _) => None,
        }
    }
}

// --- array_call ---
impl<'s, 'a> Ck<'s, 'a> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn stl_array_call(
        &mut self,
        recv: &CheckedExpr,
        cname: &str,
        elem: CppType,
        len: u64,
        name: &str,
        mut args: Vec<CheckedExpr>,
        span: &Span,
    ) -> Option<CheckedExpr> {
        let stl_op = |op: StlCallOp, ty: CppType, a: Vec<CheckedExpr>| CheckedExpr {
            kind: CheckedExprKind::StlOp { op, args: a },
            ty,
            cat: ValueCat::PRValue,
            span: span.clone(),
        };
        let with_recv = |extra: Vec<CheckedExpr>| {
            let mut v = vec![recv.clone()];
            v.extend(extra);
            v
        };
        match name {
            "size" => Some(stl_op(
                StlCallOp::ArrSize(len),
                CppType::Long,
                with_recv(vec![]),
            )),
            "empty" => Some(stl_op(
                StlCallOp::ArrEmpty(len),
                CppType::Bool,
                with_recv(vec![]),
            )),
            "at" => {
                let i = args.remove(0);
                Some(stl_op(
                    StlCallOp::ArrIndex(elem.clone(), len),
                    elem,
                    with_recv(vec![i]),
                ))
            }
            "front" => Some(stl_op(
                StlCallOp::ArrFront(elem.clone(), len),
                elem,
                with_recv(vec![]),
            )),
            "back" => Some(stl_op(
                StlCallOp::ArrBack(elem.clone(), len),
                elem,
                with_recv(vec![]),
            )),
            "fill" => {
                let v = self.convert(args.remove(0), &elem, span);
                Some(stl_op(
                    StlCallOp::ArrFill(elem, len),
                    CppType::Void,
                    with_recv(vec![v]),
                ))
            }
            "begin" => Some(stl_op(
                StlCallOp::ArrBegin(elem.clone(), len),
                CppType::Class(format!("{cname}::iterator")),
                with_recv(vec![]),
            )),
            "end" => Some(stl_op(
                StlCallOp::ArrEnd(elem.clone(), len),
                CppType::Class(format!("{cname}::iterator")),
                with_recv(vec![]),
            )),
            _ => None,
        }
    }
}

// --- map_call ---
impl<'s, 'a> Ck<'s, 'a> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn stl_map_call(
        &mut self,
        recv: &CheckedExpr,
        cname: &str,
        k: CppType,
        v: CppType,
        name: &str,
        mut args: Vec<CheckedExpr>,
        span: &Span,
    ) -> Option<CheckedExpr> {
        let stl_op = |op: StlCallOp, ty: CppType, a: Vec<CheckedExpr>| CheckedExpr {
            kind: CheckedExprKind::StlOp { op, args: a },
            ty,
            cat: ValueCat::PRValue,
            span: span.clone(),
        };
        let with_recv = |extra: Vec<CheckedExpr>| {
            let mut v = vec![recv.clone()];
            v.extend(extra);
            v
        };
        let bool_t = CppType::Bool;
        match name {
            "at" => {
                let key = self.convert(args.remove(0), &k, span);
                Some(stl_op(
                    StlCallOp::MapAt(k.clone(), v.clone()),
                    v.clone(),
                    with_recv(vec![key]),
                ))
            }
            "insert" | "emplace" => {
                let (key, val) = if args.len() == 1 {
                    // insert(pair)
                    let p = args.remove(0);
                    let first = self.field_of(p.clone(), "first", span);
                    let second = self.field_of(p, "second", span);
                    (first, second)
                } else {
                    let key = self.convert(args.remove(0), &k, span);
                    let val = self.convert(args.remove(0), &v, span);
                    (key, val)
                };
                let op = if name == "insert" {
                    StlCallOp::MapInsert(k.clone(), v.clone())
                } else {
                    StlCallOp::MapEmplace(k.clone(), v.clone())
                };
                Some(stl_op(op, CppType::Void, with_recv(vec![key, val])))
            }
            "find" => {
                let key = self.convert(args.remove(0), &k, span);
                Some(stl_op(
                    StlCallOp::MapFind(k.clone(), v.clone()),
                    CppType::Class(format!("{cname}::iterator")),
                    with_recv(vec![key]),
                ))
            }
            "contains" | "count" => {
                let key = self.convert(args.remove(0), &k, span);
                let (op, ty) = if name == "contains" {
                    (StlCallOp::MapContains(k.clone(), v.clone()), bool_t)
                } else {
                    (StlCallOp::MapCount(k.clone(), v.clone()), CppType::Long)
                };
                Some(stl_op(op, ty, with_recv(vec![key])))
            }
            "erase" => {
                let key = self.convert(args.remove(0), &k, span);
                Some(stl_op(
                    StlCallOp::MapErase(k.clone(), v.clone()),
                    CppType::Long,
                    with_recv(vec![key]),
                ))
            }
            "size" => Some(stl_op(
                StlCallOp::MapSize(k.clone(), v.clone()),
                CppType::Long,
                with_recv(vec![]),
            )),
            "empty" => Some(stl_op(
                StlCallOp::MapEmpty(k.clone(), v.clone()),
                bool_t,
                with_recv(vec![]),
            )),
            "clear" => Some(stl_op(
                StlCallOp::MapClear(k.clone(), v.clone()),
                CppType::Void,
                with_recv(vec![]),
            )),
            "begin" => Some(stl_op(
                StlCallOp::MapBegin(k.clone(), v.clone()),
                CppType::Class(format!("{cname}::iterator")),
                with_recv(vec![]),
            )),
            "end" => Some(stl_op(
                StlCallOp::MapEnd(k.clone(), v.clone()),
                CppType::Class(format!("{cname}::iterator")),
                with_recv(vec![]),
            )),
            _ => None,
        }
    }
}

// --- string_call ---
impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn stl_string_call(
        &mut self,
        recv: &CheckedExpr,
        name: &str,
        mut args: Vec<CheckedExpr>,
        span: &Span,
    ) -> Option<CheckedExpr> {
        let strty = CppType::Class("std::string".to_owned());
        let stl_op = |op: StlCallOp, ty: CppType, a: Vec<CheckedExpr>| CheckedExpr {
            kind: CheckedExprKind::StlOp { op, args: a },
            ty,
            cat: ValueCat::PRValue,
            span: span.clone(),
        };
        let with_recv = |extra: Vec<CheckedExpr>| {
            let mut v = vec![recv.clone()];
            v.extend(extra);
            v
        };
        match name {
            "size" | "length" => Some(stl_op(StlCallOp::StrSize, CppType::Long, with_recv(vec![]))),
            "empty" => Some(stl_op(
                StlCallOp::StrEmpty,
                CppType::Bool,
                with_recv(vec![]),
            )),
            "clear" => Some(stl_op(
                StlCallOp::StrClear,
                CppType::Void,
                with_recv(vec![]),
            )),
            "push_back" => Some(stl_op(
                StlCallOp::StrPushBack,
                CppType::Void,
                with_recv(vec![args.remove(0)]),
            )),
            "append" => {
                let a = self.to_string_type(args.remove(0), span);
                Some(stl_op(StlCallOp::StrAppend, strty, with_recv(vec![a])))
            }
            "substr" => {
                let pos = args.remove(0);
                let len = if args.is_empty() {
                    CheckedExpr {
                        kind: CheckedExprKind::UIntLit(u64::MAX),
                        ty: CppType::ULong,
                        cat: ValueCat::PRValue,
                        span: span.clone(),
                    }
                } else {
                    args.remove(0)
                };
                let pos = self.convert(pos, &CppType::ULong, span);
                let len = self.convert(len, &CppType::ULong, span);
                Some(stl_op(
                    StlCallOp::StrSubstr,
                    strty,
                    with_recv(vec![pos, len]),
                ))
            }
            "find" => {
                let a = self.to_string_type(args.remove(0), span);
                Some(stl_op(
                    StlCallOp::StrFind,
                    CppType::ULong,
                    with_recv(vec![a]),
                ))
            }
            "rfind" => {
                let a = self.to_string_type(args.remove(0), span);
                Some(stl_op(
                    StlCallOp::StrRFind,
                    CppType::ULong,
                    with_recv(vec![a]),
                ))
            }
            "compare" => {
                let a = self.to_string_type(args.remove(0), span);
                Some(stl_op(
                    StlCallOp::StrCompare,
                    CppType::Int,
                    with_recv(vec![a]),
                ))
            }
            "c_str" => Some(stl_op(
                StlCallOp::StrCStr,
                CppType::const_char_ptr(),
                with_recv(vec![]),
            )),
            "at" => Some(stl_op(
                StlCallOp::StrIndex,
                CppType::Char,
                with_recv(vec![args.remove(0)]),
            )),
            "begin" => Some(stl_op(
                StlCallOp::StrBegin,
                CppType::Class("std::string::iterator".to_owned()),
                with_recv(vec![]),
            )),
            "end" => Some(stl_op(
                StlCallOp::StrEnd,
                CppType::Class("std::string::iterator".to_owned()),
                with_recv(vec![]),
            )),
            _ => None,
        }
    }
}

// --- vector_call ---
impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn stl_vector_call(
        &mut self,
        recv: &CheckedExpr,
        cname: &str,
        elem: CppType,
        name: &str,
        mut args: Vec<CheckedExpr>,
        span: &Span,
    ) -> Option<CheckedExpr> {
        let stl_op = |op: StlCallOp, ty: CppType, a: Vec<CheckedExpr>| CheckedExpr {
            kind: CheckedExprKind::StlOp { op, args: a },
            ty,
            cat: ValueCat::PRValue,
            span: span.clone(),
        };
        let with_recv = |extra: Vec<CheckedExpr>| {
            let mut v = vec![recv.clone()];
            v.extend(extra);
            v
        };
        match name {
            "push_back" | "emplace_back" => {
                let a = self.convert(args.remove(0), &elem, span);
                Some(stl_op(
                    StlCallOp::VecPushBack(elem),
                    CppType::Void,
                    with_recv(vec![a]),
                ))
            }
            "pop_back" => Some(stl_op(
                StlCallOp::VecPopBack(elem),
                CppType::Void,
                with_recv(vec![]),
            )),
            "size" => Some(stl_op(
                StlCallOp::VecSize(elem),
                CppType::Long,
                with_recv(vec![]),
            )),
            "empty" => Some(stl_op(
                StlCallOp::VecEmpty(elem),
                CppType::Bool,
                with_recv(vec![]),
            )),
            "capacity" => Some(stl_op(
                StlCallOp::VecCapacity(elem),
                CppType::Long,
                with_recv(vec![]),
            )),
            "reserve" => Some(stl_op(
                StlCallOp::VecReserve(elem),
                CppType::Void,
                with_recv(vec![args.remove(0)]),
            )),
            "resize" => Some(stl_op(
                StlCallOp::VecResize(elem),
                CppType::Void,
                with_recv(vec![args.remove(0)]),
            )),
            "clear" => Some(stl_op(
                StlCallOp::VecClear(elem),
                CppType::Void,
                with_recv(vec![]),
            )),
            "front" => Some(stl_op(
                StlCallOp::VecFront(elem.clone()),
                elem,
                with_recv(vec![]),
            )),
            "back" => Some(stl_op(
                StlCallOp::VecBack(elem.clone()),
                elem,
                with_recv(vec![]),
            )),
            "at" => {
                let i = args.remove(0);
                Some(stl_op(
                    StlCallOp::VecIndex(elem.clone()),
                    elem,
                    with_recv(vec![i]),
                ))
            }
            "data" => Some(stl_op(
                StlCallOp::VecData(elem.clone()),
                CppType::Pointer {
                    pointee: Box::new(elem),
                    is_const: false,
                },
                with_recv(vec![]),
            )),
            "begin" => Some(stl_op(
                StlCallOp::VecBegin(elem.clone()),
                CppType::Class(format!("{cname}::iterator")),
                with_recv(vec![]),
            )),
            "end" => Some(stl_op(
                StlCallOp::VecEnd(elem.clone()),
                CppType::Class(format!("{cname}::iterator")),
                with_recv(vec![]),
            )),
            "insert" => {
                let pos = args.remove(0);
                let v = self.convert(args.remove(0), &elem, span);
                Some(stl_op(
                    StlCallOp::VecInsert(elem),
                    CppType::Void,
                    with_recv(vec![pos, v]),
                ))
            }
            "erase" => {
                let pos = args.remove(0);
                Some(stl_op(
                    StlCallOp::VecErase(elem),
                    CppType::Void,
                    with_recv(vec![pos]),
                ))
            }
            _ => None,
        }
    }
}

// --- to_string_type ---
// ============================================================================
// Conversions & construction
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    #[allow(clippy::wrong_self_convention)]
    pub(crate) fn to_string_type(&mut self, e: CheckedExpr, span: &Span) -> CheckedExpr {
        let from = e.ty.clone();
        match &from {
            CppType::Class(cn) if cn == "std::string" || cn == "std::string_view" => e,
            CppType::Pointer { pointee, .. } if matches!(**pointee, CppType::Char) => CheckedExpr {
                kind: CheckedExprKind::StlOp {
                    op: StlCallOp::StrFromCStr,
                    args: vec![e],
                },
                ty: CppType::Class("std::string".to_owned()),
                cat: ValueCat::PRValue,
                span: span.clone(),
            },
            _ => {
                // Literal strings are already typed std::string
                if matches!(e.kind, CheckedExprKind::StrLit(_)) {
                    CheckedExpr {
                        ty: CppType::Class("std::string".to_owned()),
                        ..e
                    }
                } else {
                    self.err(
                        "E-CPP-BIND",
                        span,
                        format!("cannot convert '{}' to std::string", from.display()),
                        "use a string literal, std::string, or const char* value",
                    );
                    self.error_expr(span)
                }
            }
        }
    }

    pub(crate) fn class_has_user_copy_ctor(&mut self, cn: &str) -> bool {
        self.s.classes.get(cn).is_some_and(|ci| {
            ci.methods.iter().any(|m| {
                m.is_ctor
                    && m.params.len() == 1
                    && m.params[0].strip_ref() == &CppType::Class(cn.to_owned())
            })
        })
    }

    pub(crate) fn resolve_ctor(
        &mut self,
        cname: &str,
        args: &mut Vec<CheckedExpr>,
        span: &Span,
    ) -> Option<String> {
        let ctors: Vec<MethodInfo> = self
            .s
            .classes
            .get(cname)
            .map(|ci| {
                ci.methods
                    .iter()
                    .filter(|m| m.is_ctor)
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if ctors.is_empty() {
            // Implicit default ctor when zero args
            if args.is_empty() {
                return None;
            }
            // Aggregate copy: single arg of same type
            if args.len() == 1 && args[0].ty.strip_ref() == &CppType::Class(cname.to_owned()) {
                return None;
            }
            return None;
        }
        let mut viable: Vec<(u8, MethodInfo)> = Vec::new();
        for m in &ctors {
            if args.len() < m.min_args || args.len() > m.params.len() {
                continue;
            }
            let mut worst = 0u8;
            let mut ok = true;
            for (i, a) in args.iter().enumerate() {
                // StrLit decays to char-pointer before ctor param matching
                // (C++ [lex.string]/[conv.array]) — same rank-2 as overload.
                let rank = if crate::check_expr::is_strlit_to_char_pointer(a, &m.params[i]) {
                    Some(2u8)
                } else {
                    self.conv_rank_cat(&a.ty, &m.params[i], a.cat)
                };
                match rank {
                    Some(r) => worst = worst.max(r),
                    None => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                viable.push((worst, m.clone()));
            }
        }
        viable.sort_by_key(|(r, _)| *r);
        let best = viable.first().map(|(r, _)| *r);
        let top: Vec<MethodInfo> = viable
            .into_iter()
            .filter(|(r, _)| Some(*r) == best)
            .map(|(_, m)| m)
            .collect();
        if top.len() > 1 {
            let related: Vec<utiny_base::diagnostic::RelatedSpan> = top
                .iter()
                .map(|m| {
                    utiny_base::diagnostic::RelatedSpan::new(
                        self.s.file.to_owned(),
                        m.span.start,
                        m.span.end,
                        format!("candidate: {}", m.display_sig),
                    )
                })
                .collect();
            self.err_rel(
                "E-CPP-OVERLOAD-AMBIGUOUS",
                span,
                format!("call to constructor of '{cname}' is ambiguous"),
                "cast an argument or add an exact constructor to disambiguate",
                related,
            );
            return None;
        }
        let m = top.into_iter().next()?;
        // Default args
        for (_, d) in m.default_args.iter().enumerate().skip(args.len()) {
            if let Some(dx) = d {
                args.push(dx.clone());
            }
        }
        let params = m.params.clone();
        for (i, a) in args.iter_mut().enumerate() {
            *a = self.convert(
                std::mem::replace(a, self.error_expr(span)),
                &params[i],
                span,
            );
        }
        Some(m.mangled)
    }
}

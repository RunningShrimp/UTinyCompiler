use super::*;

// ============================================================================
// Standalone expression checking (default member initializers)
// ============================================================================

impl<'a> Sema<'a> {
    /// Checks a standalone expression outside a function body (e.g., a default
    /// member initializer), producing a best-effort `CheckedExpr`.
    pub fn check_standalone_expr(&mut self, expr: &Expr) -> CheckedExpr {
        use super::super::ast::{BinOp, ExprKind, UnaryOp};
        match &expr.kind {
            ExprKind::IntLit { value, .. } => CheckedExpr {
                kind: CheckedExprKind::IntLit(*value as i64),
                ty: CppType::Int,
                cat: ValueCat::PRValue,
                span: expr.span.clone(),
            },
            ExprKind::FloatLit { value, .. } => CheckedExpr {
                kind: CheckedExprKind::FloatLit(*value),
                ty: CppType::Double,
                cat: ValueCat::PRValue,
                span: expr.span.clone(),
            },
            ExprKind::BoolLit(b) => CheckedExpr {
                kind: CheckedExprKind::BoolLit(*b),
                ty: CppType::Bool,
                cat: ValueCat::PRValue,
                span: expr.span.clone(),
            },
            ExprKind::CharLit(c) => CheckedExpr {
                kind: CheckedExprKind::CharLit(*c),
                ty: CppType::Char,
                cat: ValueCat::PRValue,
                span: expr.span.clone(),
            },
            ExprKind::StrLit(b) => CheckedExpr {
                kind: CheckedExprKind::StrLit(b.clone()),
                ty: CppType::Class("std::string".to_owned()),
                cat: ValueCat::PRValue,
                span: expr.span.clone(),
            },
            ExprKind::Nullptr => CheckedExpr {
                kind: CheckedExprKind::Nullptr,
                ty: CppType::NullptrT,
                cat: ValueCat::PRValue,
                span: expr.span.clone(),
            },
            ExprKind::Ident(qn) => {
                let full = qn
                    .segments
                    .iter()
                    .map(|s| s.name.as_str())
                    .collect::<Vec<_>>()
                    .join("::");
                if let Some(v) = self.enum_consts.get(&full).cloned() {
                    return CheckedExpr {
                        kind: CheckedExprKind::StaticConst(v.1),
                        ty: CppType::Enum(v.0),
                        cat: ValueCat::PRValue,
                        span: expr.span.clone(),
                    };
                }
                if let Some((_, v)) = self
                    .static_class_consts
                    .iter()
                    .find(|((_, m), _)| m == &full)
                {
                    let vv = v.as_i64().unwrap_or(0);
                    return CheckedExpr {
                        kind: CheckedExprKind::StaticConst(vv),
                        ty: CppType::Int,
                        cat: ValueCat::PRValue,
                        span: expr.span.clone(),
                    };
                }
                CheckedExpr {
                    kind: CheckedExprKind::IntLit(0),
                    ty: CppType::Int,
                    cat: ValueCat::PRValue,
                    span: expr.span.clone(),
                }
            }
            ExprKind::Unary { op, expr: inner } => {
                let ce = self.check_standalone_expr(inner);
                match op {
                    UnaryOp::Neg => {
                        if let CheckedExprKind::IntLit(v) = ce.kind {
                            return CheckedExpr {
                                kind: CheckedExprKind::IntLit(-v),
                                ty: ce.ty,
                                cat: ce.cat,
                                span: expr.span.clone(),
                            };
                        }
                        ce
                    }
                    UnaryOp::Pos | UnaryOp::BitNot | UnaryOp::LogNot => ce,
                    _ => ce,
                }
            }
            ExprKind::Binary { op, lhs, rhs } => {
                let l = self.check_standalone_expr(lhs);
                let r = self.check_standalone_expr(rhs);
                if let (CheckedExprKind::IntLit(a), CheckedExprKind::IntLit(b)) = (&l.kind, &r.kind)
                {
                    let v = match op {
                        BinOp::Add => a + b,
                        BinOp::Sub => a - b,
                        BinOp::Mul => a * b,
                        BinOp::Div if *b != 0 => a / b,
                        BinOp::Mod if *b != 0 => a % b,
                        BinOp::Div | BinOp::Mod => 0,
                        _ => 0,
                    };
                    return CheckedExpr {
                        kind: CheckedExprKind::IntLit(v),
                        ty: CppType::Int,
                        cat: ValueCat::PRValue,
                        span: expr.span.clone(),
                    };
                }
                l
            }
            ExprKind::Cast {
                target,
                expr: inner,
                ..
            } => {
                let _ = target;
                self.check_standalone_expr(inner)
            }
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                let c = self.check_standalone_expr(cond);
                if let CheckedExprKind::IntLit(v) = c.kind {
                    if v != 0 {
                        return self.check_standalone_expr(then_expr);
                    }
                    return self.check_standalone_expr(else_expr);
                }
                if let CheckedExprKind::BoolLit(b) = c.kind {
                    if b {
                        return self.check_standalone_expr(then_expr);
                    }
                    return self.check_standalone_expr(else_expr);
                }
                c
            }
            _ => CheckedExpr {
                kind: CheckedExprKind::IntLit(0),
                ty: CppType::Int,
                cat: ValueCat::PRValue,
                span: expr.span.clone(),
            },
        }
    }
}

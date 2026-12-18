//! `_Generic` controlling-expression type inference, split out of
//! `lower_call.rs` to keep that dispatcher within budget.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn infer_generic_ctrl_type(&self, expr: &Expr) -> C11Result<C11Type> {
        let raw = match expr {
            Expr::IntLit(t, _, _) | Expr::FloatLit(t, _, _, _) => t.clone(),
            Expr::BoolLit(..) => C11Type::Bool,
            Expr::Null(_) => C11Type::Pointer {
                target: Box::new(C11Type::Void),
                quals: Qualifiers::default(),
            },
            Expr::Nullptr(_) => C11Type::Nullptr,
            Expr::StringLit(..) => C11Type::Pointer {
                target: Box::new(C11Type::Char),
                quals: Qualifiers::default(),
            },
            Expr::SizeofType(..) | Expr::SizeofValue(..) | Expr::AlignofType(..) => C11Type::ULong,
            Expr::Cast(t, _, _) | Expr::CompoundLiteral(t, _, _) => t.clone(),
            Expr::Var(name, _) => {
                if let Some(loc) = self.find_local(name) {
                    loc.ty
                } else if let Some((t, _)) = self
                    .env
                    .enum_consts
                    .get(name)
                    .or_else(|| self.env.constexpr_vals.get(name))
                {
                    t.clone()
                } else if let Some(sig) = self.visible.get(name.as_str()) {
                    C11Type::FuncPtr {
                        params: sig.params.clone(),
                        return_type: Box::new(sig.return_type.clone()),
                    }
                } else {
                    C11Type::Int
                }
            }
            Expr::AddrOf(inner, _) => {
                let it = self.infer_generic_ctrl_type(inner)?;
                C11Type::Pointer {
                    target: Box::new(it),
                    quals: Qualifiers::default(),
                }
            }
            Expr::Deref(inner, _) => match self.infer_generic_ctrl_type(inner)? {
                C11Type::Pointer { target, .. } | C11Type::Array(target, _) => *target,
                _ => C11Type::Int,
            },
            Expr::Index(base, _, _) => match self.infer_generic_ctrl_type(base)? {
                C11Type::Pointer { target, .. }
                | C11Type::Array(target, _)
                | C11Type::Vla(target) => *target,
                _ => C11Type::Int,
            },
            Expr::Field(base, fname, _) => match self.infer_generic_ctrl_type(base)? {
                C11Type::Struct(sid) => self
                    .env
                    .resolve_member_path(false, sid, fname)
                    .and_then(|p| p.last().map(|(_, _, _, t)| t.clone()))
                    .unwrap_or(C11Type::Int),
                C11Type::Union(uid) => self
                    .env
                    .resolve_member_path(true, uid, fname)
                    .and_then(|p| p.last().map(|(_, _, _, t)| t.clone()))
                    .unwrap_or(C11Type::Int),
                _ => C11Type::Int,
            },
            Expr::Arrow(base, fname, _) => match self.infer_generic_ctrl_type(base)? {
                C11Type::Pointer { target, .. } => match *target {
                    C11Type::Struct(sid) => self.env.structs[sid]
                        .flex_member
                        .as_ref()
                        .filter(|(n, _, _)| n == fname)
                        .map(|(_, elem_ty, _)| C11Type::Pointer {
                            target: Box::new(elem_ty.clone()),
                            quals: Qualifiers::default(),
                        })
                        .or_else(|| {
                            self.env
                                .resolve_member_path(false, sid, fname)
                                .and_then(|p| p.last().map(|(_, _, _, t)| t.clone()))
                        })
                        .unwrap_or(C11Type::Int),
                    C11Type::Union(uid) => self
                        .env
                        .resolve_member_path(true, uid, fname)
                        .and_then(|p| p.last().map(|(_, _, _, t)| t.clone()))
                        .unwrap_or(C11Type::Int),
                    _ => C11Type::Int,
                },
                _ => C11Type::Int,
            },
            Expr::Call(callee, _, _) => {
                if let Expr::Var(name, _) = callee.as_ref() {
                    self.visible
                        .get(name.as_str())
                        .map(|s| s.return_type.clone())
                        .unwrap_or(C11Type::Int)
                } else {
                    C11Type::Int
                }
            }
            Expr::Unary(UnaryOp::Not, _, _) => C11Type::Int,
            Expr::Unary(_, inner, _) => self.infer_generic_ctrl_type(inner)?,
            Expr::Binary(op, l, r, _) => {
                if matches!(
                    op,
                    BinOp::Eq
                        | BinOp::Ne
                        | BinOp::Lt
                        | BinOp::Le
                        | BinOp::Gt
                        | BinOp::Ge
                        | BinOp::And
                        | BinOp::Or
                ) {
                    C11Type::Int
                } else {
                    let lt = self.infer_generic_ctrl_type(l)?;
                    let rt = self.infer_generic_ctrl_type(r)?;
                    C11Type::usual_arith_conv(&lt, &rt, self.env)
                }
            }
            Expr::Ternary(_, y, n, _) => {
                let yt = self.infer_generic_ctrl_type(y)?;
                let nt = self.infer_generic_ctrl_type(n)?;
                if yt.is_arithmetic() && nt.is_arithmetic() {
                    C11Type::usual_arith_conv(&yt, &nt, self.env)
                } else {
                    yt
                }
            }
            Expr::CondOmitted(a, b, _) => {
                let at = self.infer_generic_ctrl_type(a)?;
                let bt = self.infer_generic_ctrl_type(b)?;
                if at.is_arithmetic() && bt.is_arithmetic() {
                    C11Type::usual_arith_conv(&at, &bt, self.env)
                } else {
                    at
                }
            }
            Expr::Comma(_, r, _) => self.infer_generic_ctrl_type(r)?,
            Expr::PostIncDec(inner, _, _) | Expr::Assign(inner, _, _, _) => {
                self.infer_generic_ctrl_type(inner)?
            }
            Expr::Generic { .. } => C11Type::Int,
            // Statement-expression value types are only known after the
            // embedded block lowers; conservative Int fallback (a `_Generic`
            // controlling statement expression is not a kernel shape).
            Expr::StatementExpression { .. } => C11Type::Int,
        };
        // C11 §6.5.1.1p2: array-to-pointer decay + strip top-level pointer target const
        Ok(match raw {
            C11Type::Array(elem, _) | C11Type::Vla(elem) => C11Type::Pointer {
                target: elem,
                quals: Qualifiers::default(),
            },
            other => other,
        })
    }
}

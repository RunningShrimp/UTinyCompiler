//! Static type of a `_Generic` expression for `sizeof(expr)`: select the
//! association matching the controlling expression's converted type, then
//! type the chosen expression without lowering it (kernel READ_ONCE wraps
//! `sizeof((_Generic(...))->field)` inside __compiletime_assert).

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn static_generic_ty(
        &mut self,
        ctrl: &Expr,
        assocs: &[(Option<C11Type>, Expr)],
    ) -> Option<C11Type> {
        let raw = match ctrl {
            Expr::Nullptr(_) => Some(C11Type::Nullptr),
            Expr::Var(name, _) => self.expr_static_ty(ctrl).or_else(|| {
                self.visible.get(name.as_str()).map(|sig| C11Type::FuncPtr {
                    params: sig.params.clone(),
                    return_type: Box::new(sig.return_type.clone()),
                    is_variadic: sig.is_variadic,
                })
            }),
            other => self.expr_static_ty(other),
        }?;
        let quals = match ctrl {
            Expr::Var(name, _) => self
                .find_local(name)
                .map_or(Qualifiers::default(), |l| l.quals),
            _ => Qualifiers::default(),
        };
        let ctrl_ty = match raw {
            C11Type::Array(elem, _) | C11Type::IncompleteArray(elem) | C11Type::Vla(elem) => {
                C11Type::Pointer {
                    target: elem,
                    quals,
                }
            }
            other => other,
        };
        let mut default_expr = None;
        for (opt_ty, aexpr) in assocs {
            match opt_ty {
                None => default_expr = Some(aexpr),
                Some(cand) if c11_types_compatible(&ctrl_ty, cand, self.env) => {
                    return self.expr_static_ty(aexpr);
                }
                Some(_) => {}
            }
        }
        default_expr.and_then(|e| self.expr_static_ty(e))
    }
}

use super::*;

impl<'a> FnChecker<'a> {
    pub(super) fn check_tuple(&mut self, elems: &[Expr], expected: Option<&Ty>) -> Ty {
        let elem_expected: Vec<Option<Ty>> = match expected {
            Some(Ty::Tuple(ts)) if ts.len() == elems.len() => {
                ts.iter().cloned().map(Some).collect()
            }
            _ => vec![None; elems.len()],
        };
        let tys: Vec<Ty> = elems
            .iter()
            .enumerate()
            .map(|(i, e)| self.check_expr(e, elem_expected.get(i).and_then(|x| x.as_ref())))
            .collect();
        if tys.is_empty() {
            // Canonicalize the unit expression `()` to `Ty::Unit`.
            Ty::Unit
        } else {
            Ty::Tuple(tys)
        }
    }

    pub(super) fn check_array(&mut self, elems: &[Expr], expected: Option<&Ty>) -> Ty {
        let elem_expected = match expected {
            Some(Ty::Array { elem, .. }) => Some((**elem).clone()),
            _ => None,
        };
        let mut elem_ty = elem_expected.clone().unwrap_or(Ty::Infer);
        for e in elems {
            let t = self.check_expr(e, elem_expected.as_ref());
            elem_ty = self
                .unify(&t, &elem_ty)
                .unwrap_or_else(|| self.unify_or_report(&elem_ty, &t, &e.span));
        }
        Ty::Array {
            elem: Box::new(elem_ty.resolve_defaults()),
            len: elems.len(),
        }
    }

    pub(super) fn check_array_repeat(
        &mut self,
        elem: &Expr,
        len: &Expr,
        expected: Option<&Ty>,
    ) -> Ty {
        let elem_expected = match expected {
            Some(Ty::Array { elem, .. }) => Some((**elem).clone()),
            _ => None,
        };
        let t = self.check_expr(elem, elem_expected.as_ref());
        let n = const_eval_int_prog(self.prog, len, &self.module).unwrap_or(0);
        Ty::Array {
            elem: Box::new(t.resolve_defaults()),
            len: usize::try_from(n).unwrap_or(0),
        }
    }
}

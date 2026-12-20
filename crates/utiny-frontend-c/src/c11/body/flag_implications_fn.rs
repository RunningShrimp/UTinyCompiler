//! Flag truthiness implications for uninitialized-local analysis.
//!
//! Host-tool code commonly uses a boolean flag set in the same branch that
//! initializes a value, then branches on the flag (`if (!seed_set)`).  When a
//! local integer/boolean flag is assigned a nonzero constant, remember every
//! currently-initialized local; a later branch where that flag is known
//! truthy then treats those locals as initialized.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn record_flag_implication(&mut self, name: &str, rhs: &Expr) {
        let value = match rhs {
            Expr::BoolLit(b, _) => Some(u8::from(*b)),
            Expr::Cast(_, inner, _) => match inner.as_ref() {
                Expr::IntLit(_, v, _) => Some(u8::from(*v != 0)),
                Expr::BoolLit(b, _) => Some(u8::from(*b)),
                _ => rhs.const_int_value(self.env).map(|v| u8::from(v != 0)),
            },
            _ => rhs.const_int_value(self.env).map(|v| u8::from(v != 0)),
        };
        match value {
            Some(0) => {
                self.flag_implies.remove(name);
                return;
            }
            Some(_) => {}
            None => return,
        }
        let Some(loc) = self.find_local(name) else {
            return;
        };
        if !(loc.ty.is_integer() || matches!(loc.ty.strip_aligned(), C11Type::Bool)) {
            return;
        }
        let mut implied = Vec::new();
        let mut seen = BTreeSet::new();
        for sc in &self.scopes {
            for (n, l) in sc {
                if n == name
                    || l.is_static_or_global
                    || l.is_param
                    || l.ty.is_poisoned()
                    || l.init != InitState::Initialized
                {
                    continue;
                }
                if seen.insert(n.clone()) {
                    implied.push((n.clone(), l.declaration.clone()));
                }
            }
        }
        self.flag_implies.insert(name.to_owned(), implied);
    }

    pub(super) fn apply_flag_implications(&mut self, cond: &Expr, cond_truth: bool) {
        let Some(flag) = self.positive_flag(cond, cond_truth) else {
            return;
        };
        let Some(implied) = self.flag_implies.get(&flag).cloned() else {
            return;
        };
        for (name, decl) in implied {
            if let Some(loc) = self.find_local_mut(&name)
                && loc.declaration == decl
            {
                loc.init = InitState::Initialized;
                loc.init_guard = None;
            }
        }
    }

    fn positive_flag(&self, cond: &Expr, truth: bool) -> Option<String> {
        match cond {
            Expr::Var(n, _) if truth => Some(n.clone()),
            Expr::Unary(UnaryOp::Not, inner, _) => self.positive_flag(inner, !truth),
            Expr::Binary(BinOp::Ne, l, r, _) if truth => self.flag_vs_zero(l, r),
            Expr::Binary(BinOp::Ne, l, r, _) if !truth => None,
            Expr::Binary(BinOp::Eq, l, r, _) if !truth => self.flag_vs_zero(l, r),
            Expr::Binary(BinOp::And, l, r, _) if truth => self
                .positive_flag(l, true)
                .or_else(|| self.positive_flag(r, true)),
            _ => None,
        }
    }

    fn flag_vs_zero(&self, l: &Expr, r: &Expr) -> Option<String> {
        let zero = |e: &Expr| e.const_int_value(self.env) == Some(0);
        match (l, r) {
            (Expr::Var(n, _), e) | (e, Expr::Var(n, _)) if zero(e) => Some(n.clone()),
            _ => None,
        }
    }
}

//! Canonical condition keys for cross-branch uninitialized-local guards.
//!
//! Repeated `if (flags & MASK)` / `if (p->field & MASK)` and integer
//! comparisons can guard a local initialized on one side of the first branch.
//! Keys nest the referenced lvalue path (`v:`/`d:`/`f:`/`a:`) so existing
//! dependency invalidation (`guard_mentions` / `resolve_guard_target`) still
//! sees the root local and field path.

use super::*;

pub(super) fn comparison_key_from_base(base: &str, op: BinOp, value: i128) -> Option<String> {
    let name = match op {
        BinOp::Eq => "eq",
        BinOp::Ne => "ne",
        BinOp::Lt => "lt",
        BinOp::Le => "le",
        BinOp::Gt => "gt",
        BinOp::Ge => "ge",
        _ => return None,
    };
    Some(format!("c:{base}:{name}:{value}"))
}

pub(super) fn comparison_tag_from_base(base: &str, op: BinOp, value: i128) -> Option<String> {
    comparison_key_from_base(base, op, value).map(|k| format!("$cond:{k}:T"))
}

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn condition_key(&self, expr: &Expr) -> Option<String> {
        match expr {
            Expr::Binary(BinOp::BitAnd, l, r, _) => self.bitmask_key(l, r),
            Expr::Binary(
                op @ (BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge),
                l,
                r,
                _,
            ) => self.comparison_key(*op, l, r),
            Expr::Call(callee, args, _) if args.len() == 1 => {
                let Expr::Var(name, _) = callee.as_ref() else {
                    return None;
                };
                if self.find_local(name).is_some()
                    || !self.env.predicate_summaries.contains_key(name)
                {
                    return None;
                }
                let arg = self.predicate_arg_key(&args[0])?;
                Some(format!("p:{name}:{arg}"))
            }
            _ => self.lvalue_key(expr),
        }
    }

    /// Strict argument key for summarized predicates: only a simple local
    /// pointer variable (`v:<name>`). Casts (including width/sign changes),
    /// member/deref/index lvalues, globals, address-taken, escaped, volatile
    /// or atomic locals cannot carry a stable predicate condition key.
    fn predicate_arg_key(&self, expr: &Expr) -> Option<String> {
        let Expr::Var(name, _) = expr else {
            return None;
        };
        if self.enum_const_resolves(name).is_some() || !self.var_resolves_to_local(name) {
            return None;
        }
        let loc = self.find_local(name)?;
        if loc.is_static_or_global
            || loc.is_stack_cell
            || loc.quals.is_volatile
            || loc.quals.is_atomic
            || loc.ty.is_poisoned()
            || !loc.ty.is_pointer_or_func()
            || self.addressed.contains(name)
            || self.escaped_names().contains_name(name)
        {
            return None;
        }
        Some(format!("v:{name}"))
    }

    fn lvalue_key(&self, expr: &Expr) -> Option<String> {
        match expr {
            Expr::Var(name, _) => {
                if self.enum_const_resolves(name).is_some() {
                    return None;
                }
                Some(format!("v:{name}"))
            }
            Expr::Field(base, field, _) => Some(format!("f:{}:{field}", self.lvalue_key(base)?)),
            Expr::Arrow(base, field, _) => Some(format!("a:{}:{field}", self.lvalue_key(base)?)),
            Expr::Deref(base, _) => Some(format!("d:{}", self.lvalue_key(base)?)),
            Expr::Cast(_, base, _) => self.lvalue_key(base),
            _ => None,
        }
    }

    /// Operand key for bit-mask/comparison expressions: pure lvalue paths
    /// (including nested bit-masks) only. Calls, assignments, increments and
    /// casts are rejected so the key cannot hide a value-changing operation.
    fn operand_key(&self, expr: &Expr) -> Option<String> {
        match expr {
            Expr::Var(name, _) => {
                if self.enum_const_resolves(name).is_some() {
                    return None;
                }
                Some(format!("v:{name}"))
            }
            Expr::Field(base, field, _) => Some(format!("f:{}:{field}", self.operand_key(base)?)),
            Expr::Arrow(base, field, _) => Some(format!("a:{}:{field}", self.operand_key(base)?)),
            Expr::Deref(base, _) => Some(format!("d:{}", self.operand_key(base)?)),
            Expr::Binary(BinOp::BitAnd, l, r, _) => self.bitmask_key(l, r),
            _ => None,
        }
    }

    fn bitmask_key(&self, l: &Expr, r: &Expr) -> Option<String> {
        let (base, mask) = if let Some(mask) = self.const_int_operand(r) {
            (self.operand_key(l)?, mask)
        } else {
            let mask = self.const_int_operand(l)?;
            (self.operand_key(r)?, mask)
        };
        Some(format!("m:{base}:{mask}"))
    }

    fn comparison_key(&self, op: BinOp, l: &Expr, r: &Expr) -> Option<String> {
        let (base, op, value) = if let Some(value) = self.const_int_operand(r) {
            (self.operand_key(l)?, op, value)
        } else {
            let value = self.const_int_operand(l)?;
            let flipped = match op {
                BinOp::Lt => BinOp::Gt,
                BinOp::Le => BinOp::Ge,
                BinOp::Gt => BinOp::Lt,
                BinOp::Ge => BinOp::Le,
                other => other,
            };
            (self.operand_key(r)?, flipped, value)
        };
        comparison_key_from_base(&base, op, value)
    }

    /// Constants used in keys must not read a runtime local that happens to
    /// share a name with an enum/constexpr entry.
    pub(super) fn const_int_operand(&self, expr: &Expr) -> Option<i128> {
        if self.const_expr_reads_local(expr) {
            return None;
        }
        expr.const_int_value(self.env)
    }

    fn const_expr_reads_local(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Var(name, _) => self.var_resolves_to_local(name),
            Expr::Unary(_, inner, _) | Expr::Cast(_, inner, _) => {
                self.const_expr_reads_local(inner)
            }
            Expr::Binary(_, l, r, _) => {
                self.const_expr_reads_local(l) || self.const_expr_reads_local(r)
            }
            Expr::Ternary(cond, yes, no, _) => {
                self.const_expr_reads_local(cond)
                    || self.const_expr_reads_local(yes)
                    || self.const_expr_reads_local(no)
            }
            Expr::CondOmitted(a, b, _) => {
                self.const_expr_reads_local(a) || self.const_expr_reads_local(b)
            }
            _ => false,
        }
    }
}

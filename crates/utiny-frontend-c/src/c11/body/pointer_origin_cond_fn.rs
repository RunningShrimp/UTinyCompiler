//! r18-K1: structured condition facts captured from `if` condition ASTs.

use super::condition_mutation_fn::mutated_or_escaped_locals;
use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Structured truthy facts of `expr` (or its falsity when `!when_true`):
    /// the same decomposition as `collect_truthy_when`, but only for simple
    /// locals and comparisons whose C conversions preserve interval order.
    pub(super) fn origin_guard_facts_for(&self, expr: &Expr, when_true: bool) -> Vec<OriginFact> {
        if !self.origin_proofs_enabled {
            return Vec::new();
        }
        let unstable = mutated_or_escaped_locals(expr, self.tokens);
        let mut out = Vec::new();
        self.collect_origin_guard_facts(expr, when_true, &unstable, &mut out);
        out
    }

    fn collect_origin_guard_facts(
        &self,
        expr: &Expr,
        when_true: bool,
        unstable: &BTreeSet<String>,
        out: &mut Vec<OriginFact>,
    ) {
        match expr {
            Expr::Unary(UnaryOp::Not, inner, _) => {
                self.collect_origin_guard_facts(inner, !when_true, unstable, out);
            }
            Expr::Binary(BinOp::And, l, r, _) if when_true => {
                self.collect_origin_guard_facts(l, true, unstable, out);
                self.collect_origin_guard_facts(r, true, unstable, out);
            }
            Expr::Binary(BinOp::Or, l, r, _) if !when_true => {
                self.collect_origin_guard_facts(l, false, unstable, out);
                self.collect_origin_guard_facts(r, false, unstable, out);
            }
            Expr::Var(name, _) => {
                if unstable.contains(name) {
                    return;
                }
                let Some(loc) = self.find_local(name) else {
                    return;
                };
                if !self.origin_ref_stable(name, &loc)
                    || !(loc.ty.is_integer() || loc.ty.is_pointer_or_func())
                {
                    return;
                }
                let tag = format!("$cond:v:{name}:{}", if when_true { 'T' } else { 'F' });
                push_origin_fact(
                    out,
                    OriginFact {
                        tag,
                        refs: vec![(name.clone(), loc.declaration.clone(), loc.write_count)],
                    },
                );
            }
            Expr::Binary(..) => self.collect_origin_comparison(expr, when_true, unstable, out),
            _ => {}
        }
    }

    fn collect_origin_comparison(
        &self,
        expr: &Expr,
        when_true: bool,
        unstable: &BTreeSet<String>,
        out: &mut Vec<OriginFact>,
    ) {
        let Some(tag) = self.condition_tag(expr, when_true) else {
            return;
        };
        let Some(parsed) = parse_cond_tag(&tag) else {
            return;
        };
        let Some((const_expr, name)) = self.origin_comparison_operand(expr, &parsed) else {
            return;
        };
        if unstable.contains(&name) {
            return;
        }
        let Some(loc) = self.find_local(&name) else {
            return;
        };
        if !self.origin_ref_stable(&name, &loc)
            || !self.origin_comparison_safe(&loc, const_expr, parsed.cmp.as_ref())
        {
            return;
        }
        push_origin_fact(
            out,
            OriginFact {
                tag,
                refs: vec![(name, loc.declaration.clone(), loc.write_count)],
            },
        );
    }

    fn origin_comparison_operand<'e>(
        &self,
        expr: &'e Expr,
        parsed: &ParsedCondTag,
    ) -> Option<(&'e Expr, String)> {
        let (parsed_op, parsed_value) = parsed.cmp.as_ref()?;
        let Expr::Binary(op, l, r, _) = expr else {
            return None;
        };
        if let Some(value) = self.const_int_operand(r) {
            let Expr::Var(name, _) = l.as_ref() else {
                return None;
            };
            if binop_cmp_name(*op) == Some(*parsed_op) && value == *parsed_value {
                return Some((r, name.clone()));
            }
        }
        if let Some(value) = self.const_int_operand(l) {
            let Expr::Var(name, _) = r.as_ref() else {
                return None;
            };
            if flipped_cmp_name(*op) == Some(*parsed_op) && value == *parsed_value {
                return Some((l, name.clone()));
            }
        }
        None
    }

    fn origin_comparison_safe(
        &self,
        loc: &Local,
        const_expr: &Expr,
        cmp: Option<&(&'static str, i128)>,
    ) -> bool {
        let Some(&(op, value)) = cmp else {
            return false;
        };
        let ty = loc.ty.strip_aligned();
        if matches!(ty, C11Type::Bool) {
            return true;
        }
        if matches!(ty, C11Type::Pointer { .. } | C11Type::FuncPtr { .. }) {
            return matches!(op, "eq" | "ne") && value == 0;
        }
        if !ty.is_integer() {
            return false;
        }
        let Some((_, signed)) = ty.int_info(self.env) else {
            return false;
        };
        if signed {
            self.const_expr_signedness(const_expr) == Some(true)
        } else {
            value >= 0
        }
    }

    fn const_expr_signedness(&self, expr: &Expr) -> Option<bool> {
        match expr {
            Expr::IntLit(ty, _, _) | Expr::Cast(ty, _, _) => self.type_signedness(ty),
            Expr::BoolLit(_, _) => Some(true),
            Expr::Unary(_, inner, _) => self.const_expr_signedness(inner),
            _ => None,
        }
    }

    fn type_signedness(&self, ty: &C11Type) -> Option<bool> {
        let t = ty.strip_aligned();
        if matches!(t, C11Type::Bool) {
            return Some(true);
        }
        let (width, signed) = t.int_info(self.env)?;
        if !signed && width.bits() < 32 {
            return Some(true);
        }
        Some(signed)
    }
}

fn push_origin_fact(out: &mut Vec<OriginFact>, fact: OriginFact) {
    if !out.iter().any(|existing| existing.tag == fact.tag) {
        out.push(fact);
    }
}

fn binop_cmp_name(op: BinOp) -> Option<&'static str> {
    match op {
        BinOp::Eq => Some("eq"),
        BinOp::Ne => Some("ne"),
        BinOp::Lt => Some("lt"),
        BinOp::Le => Some("le"),
        BinOp::Gt => Some("gt"),
        BinOp::Ge => Some("ge"),
        _ => None,
    }
}

fn flipped_cmp_name(op: BinOp) -> Option<&'static str> {
    match op {
        BinOp::Eq => Some("eq"),
        BinOp::Ne => Some("ne"),
        BinOp::Lt => Some("gt"),
        BinOp::Le => Some("ge"),
        BinOp::Gt => Some("lt"),
        BinOp::Ge => Some("le"),
        _ => None,
    }
}

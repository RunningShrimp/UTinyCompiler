//! r18-K1: structured condition facts captured from `if` condition ASTs.
//!
//! r18-U1: origin guard facts only trust a single integer literal token on
//! the constant side of a comparison (optionally wrapped in parentheses, or
//! prefixed by one unary `-` for a signed literal). General constant folding
//! is deliberately not used here: any operator, `sizeof`, cast, `~`,
//! division, character constant or enum constant is treated as an unknown
//! runtime value, so no guard fact is produced (conservative non-proof).

use super::condition_mutation_fn::mutated_or_escaped_locals;
use super::*;

#[derive(Clone, Copy)]
struct BareIntLit {
    value: i128,
    signed: bool,
}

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
        let Some((tag, lit, name, cmp)) = self.origin_comparison_literal(expr, when_true) else {
            return;
        };
        if unstable.contains(&name) {
            return;
        }
        let Some(loc) = self.find_local(&name) else {
            return;
        };
        if !self.origin_ref_stable(&name, &loc) || !self.origin_comparison_safe(&loc, lit, cmp) {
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

    /// Builds the canonical comparison tag only when the constant side is a
    /// single integer-literal token (or one unary minus plus such a token).
    /// Returns the tag, literal value signedness and normalized operator.
    fn origin_comparison_literal(
        &self,
        expr: &Expr,
        when_true: bool,
    ) -> Option<(String, BareIntLit, String, &'static str)> {
        let Expr::Binary(op, l, r, _) = expr else {
            return None;
        };
        let (cmp, lit, name) = match self.bare_int_literal(r) {
            Some(lit) => (binop_cmp_name(*op)?, lit, expr_var_name(l)?),
            None => {
                let lit = self.bare_int_literal(l)?;
                (flipped_cmp_name(*op)?, lit, expr_var_name(r)?)
            }
        };
        // Match `condition_key`'s local-vs-enum-constant guard.
        if self.enum_const_resolves(&name).is_some() {
            return None;
        }
        let tag = format!(
            "$cond:c:v:{name}:{cmp}:{}:{}",
            lit.value,
            if when_true { 'T' } else { 'F' }
        );
        Some((tag, lit, name, cmp))
    }

    fn bare_int_literal(&self, expr: &Expr) -> Option<BareIntLit> {
        match expr {
            Expr::IntLit(ty, bits, span) => {
                if !self.int_token_at(span) {
                    return None;
                }
                Some(BareIntLit {
                    value: self.int_literal_value(ty, *bits)?,
                    signed: self.type_signedness(ty)?,
                })
            }
            Expr::Unary(UnaryOp::Neg, inner, span) => {
                let Expr::IntLit(ty, bits, inner_span) = inner.as_ref() else {
                    return None;
                };
                if !self.single_neg_tokens(span, inner_span) {
                    return None;
                }
                Some(BareIntLit {
                    value: -self.int_literal_value(ty, *bits)?,
                    signed: self.type_signedness(ty)?,
                })
            }
            _ => None,
        }
    }

    fn int_token_at(&self, span: &Range<usize>) -> bool {
        let idx = self.tokens.partition_point(|t| t.span.start < span.start);
        self.tokens
            .get(idx)
            .is_some_and(|t| t.span == *span && matches!(t.kind, TokenKind::IntLit(_)))
    }

    fn single_neg_tokens(&self, outer: &Range<usize>, inner: &Range<usize>) -> bool {
        let idx = self.tokens.partition_point(|t| t.span.start < outer.start);
        let Some(sign) = self.tokens.get(idx) else {
            return false;
        };
        let Some(lit) = self.tokens.get(idx + 1) else {
            return false;
        };
        sign.span.start == outer.start
            && sign.span.end <= inner.start
            && matches!(&sign.kind, TokenKind::Symbol(s) if s == "-")
            && lit.span == *inner
            && lit.span.end == outer.end
            && matches!(lit.kind, TokenKind::IntLit(_))
    }

    fn int_literal_value(&self, ty: &C11Type, bits: u64) -> Option<i128> {
        let (width, signed) = ty.int_info(self.env)?;
        Some(if signed {
            i128::from(utiny_core::numerics::sign_extend(bits, width.bits()))
        } else {
            i128::from(bits)
        })
    }

    fn origin_comparison_safe(&self, loc: &Local, lit: BareIntLit, cmp: &str) -> bool {
        let ty = loc.ty.strip_aligned();
        if matches!(ty, C11Type::Bool) {
            return true;
        }
        if matches!(ty, C11Type::Pointer { .. } | C11Type::FuncPtr { .. }) {
            return matches!(cmp, "eq" | "ne") && lit.value == 0;
        }
        if !ty.is_integer() {
            return false;
        }
        let Some((_, signed)) = ty.int_info(self.env) else {
            return false;
        };
        if signed { lit.signed } else { lit.value >= 0 }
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

fn expr_var_name(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Var(name, _) => Some(name.clone()),
        _ => None,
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

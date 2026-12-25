//! `Expr::const_int_value`: integer constant folding for body expressions
//! (split out of `local.rs` to keep the 300-line ratchet when `Expr::Ternary`
//! gained constant folding in r18-c30).

use super::*;

impl Expr {
    pub(super) fn const_int_value(&self, env: &C11TypeEnv) -> Option<i128> {
        match self {
            Self::IntLit(ty, bits, _) => {
                let (w, signed) = ty.int_info(env)?;
                Some(if signed {
                    i128::from(utiny_core::numerics::sign_extend(*bits, w.bits()))
                } else {
                    i128::from(*bits)
                })
            }
            Self::BoolLit(b, _) => Some(i128::from(*b)),
            Self::SizeofType(ty, _) => env.size_and_align(ty).map(|(sz, _)| i128::from(sz)),
            Self::AlignofType(ty, _) => env.size_and_align(ty).map(|(_, al)| i128::from(al)),
            Self::Unary(UnaryOp::Neg, inner, _) => Some(-inner.const_int_value(env)?),
            Self::Unary(UnaryOp::Plus, inner, _) => inner.const_int_value(env),
            Self::Unary(UnaryOp::BitNot, inner, _) => Some(!inner.const_int_value(env)?),
            Self::Unary(UnaryOp::Not, inner, _) => {
                Some(i128::from(inner.const_int_value(env)? == 0))
            }
            Self::Binary(op, l, r, _) => match op {
                // Short-circuit identities: a constant-zero left of `&&` or a
                // constant-nonzero left of `||` decides the result without the
                // other operand being constant (`if (1 || kmem_cache_debug(s))`
                // in kernel mm/slub.c). The other side still decides when its
                // constant value forces the result (`x && 0`, `x || 1`).
                BinOp::And => {
                    let lv = l.const_int_value(env);
                    if lv == Some(0) {
                        return Some(0);
                    }
                    let rv = r.const_int_value(env);
                    if rv == Some(0) {
                        return Some(0);
                    }
                    (lv.is_some() && rv.is_some()).then_some(1)
                }
                BinOp::Or => {
                    let lv = l.const_int_value(env);
                    if lv.is_some_and(|v| v != 0) {
                        return Some(1);
                    }
                    let rv = r.const_int_value(env);
                    if rv.is_some_and(|v| v != 0) {
                        return Some(1);
                    }
                    (lv.is_some() && rv.is_some()).then_some(0)
                }
                _ => {
                    let lv = l.const_int_value(env)?;
                    let rv = r.const_int_value(env)?;
                    Some(match op {
                        BinOp::Add => lv.checked_add(rv)?,
                        BinOp::Sub => lv.checked_sub(rv)?,
                        BinOp::Mul => lv.checked_mul(rv)?,
                        BinOp::Div => lv.checked_div(rv)?,
                        BinOp::Rem => lv.checked_rem(rv)?,
                        BinOp::Shl => lv.wrapping_shl(rv.clamp(0, 127) as u32),
                        BinOp::Shr => lv.wrapping_shr(rv.clamp(0, 127) as u32),
                        BinOp::BitAnd => lv & rv,
                        BinOp::BitXor => lv ^ rv,
                        BinOp::BitOr => lv | rv,
                        BinOp::Eq => i128::from(lv == rv),
                        BinOp::Ne => i128::from(lv != rv),
                        BinOp::Lt => i128::from(lv < rv),
                        BinOp::Le => i128::from(lv <= rv),
                        BinOp::Gt => i128::from(lv > rv),
                        BinOp::Ge => i128::from(lv >= rv),
                        BinOp::And | BinOp::Or => unreachable!("short-circuited above"),
                    })
                }
            },
            Self::Ternary(cond, yes, no, _) => {
                let cv = cond.const_int_value(env)?;
                let yv = yes.const_int_value(env)?;
                let nv = no.const_int_value(env)?;
                Some(if cv != 0 { yv } else { nv })
            }
            Self::CondOmitted(a, b, _) => {
                let av = a.const_int_value(env)?;
                let bv = b.const_int_value(env)?;
                Some(if av != 0 { av } else { bv })
            }
            // C11 6.6p6: an integer cast of an integer constant is an integer
            // constant (W9M-4a: `(long)(1 + 2) * 0l` is 0, so the `(void *)`
            // cast of it is a null pointer constant). The value wraps into
            // the target width; pointer and floating targets stay unknown.
            Self::Cast(to, inner, _) if to.is_integer() => {
                let v = inner.const_int_value(env)?;
                if *to.strip_aligned() == C11Type::Bool {
                    return Some(i128::from(v != 0));
                }
                let (w, signed) = to.int_info(env)?;
                let width = w.bits();
                let raw = (v as u64) & (u64::MAX >> (64 - width.min(64)));
                Some(if signed {
                    i128::from(utiny_core::numerics::sign_extend(raw, width))
                } else {
                    i128::from(raw)
                })
            }
            Self::Var(name, _) => env
                .lookup_enum_const(name)
                .map(|(_, v)| v)
                .or_else(|| env.constexpr_vals.get(name).map(|(_, v)| *v)),
            _ => None,
        }
    }
}

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Constant folding with block-scope name resolution: a visible local
    /// variable that shadows a constant name is not folded.
    pub(super) fn const_int_value_scoped(&self, expr: &Expr) -> Option<i128> {
        if self.reads_shadowed_const_name(expr) {
            return None;
        }
        expr.const_int_value(self.env)
    }

    fn reads_shadowed_const_name(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Var(name, _) => {
                self.var_resolves_to_local(name)
                    && (self.env.lookup_enum_const(name).is_some()
                        || self.env.constexpr_vals.contains_key(name))
            }
            Expr::Unary(_, inner, _) | Expr::Cast(_, inner, _) => {
                self.reads_shadowed_const_name(inner)
            }
            Expr::Binary(_, l, r, _) | Expr::Comma(l, r, _) | Expr::CondOmitted(l, r, _) => {
                self.reads_shadowed_const_name(l) || self.reads_shadowed_const_name(r)
            }
            Expr::Ternary(c, y, n, _) => {
                self.reads_shadowed_const_name(c)
                    || self.reads_shadowed_const_name(y)
                    || self.reads_shadowed_const_name(n)
            }
            _ => false,
        }
    }
}

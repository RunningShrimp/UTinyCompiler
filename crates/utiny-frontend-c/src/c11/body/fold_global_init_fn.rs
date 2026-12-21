//! r15 card 21: fold constant integer expressions in the synthetic
//! `__utiny_globals_init` function. Large constant global tables (cstate's
//! intel_cstates_match[]) lowered every shift/arithmetic field through the
//! runtime binary path, whose operand-conversion temporaries each consumed a
//! local slot until the 1024-slot limit failed. Folding the leaf expression
//! to one `ConstInt` keeps the initializer equivalent without those temps.
//!
//! Only expressions whose C integer behavior is exactly representable are
//! folded: signed overflow, division by zero and out-of-range shifts return
//! `None` so the normal lowering still reports its diagnostics.

use super::{global_init_fn::GLOBALS_INIT_FN_NAME, *};

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn try_fold_global_init_const(
        &mut self,
        expr: &Expr,
        expected: &C11Type,
    ) -> Option<()> {
        if !self.function.starts_with(GLOBALS_INIT_FN_NAME) {
            return None;
        }
        if matches!(expected.strip_aligned(), C11Type::Enum(_)) {
            return None;
        }
        let (ew, _) = expected.int_info(self.env)?;
        let (val, ty) = self.fold_int_expr(expr)?;
        let converted = convert_int_value(val, &ty, expected, self.env)?;
        let bits = int_bits(converted, ew.bits());
        self.check_implicit_narrowing(expr, &ty, expected, None);
        let ir_ty = self.env.intern_ir(expected);
        self.emit(InstructionV2::ConstInt { ty: ir_ty, bits });
        Some(())
    }

    pub(super) fn fold_int_expr(&self, expr: &Expr) -> Option<(i128, C11Type)> {
        match expr {
            Expr::IntLit(ty, bits, _) => {
                let (w, signed) = int_shape(ty, self.env)?;
                Some((int_from_bits(*bits, w, signed), ty.clone()))
            }
            Expr::BoolLit(b, _) => Some((i128::from(*b), C11Type::Bool)),
            Expr::SizeofType(ty, _) => {
                let (sz, _) = self.env.size_and_align(ty)?;
                Some((i128::from(sz), C11Type::ULong))
            }
            Expr::AlignofType(ty, _) => {
                let (_, al) = self.env.size_and_align(ty)?;
                Some((i128::from(al), C11Type::ULong))
            }
            Expr::Var(name, _) => {
                let (ty, val) = self
                    .env
                    .enum_consts
                    .get(name)
                    .or_else(|| self.env.constexpr_vals.get(name))?;
                let (w, signed) = int_shape(ty, self.env)?;
                Some((int_from_bits(int_bits(*val, w), w, signed), ty.clone()))
            }
            Expr::Cast(to, inner, _) => {
                let (v, _) = self.fold_int_expr(inner)?;
                if matches!(to.strip_aligned(), C11Type::Bool) {
                    return Some((i128::from(v != 0), C11Type::Bool));
                }
                let (w, signed) = int_shape(to, self.env)?;
                Some((int_from_bits(int_bits(v, w), w, signed), to.clone()))
            }
            Expr::Unary(op, inner, _) => {
                let (v, ty) = self.fold_int_expr(inner)?;
                if matches!(op, UnaryOp::Not) {
                    return Some((i128::from(v == 0), C11Type::Int));
                }
                let promoted = ty.integer_promotion(self.env);
                let (w, signed) = int_shape(&promoted, self.env)?;
                let out = match op {
                    UnaryOp::Plus => int_from_bits(int_bits(v, w), w, signed),
                    UnaryOp::Neg if signed => {
                        let n = int_from_bits(int_bits(v, w), w, true).checked_neg()?;
                        check_signed_range(n, w)?;
                        n
                    }
                    UnaryOp::Neg => int_from_bits((0u64).wrapping_sub(int_bits(v, w)), w, false),
                    UnaryOp::BitNot => int_from_bits(!int_bits(v, w), w, signed),
                    _ => return None,
                };
                Some((out, promoted))
            }
            Expr::Binary(op, left, right, _) => self.fold_binary_expr(*op, left, right, self.env),
            _ => None,
        }
    }

    fn fold_binary_expr(
        &self,
        op: BinOp,
        left: &Expr,
        right: &Expr,
        env: &C11TypeEnv,
    ) -> Option<(i128, C11Type)> {
        let (lv, lt) = self.fold_int_expr(left)?;
        let (rv, rt) = self.fold_int_expr(right)?;
        if !lt.is_integer() || !rt.is_integer() {
            return None;
        }
        if matches!(op, BinOp::Shl | BinOp::Shr) {
            return fold_shift(op, lv, &lt, rv, env);
        }
        // Logical operators stay on the normal path; comparisons fold only
        // when both operands have the same signedness class so the
        // sign-compare warning path is unchanged.
        if matches!(op, BinOp::And | BinOp::Or) {
            return None;
        }
        let is_cmp = matches!(
            op,
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
        );
        if is_cmp {
            if let (Some((_, ls)), Some((_, rs))) = (lt.int_info(env), rt.int_info(env)) {
                if ls != rs {
                    return None;
                }
            }
        }
        let common = C11Type::usual_arith_conv(&lt, &rt, env);
        let (cw, csigned) = int_shape(&common, env)?;
        let lc = convert_int_value(lv, &lt, &common, env)?;
        let rc = convert_int_value(rv, &rt, &common, env)?;
        if is_cmp {
            let out = match op {
                BinOp::Eq => lc == rc,
                BinOp::Ne => lc != rc,
                BinOp::Lt => lc < rc,
                BinOp::Le => lc <= rc,
                BinOp::Gt => lc > rc,
                BinOp::Ge => lc >= rc,
                _ => unreachable!(),
            };
            return Some((i128::from(out), C11Type::Int));
        }
        let out = fold_arith(op, lc, rc, cw, csigned, env)?;
        Some((out, common))
    }
}

fn fold_shift(
    op: BinOp,
    lv: i128,
    lt: &C11Type,
    rv: i128,
    env: &C11TypeEnv,
) -> Option<(i128, C11Type)> {
    if rv < 0 {
        return None;
    }
    let promoted = lt.integer_promotion(env);
    let (w, signed) = int_shape(&promoted, env)?;
    if rv >= i128::from(w) {
        return None;
    }
    let shift = rv as u32;
    let out = if matches!(op, BinOp::Shl) {
        if signed {
            if lv < 0 {
                return None;
            }
            let wide = lv.checked_mul(1i128 << shift)?;
            check_signed_range(wide, w)?;
            wide
        } else {
            int_from_bits(int_bits(lv, w) << shift, w, false)
        }
    } else if signed {
        let v = int_from_bits(int_bits(lv, w), w, true);
        if v < 0 {
            return None;
        }
        v >> shift
    } else {
        int_from_bits(int_bits(lv, w) >> shift, w, false)
    };
    Some((out, promoted))
}

fn fold_arith(
    op: BinOp,
    lc: i128,
    rc: i128,
    width: u8,
    signed: bool,
    env: &C11TypeEnv,
) -> Option<i128> {
    if signed {
        let (min, max) = int_width_bounds(width, true);
        let v = match op {
            BinOp::Add => lc.checked_add(rc)?,
            BinOp::Sub => lc.checked_sub(rc)?,
            BinOp::Mul => lc.checked_mul(rc)?,
            BinOp::Div => {
                if rc == 0 {
                    return None;
                }
                lc.checked_div(rc)?
            }
            BinOp::Rem => {
                if rc == 0 {
                    return None;
                }
                lc.checked_rem(rc)?
            }
            BinOp::BitAnd => int_bits(lc, width) as i128 & int_bits(rc, width) as i128,
            BinOp::BitXor => int_bits(lc, width) as i128 ^ int_bits(rc, width) as i128,
            BinOp::BitOr => int_bits(lc, width) as i128 | int_bits(rc, width) as i128,
            _ => return None,
        };
        if matches!(op, BinOp::BitAnd | BinOp::BitXor | BinOp::BitOr) {
            return Some(int_from_bits(int_bits(v, width), width, true));
        }
        if v < min || v > max {
            return None;
        }
        return Some(v);
    }
    if width > 64 {
        return None;
    }
    let _ = env;
    let lu = int_bits(lc, width);
    let ru = int_bits(rc, width);
    let raw = match op {
        BinOp::Add => lu.wrapping_add(ru),
        BinOp::Sub => lu.wrapping_sub(ru),
        BinOp::Mul => lu.wrapping_mul(ru),
        BinOp::Div => {
            if ru == 0 {
                return None;
            }
            lu / ru
        }
        BinOp::Rem => {
            if ru == 0 {
                return None;
            }
            lu % ru
        }
        BinOp::BitAnd => lu & ru,
        BinOp::BitXor => lu ^ ru,
        BinOp::BitOr => lu | ru,
        _ => return None,
    };
    Some(int_from_bits(raw, width, false))
}

fn check_signed_range(v: i128, width: u8) -> Option<()> {
    let (min, max) = int_width_bounds(width, true);
    (v >= min && v <= max).then_some(())
}

fn int_shape(ty: &C11Type, env: &C11TypeEnv) -> Option<(u8, bool)> {
    let base = ty.strip_aligned();
    if matches!(base, C11Type::Bool) {
        return Some((1, false));
    }
    if matches!(
        base,
        C11Type::Int128 | C11Type::UInt128 | C11Type::BitInt { .. }
    ) {
        return None;
    }
    let (w, signed) = ty.int_info(env)?;
    Some((w.bits(), signed))
}

fn int_width_mask(width: u8) -> u64 {
    if width >= 64 {
        u64::MAX
    } else {
        (1u64 << width) - 1
    }
}

fn int_bits(v: i128, width: u8) -> u64 {
    (v as u64) & int_width_mask(width)
}

fn int_from_bits(raw: u64, width: u8, signed: bool) -> i128 {
    let raw = raw & int_width_mask(width);
    if signed {
        i128::from(utiny_core::numerics::sign_extend(raw, width))
    } else {
        i128::from(raw)
    }
}

fn convert_int_value(v: i128, from: &C11Type, to: &C11Type, env: &C11TypeEnv) -> Option<i128> {
    let (fw, fsigned) = int_shape(from, env)?;
    let (tw, tsigned) = int_shape(to, env)?;
    let normalized = int_from_bits(int_bits(v, fw), fw, fsigned);
    Some(int_from_bits(int_bits(normalized, tw), tw, tsigned))
}

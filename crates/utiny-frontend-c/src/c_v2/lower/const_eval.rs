//! Compile-time constant and extended-precision `f80` folding for C lowering.

use crate::c_v2::sema::ConstVal;
use crate::c_v2::types::{CTypeKind, TypeId as CTypeId};
use crate::c_v2::{BinaryOp, Designator, Expr, ExprKind, FloatSuffix, InitItem, UnaryOp};

use super::ModuleLowerer;

impl<'a> ModuleLowerer<'a> {
    pub(super) fn eval_f80_bits(&self, e: &Expr) -> Option<u128> {
        self.eval_f80_bits_depth(e, 0)
    }

    fn eval_f64_for_f80_depth(&self, e: &Expr, depth: usize) -> Option<f64> {
        if depth > 128 {
            return None;
        }
        match &e.kind {
            ExprKind::Paren(inner) => self.eval_f64_for_f80_depth(inner, depth + 1),
            ExprKind::Cast(tn, inner) => {
                let dst = self.checked.type_name_type(tn.type_name_id);
                let src = self.checked.expr_type(inner.expr_id);
                if matches!(self.checked.types.get(dst).kind, CTypeKind::Double) {
                    if matches!(self.checked.types.get(src).kind, CTypeKind::LongDouble) {
                        return self
                            .eval_f80_bits_depth(inner, depth + 1)
                            .map(crate::c_v2::f80_to_f64);
                    }
                    if matches!(self.checked.types.get(src).kind, CTypeKind::Float) {
                        return self.eval_f32_for_f80_depth(inner, depth + 1).map(f64::from);
                    }
                }
                self.eval_const_expr_depth(e, depth).map(|v| v.as_f64())
            }
            _ => self.eval_const_expr_depth(e, depth).map(|v| v.as_f64()),
        }
    }

    fn eval_f32_for_f80_depth(&self, e: &Expr, depth: usize) -> Option<f32> {
        if depth > 128 {
            return None;
        }
        match &e.kind {
            ExprKind::Paren(inner) => self.eval_f32_for_f80_depth(inner, depth + 1),
            ExprKind::Cast(tn, inner) => {
                let dst = self.checked.type_name_type(tn.type_name_id);
                let src = self.checked.expr_type(inner.expr_id);
                if matches!(self.checked.types.get(dst).kind, CTypeKind::Float)
                    && matches!(self.checked.types.get(src).kind, CTypeKind::LongDouble)
                {
                    return self
                        .eval_f80_bits_depth(inner, depth + 1)
                        .map(crate::c_v2::f80_to_f32);
                }
                self.eval_const_expr_depth(e, depth)
                    .map(|v| v.as_f64() as f32)
            }
            _ => self
                .eval_const_expr_depth(e, depth)
                .map(|v| v.as_f64() as f32),
        }
    }

    fn const_val_to_f80_bits(cv: ConstVal) -> u128 {
        match cv {
            ConstVal::UInt(u) => crate::c_v2::u128_to_f80_bits(u),
            ConstVal::Int(i) => crate::c_v2::i128_to_f80_bits(i),
            ConstVal::Float(f) => crate::c_v2::f64_to_f80_bits(f),
        }
    }

    fn eval_f80_bits_depth(&self, e: &Expr, depth: usize) -> Option<u128> {
        if depth > 128 {
            return None;
        }
        match &e.kind {
            ExprKind::Paren(inner) => self.eval_f80_bits_depth(inner, depth + 1),
            ExprKind::Float(f) => Some(if f.suffix == FloatSuffix::LongDouble {
                f.f80_bits
            } else if matches!(f.suffix, FloatSuffix::Float | FloatSuffix::Float32) {
                crate::c_v2::f64_to_f80_bits(f64::from(f.value as f32))
            } else {
                crate::c_v2::f64_to_f80_bits(f.value)
            }),
            ExprKind::Int(lit) => Some(if lit.unsigned {
                crate::c_v2::u128_to_f80_bits(lit.value)
            } else {
                crate::c_v2::i128_to_f80_bits(lit.value as i128)
            }),
            ExprKind::Unary(UnaryOp::Plus, inner) => {
                if self
                    .checked
                    .types
                    .is_float(self.checked.expr_type(inner.expr_id))
                {
                    self.eval_f80_bits_depth(inner, depth + 1)
                } else {
                    self.eval_const_expr_depth(e, depth)
                        .map(Self::const_val_to_f80_bits)
                }
            }
            ExprKind::Unary(UnaryOp::Minus, inner) => {
                if self
                    .checked
                    .types
                    .is_float(self.checked.expr_type(inner.expr_id))
                {
                    Some(self.eval_f80_bits_depth(inner, depth + 1)? ^ (1u128 << 79))
                } else {
                    self.eval_const_expr_depth(e, depth)
                        .map(Self::const_val_to_f80_bits)
                }
            }
            ExprKind::Cast(tn, inner) => {
                let dst = self.checked.type_name_type(tn.type_name_id);
                let src = self.checked.expr_type(inner.expr_id);
                match self.checked.types.get(dst).kind {
                    CTypeKind::LongDouble => match self.checked.types.get(src).kind {
                        CTypeKind::LongDouble => self.eval_f80_bits_depth(inner, depth + 1),
                        CTypeKind::Double => self
                            .eval_f64_for_f80_depth(inner, depth + 1)
                            .map(crate::c_v2::f64_to_f80_bits),
                        CTypeKind::Float => self
                            .eval_f32_for_f80_depth(inner, depth + 1)
                            .map(|f| crate::c_v2::f64_to_f80_bits(f64::from(f))),
                        _ => self
                            .eval_const_expr_depth(inner, depth + 1)
                            .map(Self::const_val_to_f80_bits),
                    },
                    CTypeKind::Double => self
                        .eval_f64_for_f80_depth(e, depth)
                        .map(crate::c_v2::f64_to_f80_bits),
                    CTypeKind::Float => self
                        .eval_f32_for_f80_depth(e, depth)
                        .map(|f| crate::c_v2::f64_to_f80_bits(f64::from(f))),
                    _ => self
                        .eval_const_expr_depth(e, depth)
                        .map(Self::const_val_to_f80_bits),
                }
            }
            ExprKind::Binary(
                op @ (BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div),
                l,
                r,
            ) if matches!(
                self.checked
                    .types
                    .get(self.checked.expr_type(e.expr_id))
                    .kind,
                CTypeKind::LongDouble
            ) || matches!(
                self.checked
                    .types
                    .get(self.checked.expr_type(l.expr_id))
                    .kind,
                CTypeKind::LongDouble
            ) || matches!(
                self.checked
                    .types
                    .get(self.checked.expr_type(r.expr_id))
                    .kind,
                CTypeKind::LongDouble
            ) =>
            {
                let lv = self.eval_f80_bits_depth(l, depth + 1)?;
                let rv = self.eval_f80_bits_depth(r, depth + 1)?;
                Some(match op {
                    BinaryOp::Add => crate::c_v2::f80_add(lv, rv),
                    BinaryOp::Sub => crate::c_v2::f80_sub(lv, rv),
                    BinaryOp::Mul => crate::c_v2::f80_mul(lv, rv),
                    BinaryOp::Div => crate::c_v2::f80_div(lv, rv),
                    _ => unreachable!(),
                })
            }
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                if self.eval_const_bool_depth(cond, depth + 1)? {
                    self.eval_f80_bits_depth(then_expr.as_deref().unwrap_or(cond), depth + 1)
                } else {
                    self.eval_f80_bits_depth(else_expr, depth + 1)
                }
            }
            ExprKind::Call(callee, args) => {
                let ExprKind::Ident(name) = &callee.kind else {
                    return None;
                };
                match name.as_str() {
                    "__builtin_infl" | "__builtin_huge_vall" => Some(0x7fff_8000_0000_0000_0000),
                    "__builtin_nanl" => {
                        let tag = crate::c_v2::sema::nan_tag_from_expr(args.first())?;
                        let payload = crate::c_v2::sema::parse_nan_payload_tag(&tag)?;
                        Some(
                            0x7fff_c000_0000_0000_0000
                                | (u128::from(payload) & ((1u128 << 62) - 1)),
                        )
                    }
                    "__builtin_fabsl" => self
                        .eval_f80_bits_depth(args.first()?, depth + 1)
                        .map(|b| b & !(1u128 << 79)),
                    "__builtin_expect" | "__builtin_expect_with_probability" => {
                        self.eval_f80_bits_depth(args.first()?, depth + 1)
                    }
                    _ => None,
                }
            }
            _ => self
                .eval_const_expr_depth(e, depth)
                .map(Self::const_val_to_f80_bits),
        }
    }

    pub(super) fn eval_const_expr(&self, e: &Expr) -> Option<ConstVal> {
        self.eval_const_expr_depth(e, 0)
    }

    pub(super) fn eval_const_bool(&self, e: &Expr) -> Option<bool> {
        self.eval_const_bool_depth(e, 0)
    }

    fn eval_const_bool_depth(&self, e: &Expr, depth: usize) -> Option<bool> {
        if depth > 128 {
            return None;
        }
        match &e.kind {
            ExprKind::Paren(inner) => self.eval_const_bool_depth(inner, depth + 1),
            ExprKind::Float(f) if self.uses_f80() && f.suffix == FloatSuffix::LongDouble => {
                Some((f.f80_bits & ((1u128 << 79) - 1)) != 0)
            }
            ExprKind::Unary(UnaryOp::LogNot, inner) => {
                self.eval_const_bool_depth(inner, depth + 1).map(|b| !b)
            }
            ExprKind::Binary(BinaryOp::LogAnd, l, r) => {
                match self.eval_const_bool_depth(l, depth + 1) {
                    Some(false) => Some(false),
                    Some(true) => self.eval_const_bool_depth(r, depth + 1),
                    None => None,
                }
            }
            ExprKind::Binary(BinaryOp::LogOr, l, r) => {
                match self.eval_const_bool_depth(l, depth + 1) {
                    Some(true) => Some(true),
                    Some(false) => self.eval_const_bool_depth(r, depth + 1),
                    None => None,
                }
            }
            _ => self.eval_const_expr_depth(e, depth).map(|v| v.is_nonzero()),
        }
    }

    fn wrap_const_int(bits: u32, signed: bool, raw: u128) -> ConstVal {
        let w = bits.clamp(1, 128);
        let mask = if w >= 128 {
            u128::MAX
        } else {
            (1_u128 << w) - 1
        };
        let trunc = raw & mask;
        if signed {
            if w < 128 && (trunc & (1_u128 << (w - 1))) != 0 {
                ConstVal::Int((trunc | !mask) as i128)
            } else {
                ConstVal::Int(trunc as i128)
            }
        } else {
            ConstVal::UInt(trunc)
        }
    }

    fn cast_const_val(&self, v: ConstVal, dst_c_ty: CTypeId) -> Option<ConstVal> {
        let kind = &self.checked.types.get(dst_c_ty).kind;
        match kind {
            CTypeKind::Bool => Some(ConstVal::Int(i128::from(v.is_nonzero()))),
            CTypeKind::Float => Some(ConstVal::Float(f64::from(v.as_f64() as f32))),
            CTypeKind::Double | CTypeKind::LongDouble => Some(ConstVal::Float(v.as_f64())),
            CTypeKind::Ptr(_) => {
                let ptr_bits = u32::from(self.config.target.pointer_width) * 8;
                let raw = match v {
                    ConstVal::Int(i) => i as u128,
                    ConstVal::UInt(u) => u,
                    ConstVal::Float(_) => return None,
                };
                Some(Self::wrap_const_int(ptr_bits, false, raw))
            }
            _ if self.checked.types.is_int(dst_c_ty) => {
                let bits = self.checked.types.int_bit_width(dst_c_ty);
                let signed = self.c_is_signed(dst_c_ty);
                let raw = match v {
                    ConstVal::Int(i) => i as u128,
                    ConstVal::UInt(u) => u,
                    ConstVal::Float(f) => {
                        if !f.is_finite() {
                            return None;
                        }
                        if signed {
                            (f as i128) as u128
                        } else {
                            f as u128
                        }
                    }
                };
                Some(Self::wrap_const_int(bits, signed, raw))
            }
            _ => None,
        }
    }

    fn promoted_const_int_info(&self, c_ty: CTypeId, v: ConstVal) -> (u32, bool) {
        if self.checked.types.is_int(c_ty) {
            let b = self.checked.types.int_bit_width(c_ty);
            if b < 32 {
                (32, true)
            } else {
                (b, self.c_is_signed(c_ty))
            }
        } else {
            match v {
                ConstVal::UInt(_) => (64, false),
                _ => (64, true),
            }
        }
    }

    fn f80_bits_to_const_val(&self, bits: u128, dst_c_ty: CTypeId) -> Option<ConstVal> {
        match &self.checked.types.get(dst_c_ty).kind {
            CTypeKind::Bool => Some(ConstVal::Int(i128::from(crate::c_v2::f80_is_nonzero(bits)))),
            CTypeKind::Float => Some(ConstVal::Float(f64::from(crate::c_v2::f80_to_f32(bits)))),
            CTypeKind::Double => Some(ConstVal::Float(crate::c_v2::f80_to_f64(bits))),
            _ if self.checked.types.is_int(dst_c_ty) => {
                let w = self.checked.types.int_bit_width(dst_c_ty).clamp(1, 128);
                let signed = self.c_is_signed(dst_c_ty);
                let raw = if signed {
                    let i = crate::c_v2::f80_to_i128(bits)?;
                    if w < 128 {
                        let min_i = -(1i128 << (w - 1));
                        let max_i = (1i128 << (w - 1)) - 1;
                        if i < min_i || i > max_i {
                            return None;
                        }
                    }
                    i as u128
                } else {
                    let u = crate::c_v2::f80_to_u128(bits)?;
                    if w < 128 && u > ((1u128 << w) - 1) {
                        return None;
                    }
                    u
                };
                Some(Self::wrap_const_int(w, signed, raw))
            }
            _ => None,
        }
    }

    pub(super) fn eval_global_const_for_type(
        &self,
        e: &Expr,
        dst_c_ty: CTypeId,
    ) -> Option<ConstVal> {
        if let Some(cv) = self.eval_const_expr(e) {
            return Some(cv);
        }
        if self.uses_f80()
            && matches!(
                self.checked
                    .types
                    .get(self.checked.expr_type(e.expr_id))
                    .kind,
                CTypeKind::LongDouble
            )
        {
            let bits = self.eval_f80_bits(e)?;
            return self.f80_bits_to_const_val(bits, dst_c_ty);
        }
        None
    }

    fn eval_const_expr_depth(&self, e: &Expr, depth: usize) -> Option<ConstVal> {
        if depth > 128 {
            return None;
        }
        if self.uses_f80()
            && matches!(
                self.checked
                    .types
                    .get(self.checked.expr_type(e.expr_id))
                    .kind,
                CTypeKind::LongDouble
            )
        {
            return None;
        }
        let next = depth + 1;
        match &e.kind {
            ExprKind::Paren(inner) => self.eval_const_expr_depth(inner, next),
            ExprKind::Int(lit) => Some(if lit.unsigned {
                ConstVal::UInt(lit.value)
            } else {
                ConstVal::Int(lit.value as i128)
            }),
            ExprKind::Char(ch) => Some(ConstVal::Int(i128::from(ch.value))),
            ExprKind::Bool(b) => Some(ConstVal::Int(i128::from(*b))),
            ExprKind::Nullptr => Some(ConstVal::UInt(0)),
            ExprKind::Float(f) => {
                if self.uses_f80() && f.suffix == FloatSuffix::LongDouble {
                    None
                } else {
                    Some(ConstVal::Float(f.value))
                }
            }
            ExprKind::SizeofType(tn) => {
                let ty = self.checked.type_name_type(tn.type_name_id);
                let sz = if self.config.standard.is_gnu()
                    && matches!(
                        self.checked.types.get(ty).kind,
                        CTypeKind::Void | CTypeKind::Func { .. }
                    ) {
                    1
                } else {
                    self.checked.types.sizeof(ty)?
                };
                Some(ConstVal::UInt(u128::from(sz)))
            }
            ExprKind::SizeofExpr(inner) => {
                let ty = self.checked.expr_type(inner.expr_id);
                let sz = if self.config.standard.is_gnu()
                    && matches!(
                        self.checked.types.get(ty).kind,
                        CTypeKind::Void | CTypeKind::Func { .. }
                    ) {
                    1
                } else {
                    self.checked.types.sizeof(ty)?
                };
                Some(ConstVal::UInt(u128::from(sz)))
            }
            ExprKind::AlignofType(tn) => {
                let ty = self.checked.type_name_type(tn.type_name_id);
                let al = self.checked.types.alignof(ty)?;
                Some(ConstVal::UInt(u128::from(al)))
            }
            ExprKind::AlignofExpr(inner) => {
                let ty = self.checked.expr_type(inner.expr_id);
                let al = self.checked.types.alignof(ty)?;
                Some(ConstVal::UInt(u128::from(al)))
            }
            ExprKind::Unary(UnaryOp::Plus, inner) => {
                let v = self.eval_const_expr_depth(inner, next)?;
                if matches!(v, ConstVal::Float(_)) {
                    return Some(v);
                }
                let (bits, signed) =
                    self.promoted_const_int_info(self.checked.expr_type(inner.expr_id), v);
                Some(Self::wrap_const_int(bits, signed, v.as_u128()?))
            }
            ExprKind::Unary(UnaryOp::Minus, inner) => {
                match self.eval_const_expr_depth(inner, next)? {
                    ConstVal::Float(f) => Some(ConstVal::Float(-f)),
                    v => {
                        let (bits, signed) =
                            self.promoted_const_int_info(self.checked.expr_type(inner.expr_id), v);
                        Some(Self::wrap_const_int(
                            bits,
                            signed,
                            v.as_u128()?.wrapping_neg(),
                        ))
                    }
                }
            }
            ExprKind::Unary(UnaryOp::BitNot, inner) => {
                let v = self.eval_const_expr_depth(inner, next)?;
                let (bits, signed) =
                    self.promoted_const_int_info(self.checked.expr_type(inner.expr_id), v);
                Some(Self::wrap_const_int(bits, signed, !v.as_u128()?))
            }
            ExprKind::Unary(UnaryOp::LogNot, inner) => self
                .eval_const_bool_depth(inner, next)
                .map(|b| ConstVal::Int(i128::from(!b))),
            ExprKind::Cast(tn, inner) => {
                let dst_c_ty = self.checked.type_name_type(tn.type_name_id);
                if self.uses_f80()
                    && !matches!(self.checked.types.get(dst_c_ty).kind, CTypeKind::LongDouble)
                    && matches!(
                        self.checked
                            .types
                            .get(self.checked.expr_type(inner.expr_id))
                            .kind,
                        CTypeKind::LongDouble
                    )
                {
                    let bits = self.eval_f80_bits_depth(inner, next)?;
                    return self.f80_bits_to_const_val(bits, dst_c_ty);
                }
                let v = self.eval_const_expr_depth(inner, next)?;
                self.cast_const_val(v, dst_c_ty)
            }
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                if self.eval_const_bool_depth(cond, next)? {
                    self.eval_const_expr_depth(then_expr.as_deref().unwrap_or(cond), next)
                } else {
                    self.eval_const_expr_depth(else_expr, next)
                }
            }
            ExprKind::Binary(BinaryOp::LogAnd | BinaryOp::LogOr, _, _) => self
                .eval_const_bool_depth(e, depth)
                .map(|b| ConstVal::Int(i128::from(b))),
            ExprKind::Binary(op, l, r) => {
                let lv = self.eval_const_expr_depth(l, next)?;
                let rv = self.eval_const_expr_depth(r, next)?;
                if matches!(op, BinaryOp::Add | BinaryOp::Sub) {
                    let l_kind = self
                        .checked
                        .types
                        .get(self.checked.expr_type(l.expr_id))
                        .kind
                        .clone();
                    let r_kind = self
                        .checked
                        .types
                        .get(self.checked.expr_type(r.expr_id))
                        .kind
                        .clone();
                    let ptr_bits = u32::from(self.config.target.pointer_width) * 8;
                    match (op, l_kind, r_kind) {
                        (BinaryOp::Add, CTypeKind::Ptr(elem), rk)
                            if !matches!(rk, CTypeKind::Ptr(_)) =>
                        {
                            let stride = u128::from(self.global_elem_stride(elem));
                            let delta = rv.as_u128()?.wrapping_mul(stride);
                            return Some(Self::wrap_const_int(
                                ptr_bits,
                                false,
                                lv.as_u128()?.wrapping_add(delta),
                            ));
                        }
                        (BinaryOp::Add, lk, CTypeKind::Ptr(elem))
                            if !matches!(lk, CTypeKind::Ptr(_)) =>
                        {
                            let stride = u128::from(self.global_elem_stride(elem));
                            let delta = lv.as_u128()?.wrapping_mul(stride);
                            return Some(Self::wrap_const_int(
                                ptr_bits,
                                false,
                                rv.as_u128()?.wrapping_add(delta),
                            ));
                        }
                        (BinaryOp::Sub, CTypeKind::Ptr(elem), rk)
                            if !matches!(rk, CTypeKind::Ptr(_)) =>
                        {
                            let stride = u128::from(self.global_elem_stride(elem));
                            let delta = rv.as_u128()?.wrapping_mul(stride);
                            return Some(Self::wrap_const_int(
                                ptr_bits,
                                false,
                                lv.as_u128()?.wrapping_sub(delta),
                            ));
                        }
                        (BinaryOp::Sub, CTypeKind::Ptr(elem), CTypeKind::Ptr(_)) => {
                            let stride = i128::from(self.global_elem_stride(elem));
                            if stride == 0 {
                                return None;
                            }
                            let diff = Self::wrap_const_int(
                                ptr_bits,
                                true,
                                lv.as_u128()?.wrapping_sub(rv.as_u128()?),
                            )
                            .as_i128()?;
                            return Some(Self::wrap_const_int(
                                ptr_bits,
                                true,
                                (diff / stride) as u128,
                            ));
                        }
                        _ => {}
                    }
                }
                if matches!(lv, ConstVal::Float(_)) || matches!(rv, ConstVal::Float(_)) {
                    let lf = lv.as_f64();
                    let rf = rv.as_f64();
                    return match op {
                        BinaryOp::Add => Some(ConstVal::Float(lf + rf)),
                        BinaryOp::Sub => Some(ConstVal::Float(lf - rf)),
                        BinaryOp::Mul => Some(ConstVal::Float(lf * rf)),
                        BinaryOp::Div => (rf != 0.0).then_some(ConstVal::Float(lf / rf)),
                        BinaryOp::Eq => Some(ConstVal::Int(i128::from(lf == rf))),
                        BinaryOp::Ne => Some(ConstVal::Int(i128::from(lf != rf))),
                        BinaryOp::Lt => Some(ConstVal::Int(i128::from(lf < rf))),
                        BinaryOp::Le => Some(ConstVal::Int(i128::from(lf <= rf))),
                        BinaryOp::Gt => Some(ConstVal::Int(i128::from(lf > rf))),
                        BinaryOp::Ge => Some(ConstVal::Int(i128::from(lf >= rf))),
                        _ => None,
                    };
                }
                let (lb, ls) = self.promoted_const_int_info(self.checked.expr_type(l.expr_id), lv);
                let (rb, rs) = self.promoted_const_int_info(self.checked.expr_type(r.expr_id), rv);
                if matches!(op, BinaryOp::Shl | BinaryOp::Shr) {
                    let sh = rv.as_i128()?;
                    if sh < 0 || sh >= i128::from(lb) {
                        return None;
                    }
                    let lw = Self::wrap_const_int(lb, ls, lv.as_u128()?);
                    let raw = if matches!(op, BinaryOp::Shl) {
                        lw.as_u128()?.wrapping_shl(sh as u32)
                    } else if ls {
                        lw.as_i128()?.wrapping_shr(sh as u32) as u128
                    } else {
                        lw.as_u128()?.wrapping_shr(sh as u32)
                    };
                    return Some(Self::wrap_const_int(lb, ls, raw));
                }
                let common_bits = lb.max(rb);
                let common_signed = if lb == rb {
                    ls && rs
                } else if lb > rb {
                    ls
                } else {
                    rs
                };
                let ln = Self::wrap_const_int(common_bits, common_signed, lv.as_u128()?);
                let rn = Self::wrap_const_int(common_bits, common_signed, rv.as_u128()?);
                let (lu, ru) = (ln.as_u128()?, rn.as_u128()?);
                let (li, ri) = (ln.as_i128()?, rn.as_i128()?);
                match op {
                    BinaryOp::Add => Some(Self::wrap_const_int(
                        common_bits,
                        common_signed,
                        lu.wrapping_add(ru),
                    )),
                    BinaryOp::Sub => Some(Self::wrap_const_int(
                        common_bits,
                        common_signed,
                        lu.wrapping_sub(ru),
                    )),
                    BinaryOp::Mul => Some(Self::wrap_const_int(
                        common_bits,
                        common_signed,
                        lu.wrapping_mul(ru),
                    )),
                    BinaryOp::Div => {
                        if ru == 0 {
                            return None;
                        }
                        let raw = if common_signed {
                            li.checked_div(ri)? as u128
                        } else {
                            lu / ru
                        };
                        Some(Self::wrap_const_int(common_bits, common_signed, raw))
                    }
                    BinaryOp::Rem => {
                        if ru == 0 {
                            return None;
                        }
                        let raw = if common_signed {
                            li.checked_rem(ri)? as u128
                        } else {
                            lu % ru
                        };
                        Some(Self::wrap_const_int(common_bits, common_signed, raw))
                    }
                    BinaryOp::BitAnd => {
                        Some(Self::wrap_const_int(common_bits, common_signed, lu & ru))
                    }
                    BinaryOp::BitOr => {
                        Some(Self::wrap_const_int(common_bits, common_signed, lu | ru))
                    }
                    BinaryOp::BitXor => {
                        Some(Self::wrap_const_int(common_bits, common_signed, lu ^ ru))
                    }
                    BinaryOp::Eq => Some(ConstVal::Int(i128::from(lu == ru))),
                    BinaryOp::Ne => Some(ConstVal::Int(i128::from(lu != ru))),
                    BinaryOp::Lt => Some(ConstVal::Int(i128::from(if common_signed {
                        li < ri
                    } else {
                        lu < ru
                    }))),
                    BinaryOp::Le => Some(ConstVal::Int(i128::from(if common_signed {
                        li <= ri
                    } else {
                        lu <= ru
                    }))),
                    BinaryOp::Gt => Some(ConstVal::Int(i128::from(if common_signed {
                        li > ri
                    } else {
                        lu > ru
                    }))),
                    BinaryOp::Ge => Some(ConstVal::Int(i128::from(if common_signed {
                        li >= ri
                    } else {
                        lu >= ru
                    }))),
                    BinaryOp::Shl | BinaryOp::Shr | BinaryOp::LogAnd | BinaryOp::LogOr => None,
                }
            }
            ExprKind::Ident(_) => {
                if let Some(&v) = self.checked.const_values.get(&(e.expr_id as u32)) {
                    return Some(v);
                }
                let sid = self.checked.expr_symbol(e.expr_id)?;
                let sym = self.checked.symbols.get(sid.0 as usize)?;
                sym.const_val.map(ConstVal::Int)
            }
            ExprKind::Call(callee, args) => {
                let ExprKind::Ident(name) = &callee.kind else {
                    return self.checked.const_values.get(&(e.expr_id as u32)).copied();
                };
                match name.as_str() {
                    "__builtin_inf"
                    | "__builtin_huge_val"
                    | "__builtin_inff"
                    | "__builtin_huge_valf"
                    | "__builtin_infl"
                    | "__builtin_huge_vall" => Some(ConstVal::Float(f64::INFINITY)),
                    "__builtin_nan" | "__builtin_nanl" => {
                        let tag = crate::c_v2::sema::nan_tag_from_expr(args.first())?;
                        let payload =
                            crate::c_v2::sema::parse_nan_payload_tag(&tag)? & ((1u64 << 51) - 1);
                        Some(ConstVal::Float(f64::from_bits(
                            0x7ff8_0000_0000_0000 | payload,
                        )))
                    }
                    "__builtin_nanf" => {
                        let tag = crate::c_v2::sema::nan_tag_from_expr(args.first())?;
                        let payload = (crate::c_v2::sema::parse_nan_payload_tag(&tag)? as u32)
                            & ((1u32 << 22) - 1);
                        Some(ConstVal::Float(f64::from(f32::from_bits(
                            0x7fc0_0000 | payload,
                        ))))
                    }
                    "__builtin_fabs" | "__builtin_fabsl" => {
                        let f = self.eval_const_expr_depth(args.first()?, next)?.as_f64();
                        Some(ConstVal::Float(f64::from_bits(
                            f.to_bits() & 0x7fff_ffff_ffff_ffff,
                        )))
                    }
                    "__builtin_fabsf" => {
                        let f = self.eval_const_expr_depth(args.first()?, next)?.as_f64() as f32;
                        Some(ConstVal::Float(f64::from(f32::from_bits(
                            f.to_bits() & 0x7fff_ffff,
                        ))))
                    }
                    "__builtin_expect" | "__builtin_expect_with_probability" => {
                        self.eval_const_expr_depth(args.first()?, next)
                    }
                    _ => self.checked.const_values.get(&(e.expr_id as u32)).copied(),
                }
            }
            _ => self.checked.const_values.get(&(e.expr_id as u32)).copied(),
        }
    }

    pub(super) fn eval_array_designator_range(
        &self,
        item: &InitItem,
        cursor: usize,
        limit: usize,
    ) -> (usize, usize) {
        match item.designators.first() {
            Some(Designator::Index(e, _)) => {
                let i = self
                    .eval_const_expr(e)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(cursor as u64) as usize;
                (i, i)
            }
            Some(Designator::IndexRange(lo, hi, _)) => {
                let l = self
                    .eval_const_expr(lo)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as usize;
                let h = self
                    .eval_const_expr(hi)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(l as u64) as usize;
                (l, h.min(limit.saturating_sub(1)))
            }
            _ => (cursor, cursor),
        }
    }
}

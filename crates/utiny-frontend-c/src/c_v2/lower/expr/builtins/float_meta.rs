//! Floating-point predicate/constant, bit-manipulation, and type/metadata builtin lowering.

use crate::c_v2::Expr;
use crate::c_v2::lower::{FuncLower, RValue};
use crate::c_v2::span::CSpan;
use crate::c_v2::types::{CTypeArena, TypeId as CTypeId};
use utiny_ir::ssa::{
    BinOp, FCmpPred, FpCastOp, GepIndex, ICmpPred, Inst, SsaTypeTable, TypeId as SsaTypeId, ValueId,
};

impl<'a, 'b> FuncLower<'a, 'b> {
    pub(super) fn try_lower_float_meta_builtin(
        &mut self,
        name: &str,
        args: &[Expr],
        _res_c_ty: CTypeId,
        span: &CSpan,
    ) -> Option<RValue> {
        match name {
            "__builtin_expect_with_probability" if !args.is_empty() => {
                let v = self.lower_expr_rvalue(&args[0]);
                if let Some(exp) = args.get(1) {
                    let _ = self.lower_expr_rvalue(exp);
                }
                if let Some(prob) = args.get(2) {
                    let _ = self.lower_expr_rvalue(prob);
                }
                Some(v)
            }
            "__builtin_assume_aligned" if !args.is_empty() => {
                let rv = self.lower_expr_rvalue(&args[0]);
                let ptr = self.ensure_ptr(rv, &args[0].span);
                if let Some(align) = args.get(1) {
                    let _ = self.lower_expr_rvalue(align);
                }
                if let Some(off) = args.get(2) {
                    let _ = self.lower_expr_rvalue(off);
                }
                Some(RValue {
                    val: ptr,
                    c_ty: CTypeArena::VOID_PTR,
                    ssa_ty: SsaTypeTable::PTR,
                })
            }
            "__builtin_launder" if !args.is_empty() => {
                let rv = self.lower_expr_rvalue(&args[0]);
                let ptr = self.ensure_ptr(rv, &args[0].span);
                Some(RValue {
                    val: ptr,
                    c_ty: rv.c_ty,
                    ssa_ty: SsaTypeTable::PTR,
                })
            }
            "__builtin_classify_type" if !args.is_empty() => {
                let raw_ty = self.ml.checked.expr_type(args[0].expr_id);
                let cls = crate::c_v2::sema::classify_c_type(&self.ml.checked.types, raw_ty);
                let v = self.emit_const_int(SsaTypeTable::I32, cls as u128, Some(span));
                Some(RValue {
                    val: v,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                })
            }
            "__builtin_huge_val" | "__builtin_inf" => {
                let val = self.emit(
                    SsaTypeTable::F64,
                    Inst::ConstFloat {
                        ty: SsaTypeTable::F64,
                        bits: u128::from(f64::INFINITY.to_bits()),
                    },
                    Some(span),
                );
                Some(RValue {
                    val,
                    c_ty: CTypeArena::DOUBLE,
                    ssa_ty: SsaTypeTable::F64,
                })
            }
            "__builtin_huge_valf" | "__builtin_inff" => {
                let val = self.emit(
                    SsaTypeTable::F32,
                    Inst::ConstFloat {
                        ty: SsaTypeTable::F32,
                        bits: u128::from(f32::INFINITY.to_bits()),
                    },
                    Some(span),
                );
                Some(RValue {
                    val,
                    c_ty: CTypeArena::FLOAT,
                    ssa_ty: SsaTypeTable::F32,
                })
            }
            "__builtin_huge_vall" | "__builtin_infl" => {
                let ssa_ty = self.ml.lower_value_type(CTypeArena::LONG_DOUBLE);
                let bits = if self.ml.type_cache.float_bits(ssa_ty) == Some(80) {
                    0x7fff_8000_0000_0000_0000u128
                } else {
                    u128::from(f64::INFINITY.to_bits())
                };
                let val = self.emit(ssa_ty, Inst::ConstFloat { ty: ssa_ty, bits }, Some(span));
                Some(RValue {
                    val,
                    c_ty: CTypeArena::LONG_DOUBLE,
                    ssa_ty,
                })
            }
            "__builtin_nan" | "__builtin_nanf" | "__builtin_nanl" => {
                let (c_ty, lib_name) = match name {
                    "__builtin_nanf" => (CTypeArena::FLOAT, "nanf"),
                    "__builtin_nanl" => (CTypeArena::LONG_DOUBLE, "nanl"),
                    _ => (CTypeArena::DOUBLE, "nan"),
                };
                let ssa_ty = self.ml.lower_value_type(c_ty);
                if let Some(tag) = crate::c_v2::sema::nan_tag_from_expr(args.first())
                    && let Some(payload) = crate::c_v2::sema::parse_nan_payload_tag(&tag)
                {
                    let bits = match self.ml.type_cache.float_bits(ssa_ty) {
                        Some(32) => {
                            u128::from(0x7fc0_0000u32 | ((payload as u32) & ((1u32 << 22) - 1)))
                        }
                        Some(80) => {
                            0x7fff_c000_0000_0000_0000u128
                                | (u128::from(payload) & ((1u128 << 62) - 1))
                        }
                        _ => u128::from(0x7ff8_0000_0000_0000u64 | (payload & ((1u64 << 51) - 1))),
                    };
                    let val = self.emit(ssa_ty, Inst::ConstFloat { ty: ssa_ty, bits }, Some(span));
                    return Some(RValue { val, c_ty, ssa_ty });
                }
                let tag_ptr = if let Some(a) = args.first() {
                    let rv = self.lower_expr_rvalue(a);
                    self.ensure_ptr(rv, &a.span)
                } else {
                    let gid = self
                        .ml
                        .intern_string_literal(&[], crate::c_v2::StringPrefix::None);
                    self.emit(
                        SsaTypeTable::PTR,
                        Inst::ConstAddr {
                            sym: utiny_ir::ssa::SymbolRef::Global(gid),
                        },
                        Some(span),
                    )
                };
                let fid =
                    self.ml
                        .get_or_declare_func(lib_name, vec![SsaTypeTable::PTR], ssa_ty, false);
                let val = self.emit(
                    ssa_ty,
                    Inst::Call {
                        callee: fid,
                        args: vec![tag_ptr],
                    },
                    Some(span),
                );
                Some(RValue { val, c_ty, ssa_ty })
            }
            "__builtin_fabs" | "__builtin_fabsf" | "__builtin_fabsl" if !args.is_empty() => {
                let c_ty = match name {
                    "__builtin_fabsf" => CTypeArena::FLOAT,
                    "__builtin_fabsl" => CTypeArena::LONG_DOUBLE,
                    _ => CTypeArena::DOUBLE,
                };
                let ssa_ty = self.ml.lower_value_type(c_ty);
                let v_rv = self.lower_expr_rvalue(&args[0]);
                let v = self.cast_to_ssa(v_rv, c_ty, ssa_ty, Some(&args[0].span));
                let val = if self.ml.type_cache.float_bits(ssa_ty) == Some(80) {
                    let slot = self.emit_entry_alloca(ssa_ty, 16);
                    self.emit(
                        SsaTypeTable::VOID,
                        Inst::Store {
                            ptr: slot,
                            val: v,
                            align: 16,
                            volatile: false,
                            atomic: None,
                        },
                        Some(span),
                    );
                    let off8 = self.emit_const_int(SsaTypeTable::I64, 8, Some(span));
                    let se_ptr = self.emit(
                        SsaTypeTable::PTR,
                        Inst::Gep {
                            base: slot,
                            base_ty: SsaTypeTable::I8,
                            indices: vec![GepIndex::Elem(off8)],
                        },
                        Some(span),
                    );
                    let se = self.emit(
                        SsaTypeTable::I16,
                        Inst::Load {
                            ptr: se_ptr,
                            ty: SsaTypeTable::I16,
                            align: 8,
                            volatile: false,
                            atomic: None,
                        },
                        Some(span),
                    );
                    let mask = self.emit_const_int(SsaTypeTable::I16, 0x7fff, Some(span));
                    let cleared = self.emit(
                        SsaTypeTable::I16,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: se,
                            rhs: mask,
                        },
                        Some(span),
                    );
                    self.emit(
                        SsaTypeTable::VOID,
                        Inst::Store {
                            ptr: se_ptr,
                            val: cleared,
                            align: 8,
                            volatile: false,
                            atomic: None,
                        },
                        Some(span),
                    );
                    self.emit(
                        ssa_ty,
                        Inst::Load {
                            ptr: slot,
                            ty: ssa_ty,
                            align: 16,
                            volatile: false,
                            atomic: None,
                        },
                        Some(span),
                    )
                } else {
                    let (int_ty, abs_mask) = if ssa_ty == SsaTypeTable::F32 {
                        (SsaTypeTable::I32, 0x7fff_ffffu128)
                    } else {
                        (SsaTypeTable::I64, 0x7fff_ffff_ffff_ffffu128)
                    };
                    let bits = self.emit(int_ty, Inst::BitCast { val: v, to: int_ty }, Some(span));
                    let mask_v = self.emit_const_int(int_ty, abs_mask, Some(span));
                    let cleared = self.emit(
                        int_ty,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: bits,
                            rhs: mask_v,
                        },
                        Some(span),
                    );
                    self.emit(
                        ssa_ty,
                        Inst::BitCast {
                            val: cleared,
                            to: ssa_ty,
                        },
                        Some(span),
                    )
                };
                Some(RValue { val, c_ty, ssa_ty })
            }
            "__builtin_isnan" if !args.is_empty() => {
                let v = self.lower_expr_rvalue(&args[0]);
                let cmp = self.emit(
                    SsaTypeTable::I1,
                    Inst::FCmp {
                        pred: FCmpPred::Uno,
                        lhs: v.val,
                        rhs: v.val,
                    },
                    Some(span),
                );
                let out = self.emit(
                    SsaTypeTable::I32,
                    Inst::ZExt {
                        val: cmp,
                        to: SsaTypeTable::I32,
                    },
                    Some(span),
                );
                Some(RValue {
                    val: out,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                })
            }
            "__builtin_isinf"
            | "__builtin_isinf_sign"
            | "__builtin_isfinite"
            | "__builtin_signbit"
                if !args.is_empty() =>
            {
                let v = self.lower_expr_rvalue(&args[0]);
                if self.ml.type_cache.float_bits(v.ssa_ty) == Some(80) {
                    let slot = self.emit_entry_alloca(v.ssa_ty, 16);
                    self.emit(
                        SsaTypeTable::VOID,
                        Inst::Store {
                            ptr: slot,
                            val: v.val,
                            align: 16,
                            volatile: false,
                            atomic: None,
                        },
                        Some(span),
                    );
                    let off8 = self.emit_const_int(SsaTypeTable::I64, 8, Some(span));
                    let se_ptr = self.emit(
                        SsaTypeTable::PTR,
                        Inst::Gep {
                            base: slot,
                            base_ty: SsaTypeTable::I8,
                            indices: vec![GepIndex::Elem(off8)],
                        },
                        Some(span),
                    );
                    let se = self.emit(
                        SsaTypeTable::I16,
                        Inst::Load {
                            ptr: se_ptr,
                            ty: SsaTypeTable::I16,
                            align: 8,
                            volatile: false,
                            atomic: None,
                        },
                        Some(span),
                    );
                    let out = if name == "__builtin_signbit" {
                        let sh15 = self.emit_const_int(SsaTypeTable::I16, 15, Some(span));
                        let sb = self.emit(
                            SsaTypeTable::I16,
                            Inst::BinOp {
                                op: BinOp::LShr,
                                lhs: se,
                                rhs: sh15,
                            },
                            Some(span),
                        );
                        self.cast_int(sb, SsaTypeTable::I16, SsaTypeTable::I32, false, Some(span))
                    } else {
                        let exp_mask = self.emit_const_int(SsaTypeTable::I16, 0x7fff, Some(span));
                        let exp = self.emit(
                            SsaTypeTable::I16,
                            Inst::BinOp {
                                op: BinOp::And,
                                lhs: se,
                                rhs: exp_mask,
                            },
                            Some(span),
                        );
                        if name == "__builtin_isfinite" {
                            let fin = self.emit(
                                SsaTypeTable::I1,
                                Inst::ICmp {
                                    pred: ICmpPred::Ult,
                                    lhs: exp,
                                    rhs: exp_mask,
                                },
                                Some(span),
                            );
                            self.emit(
                                SsaTypeTable::I32,
                                Inst::ZExt {
                                    val: fin,
                                    to: SsaTypeTable::I32,
                                },
                                Some(span),
                            )
                        } else {
                            let exp_eq = self.emit(
                                SsaTypeTable::I1,
                                Inst::ICmp {
                                    pred: ICmpPred::Eq,
                                    lhs: exp,
                                    rhs: exp_mask,
                                },
                                Some(span),
                            );
                            let m = self.emit(
                                SsaTypeTable::I64,
                                Inst::Load {
                                    ptr: slot,
                                    ty: SsaTypeTable::I64,
                                    align: 16,
                                    volatile: false,
                                    atomic: None,
                                },
                                Some(span),
                            );
                            let frac_mask = self.emit_const_int(
                                SsaTypeTable::I64,
                                0x7fff_ffff_ffff_ffff,
                                Some(span),
                            );
                            let frac = self.emit(
                                SsaTypeTable::I64,
                                Inst::BinOp {
                                    op: BinOp::And,
                                    lhs: m,
                                    rhs: frac_mask,
                                },
                                Some(span),
                            );
                            let zero64 = self.emit_const_int(SsaTypeTable::I64, 0, Some(span));
                            let frac_z = self.emit(
                                SsaTypeTable::I1,
                                Inst::ICmp {
                                    pred: ICmpPred::Eq,
                                    lhs: frac,
                                    rhs: zero64,
                                },
                                Some(span),
                            );
                            let is_inf = self.emit(
                                SsaTypeTable::I1,
                                Inst::BinOp {
                                    op: BinOp::And,
                                    lhs: exp_eq,
                                    rhs: frac_z,
                                },
                                Some(span),
                            );
                            if name == "__builtin_isinf" {
                                self.emit(
                                    SsaTypeTable::I32,
                                    Inst::ZExt {
                                        val: is_inf,
                                        to: SsaTypeTable::I32,
                                    },
                                    Some(span),
                                )
                            } else {
                                let sbit =
                                    self.emit_const_int(SsaTypeTable::I16, 0x8000, Some(span));
                                let masked_s = self.emit(
                                    SsaTypeTable::I16,
                                    Inst::BinOp {
                                        op: BinOp::And,
                                        lhs: se,
                                        rhs: sbit,
                                    },
                                    Some(span),
                                );
                                let z16 = self.emit_const_int(SsaTypeTable::I16, 0, Some(span));
                                let is_neg = self.emit(
                                    SsaTypeTable::I1,
                                    Inst::ICmp {
                                        pred: ICmpPred::Ne,
                                        lhs: masked_s,
                                        rhs: z16,
                                    },
                                    Some(span),
                                );
                                let neg1 = self.emit_const_int(
                                    SsaTypeTable::I32,
                                    (-1i32) as u128,
                                    Some(span),
                                );
                                let pos1 = self.emit_const_int(SsaTypeTable::I32, 1, Some(span));
                                let zero32 = self.emit_const_int(SsaTypeTable::I32, 0, Some(span));
                                let signed_inf = self.emit(
                                    SsaTypeTable::I32,
                                    Inst::Select {
                                        cond: is_neg,
                                        then_val: neg1,
                                        else_val: pos1,
                                    },
                                    Some(span),
                                );
                                self.emit(
                                    SsaTypeTable::I32,
                                    Inst::Select {
                                        cond: is_inf,
                                        then_val: signed_inf,
                                        else_val: zero32,
                                    },
                                    Some(span),
                                )
                            }
                        }
                    };
                    return Some(RValue {
                        val: out,
                        c_ty: CTypeArena::INT,
                        ssa_ty: SsaTypeTable::I32,
                    });
                }
                let (fp_val, int_ty, abs_mask, exp_mask, sign_shift) =
                    if v.ssa_ty == SsaTypeTable::F32 {
                        (
                            v.val,
                            SsaTypeTable::I32,
                            0x7fff_ffffu128,
                            0x7f80_0000u128,
                            31u128,
                        )
                    } else if v.ssa_ty == SsaTypeTable::F64 {
                        (
                            v.val,
                            SsaTypeTable::I64,
                            0x7fff_ffff_ffff_ffffu128,
                            0x7ff0_0000_0000_0000u128,
                            63u128,
                        )
                    } else {
                        let f64_v = self.emit(
                            SsaTypeTable::F64,
                            Inst::FpCast {
                                op: FpCastOp::FpTrunc,
                                val: v.val,
                                to: SsaTypeTable::F64,
                            },
                            Some(span),
                        );
                        (
                            f64_v,
                            SsaTypeTable::I64,
                            0x7fff_ffff_ffff_ffffu128,
                            0x7ff0_0000_0000_0000u128,
                            63u128,
                        )
                    };
                let bits = self.emit(
                    int_ty,
                    Inst::BitCast {
                        val: fp_val,
                        to: int_ty,
                    },
                    Some(span),
                );
                let out = if name == "__builtin_signbit" {
                    let sh = self.emit_const_int(int_ty, sign_shift, Some(span));
                    let s = self.emit(
                        int_ty,
                        Inst::BinOp {
                            op: BinOp::LShr,
                            lhs: bits,
                            rhs: sh,
                        },
                        Some(span),
                    );
                    self.cast_int(s, int_ty, SsaTypeTable::I32, false, Some(span))
                } else {
                    let mask_v = self.emit_const_int(int_ty, abs_mask, Some(span));
                    let abs_v = self.emit(
                        int_ty,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: bits,
                            rhs: mask_v,
                        },
                        Some(span),
                    );
                    let exp_v = self.emit_const_int(int_ty, exp_mask, Some(span));
                    if name == "__builtin_isfinite" {
                        let fin = self.emit(
                            SsaTypeTable::I1,
                            Inst::ICmp {
                                pred: ICmpPred::Ult,
                                lhs: abs_v,
                                rhs: exp_v,
                            },
                            Some(span),
                        );
                        self.emit(
                            SsaTypeTable::I32,
                            Inst::ZExt {
                                val: fin,
                                to: SsaTypeTable::I32,
                            },
                            Some(span),
                        )
                    } else {
                        let is_inf = self.emit(
                            SsaTypeTable::I1,
                            Inst::ICmp {
                                pred: ICmpPred::Eq,
                                lhs: abs_v,
                                rhs: exp_v,
                            },
                            Some(span),
                        );
                        if name == "__builtin_isinf" {
                            self.emit(
                                SsaTypeTable::I32,
                                Inst::ZExt {
                                    val: is_inf,
                                    to: SsaTypeTable::I32,
                                },
                                Some(span),
                            )
                        } else {
                            let sh = self.emit_const_int(int_ty, sign_shift, Some(span));
                            let s = self.emit(
                                int_ty,
                                Inst::BinOp {
                                    op: BinOp::LShr,
                                    lhs: bits,
                                    rhs: sh,
                                },
                                Some(span),
                            );
                            let zero_i = self.emit_const_int(int_ty, 0, Some(span));
                            let is_neg = self.emit(
                                SsaTypeTable::I1,
                                Inst::ICmp {
                                    pred: ICmpPred::Ne,
                                    lhs: s,
                                    rhs: zero_i,
                                },
                                Some(span),
                            );
                            let neg1 =
                                self.emit_const_int(SsaTypeTable::I32, (-1i32) as u128, Some(span));
                            let pos1 = self.emit_const_int(SsaTypeTable::I32, 1, Some(span));
                            let zero32 = self.emit_const_int(SsaTypeTable::I32, 0, Some(span));
                            let signed_inf = self.emit(
                                SsaTypeTable::I32,
                                Inst::Select {
                                    cond: is_neg,
                                    then_val: neg1,
                                    else_val: pos1,
                                },
                                Some(span),
                            );
                            self.emit(
                                SsaTypeTable::I32,
                                Inst::Select {
                                    cond: is_inf,
                                    then_val: signed_inf,
                                    else_val: zero32,
                                },
                                Some(span),
                            )
                        }
                    }
                };
                Some(RValue {
                    val: out,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                })
            }
            "__builtin_bswap16" if !args.is_empty() => {
                let rv = self.lower_expr_rvalue(&args[0]);
                let v = self.cast_int(rv.val, rv.ssa_ty, SsaTypeTable::I16, false, Some(span));
                let sh8 = self.emit_const_int(SsaTypeTable::I16, 8, Some(span));
                let hi = self.emit(
                    SsaTypeTable::I16,
                    Inst::BinOp {
                        op: BinOp::Shl,
                        lhs: v,
                        rhs: sh8,
                    },
                    Some(span),
                );
                let lo = self.emit(
                    SsaTypeTable::I16,
                    Inst::BinOp {
                        op: BinOp::LShr,
                        lhs: v,
                        rhs: sh8,
                    },
                    Some(span),
                );
                let out = self.emit(
                    SsaTypeTable::I16,
                    Inst::BinOp {
                        op: BinOp::Or,
                        lhs: hi,
                        rhs: lo,
                    },
                    Some(span),
                );
                Some(RValue {
                    val: out,
                    c_ty: CTypeArena::USHORT,
                    ssa_ty: SsaTypeTable::I16,
                })
            }
            "__builtin_bswap32" if !args.is_empty() => {
                let rv = self.lower_expr_rvalue(&args[0]);
                let v = self.cast_int(rv.val, rv.ssa_ty, SsaTypeTable::I32, false, Some(span));
                let out = self.emit_bswap32(v, span);
                Some(RValue {
                    val: out,
                    c_ty: CTypeArena::UINT,
                    ssa_ty: SsaTypeTable::I32,
                })
            }
            "__builtin_bswap64" if !args.is_empty() => {
                let rv = self.lower_expr_rvalue(&args[0]);
                let v = self.cast_int(rv.val, rv.ssa_ty, SsaTypeTable::I64, false, Some(span));
                let out = self.emit_bswap64(v, span);
                Some(RValue {
                    val: out,
                    c_ty: CTypeArena::ULLONG,
                    ssa_ty: SsaTypeTable::I64,
                })
            }
            "__builtin_popcount"
            | "__builtin_popcountl"
            | "__builtin_popcountll"
            | "__builtin_parity"
            | "__builtin_parityl"
            | "__builtin_parityll"
            | "__builtin_clz"
            | "__builtin_clzl"
            | "__builtin_clzll"
            | "__builtin_ctz"
            | "__builtin_ctzl"
            | "__builtin_ctzll"
            | "__builtin_ffs"
            | "__builtin_ffsl"
            | "__builtin_ffsll"
                if !args.is_empty() =>
            {
                let rv = self.lower_expr_rvalue(&args[0]);
                let is_64 = name.ends_with("ll")
                    || (name.ends_with('l') && self.ml.config.target.pointer_width >= 8);
                let ty = if is_64 {
                    SsaTypeTable::I64
                } else {
                    SsaTypeTable::I32
                };
                let bits = if is_64 { 64u16 } else { 32u16 };
                let v = self.cast_int(
                    rv.val,
                    rv.ssa_ty,
                    ty,
                    self.ml.c_is_signed(rv.c_ty),
                    Some(span),
                );
                let out = if name.starts_with("__builtin_popcount") {
                    self.emit_popcount(v, ty, bits, span)
                } else if name.starts_with("__builtin_parity") {
                    let pc = self.emit_popcount(v, ty, bits, span);
                    let one = self.emit_const_int(SsaTypeTable::I32, 1, Some(span));
                    self.emit(
                        SsaTypeTable::I32,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: pc,
                            rhs: one,
                        },
                        Some(span),
                    )
                } else if name.starts_with("__builtin_clz") {
                    self.emit_clz(v, ty, bits, span)
                } else if name.starts_with("__builtin_ctz") {
                    self.emit_ctz(v, ty, bits, span)
                } else {
                    // ffs(x): 0 if x == 0 else ctz(x) + 1
                    let zero = self.emit_const_int(ty, 0, Some(span));
                    let is_z = self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Eq,
                            lhs: v,
                            rhs: zero,
                        },
                        Some(span),
                    );
                    let ctz = self.emit_ctz(v, ty, bits, span);
                    let one = self.emit_const_int(SsaTypeTable::I32, 1, Some(span));
                    let plus1 = self.emit(
                        SsaTypeTable::I32,
                        Inst::BinOp {
                            op: BinOp::Add,
                            lhs: ctz,
                            rhs: one,
                        },
                        Some(span),
                    );
                    let z32 = self.emit_const_int(SsaTypeTable::I32, 0, Some(span));
                    self.emit(
                        SsaTypeTable::I32,
                        Inst::Select {
                            cond: is_z,
                            then_val: z32,
                            else_val: plus1,
                        },
                        Some(span),
                    )
                };
                Some(RValue {
                    val: out,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                })
            }
            _ => None,
        }
    }

    fn emit_bswap32(&mut self, v: ValueId, span: &CSpan) -> ValueId {
        let m1 = self.emit_const_int(SsaTypeTable::I32, 0x00FF_00FF, Some(span));
        let s8 = self.emit_const_int(SsaTypeTable::I32, 8, Some(span));
        let s16 = self.emit_const_int(SsaTypeTable::I32, 16, Some(span));
        let a = self.emit(
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::LShr,
                lhs: v,
                rhs: s8,
            },
            Some(span),
        );
        let a = self.emit(
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::And,
                lhs: a,
                rhs: m1,
            },
            Some(span),
        );
        let b = self.emit(
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::And,
                lhs: v,
                rhs: m1,
            },
            Some(span),
        );
        let b = self.emit(
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::Shl,
                lhs: b,
                rhs: s8,
            },
            Some(span),
        );
        let sw = self.emit(
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::Or,
                lhs: a,
                rhs: b,
            },
            Some(span),
        );
        let hi = self.emit(
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::Shl,
                lhs: sw,
                rhs: s16,
            },
            Some(span),
        );
        let lo = self.emit(
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::LShr,
                lhs: sw,
                rhs: s16,
            },
            Some(span),
        );
        self.emit(
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::Or,
                lhs: hi,
                rhs: lo,
            },
            Some(span),
        )
    }

    fn emit_bswap64(&mut self, v: ValueId, span: &CSpan) -> ValueId {
        let s32 = self.emit_const_int(SsaTypeTable::I64, 32, Some(span));
        let lo32 = self.emit(
            SsaTypeTable::I32,
            Inst::Trunc {
                val: v,
                to: SsaTypeTable::I32,
            },
            Some(span),
        );
        let hi_sh = self.emit(
            SsaTypeTable::I64,
            Inst::BinOp {
                op: BinOp::LShr,
                lhs: v,
                rhs: s32,
            },
            Some(span),
        );
        let hi32 = self.emit(
            SsaTypeTable::I32,
            Inst::Trunc {
                val: hi_sh,
                to: SsaTypeTable::I32,
            },
            Some(span),
        );
        let r_lo = self.emit_bswap32(lo32, span);
        let r_hi = self.emit_bswap32(hi32, span);
        let z_lo = self.emit(
            SsaTypeTable::I64,
            Inst::ZExt {
                val: r_lo,
                to: SsaTypeTable::I64,
            },
            Some(span),
        );
        let z_hi = self.emit(
            SsaTypeTable::I64,
            Inst::ZExt {
                val: r_hi,
                to: SsaTypeTable::I64,
            },
            Some(span),
        );
        let placed = self.emit(
            SsaTypeTable::I64,
            Inst::BinOp {
                op: BinOp::Shl,
                lhs: z_lo,
                rhs: s32,
            },
            Some(span),
        );
        self.emit(
            SsaTypeTable::I64,
            Inst::BinOp {
                op: BinOp::Or,
                lhs: placed,
                rhs: z_hi,
            },
            Some(span),
        )
    }

    fn emit_popcount(&mut self, mut x: ValueId, ty: SsaTypeId, bits: u16, span: &CSpan) -> ValueId {
        let (m1, m2, m4) = if bits == 64 {
            (
                0x5555_5555_5555_5555u128,
                0x3333_3333_3333_3333u128,
                0x0F0F_0F0F_0F0F_0F0Fu128,
            )
        } else {
            (0x5555_5555u128, 0x3333_3333u128, 0x0F0F_0F0Fu128)
        };
        let s1 = self.emit_const_int(ty, 1, Some(span));
        let s2 = self.emit_const_int(ty, 2, Some(span));
        let s4 = self.emit_const_int(ty, 4, Some(span));
        let s8 = self.emit_const_int(ty, 8, Some(span));
        let s16 = self.emit_const_int(ty, 16, Some(span));
        let c1 = self.emit_const_int(ty, m1, Some(span));
        let c2 = self.emit_const_int(ty, m2, Some(span));
        let c4 = self.emit_const_int(ty, m4, Some(span));
        let t = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::LShr,
                lhs: x,
                rhs: s1,
            },
            Some(span),
        );
        let t = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: t,
                rhs: c1,
            },
            Some(span),
        );
        x = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::Sub,
                lhs: x,
                rhs: t,
            },
            Some(span),
        );
        let a = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: x,
                rhs: c2,
            },
            Some(span),
        );
        let b = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::LShr,
                lhs: x,
                rhs: s2,
            },
            Some(span),
        );
        let b = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: b,
                rhs: c2,
            },
            Some(span),
        );
        x = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: a,
                rhs: b,
            },
            Some(span),
        );
        let t = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::LShr,
                lhs: x,
                rhs: s4,
            },
            Some(span),
        );
        x = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: x,
                rhs: t,
            },
            Some(span),
        );
        x = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: x,
                rhs: c4,
            },
            Some(span),
        );
        let t = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::LShr,
                lhs: x,
                rhs: s8,
            },
            Some(span),
        );
        x = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: x,
                rhs: t,
            },
            Some(span),
        );
        let t = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::LShr,
                lhs: x,
                rhs: s16,
            },
            Some(span),
        );
        x = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: x,
                rhs: t,
            },
            Some(span),
        );
        if bits == 64 {
            let s32 = self.emit_const_int(ty, 32, Some(span));
            let t = self.emit(
                ty,
                Inst::BinOp {
                    op: BinOp::LShr,
                    lhs: x,
                    rhs: s32,
                },
                Some(span),
            );
            x = self.emit(
                ty,
                Inst::BinOp {
                    op: BinOp::Add,
                    lhs: x,
                    rhs: t,
                },
                Some(span),
            );
        }
        let mask = self.emit_const_int(ty, 0x7f, Some(span));
        x = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: x,
                rhs: mask,
            },
            Some(span),
        );
        self.cast_int(x, ty, SsaTypeTable::I32, false, Some(span))
    }

    fn emit_clz(&mut self, mut x: ValueId, ty: SsaTypeId, bits: u16, span: &CSpan) -> ValueId {
        let mut s = 1u128;
        while s < u128::from(bits) {
            let sv = self.emit_const_int(ty, s, Some(span));
            let sh = self.emit(
                ty,
                Inst::BinOp {
                    op: BinOp::LShr,
                    lhs: x,
                    rhs: sv,
                },
                Some(span),
            );
            x = self.emit(
                ty,
                Inst::BinOp {
                    op: BinOp::Or,
                    lhs: x,
                    rhs: sh,
                },
                Some(span),
            );
            s *= 2;
        }
        let pc = self.emit_popcount(x, ty, bits, span);
        let bw = self.emit_const_int(SsaTypeTable::I32, u128::from(bits), Some(span));
        self.emit(
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::Sub,
                lhs: bw,
                rhs: pc,
            },
            Some(span),
        )
    }

    fn emit_ctz(&mut self, x: ValueId, ty: SsaTypeId, bits: u16, span: &CSpan) -> ValueId {
        let one = self.emit_const_int(ty, 1, Some(span));
        let neg_x = {
            let z = self.emit_const_int(ty, 0, Some(span));
            self.emit(
                ty,
                Inst::BinOp {
                    op: BinOp::Sub,
                    lhs: z,
                    rhs: x,
                },
                Some(span),
            )
        };
        let lsb = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: x,
                rhs: neg_x,
            },
            Some(span),
        );
        let below = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::Sub,
                lhs: lsb,
                rhs: one,
            },
            Some(span),
        );
        self.emit_popcount(below, ty, bits, span)
    }
}

//! Compiler builtin dispatch, memory/string/varargs/control lowering, and overflow builtins.

mod atomics;
mod float_meta;

use crate::c_v2::Expr;
use crate::c_v2::lower::{FuncLower, RValue, mask_to_bits};
use crate::c_v2::span::CSpan;
use crate::c_v2::types::{CTypeArena, CTypeKind, TypeId as CTypeId};
use utiny_ir::ssa::{BinOp, ICmpPred, Inst, SsaTypeTable, Term, TrapCode, VaOp};

impl<'a, 'b> FuncLower<'a, 'b> {
    fn emit_builtin_void_rv(&mut self, span: &CSpan) -> RValue {
        let z = self.emit_const_int(SsaTypeTable::I8, 0, Some(span));
        RValue {
            val: z,
            c_ty: CTypeArena::VOID,
            ssa_ty: SsaTypeTable::I8,
        }
    }

    fn lower_overflow_builtin(
        &mut self,
        bop: BinOp,
        a_expr: &Expr,
        b_expr: &Expr,
        out_c: CTypeId,
        out_ptr_expr: Option<&Expr>,
        span: &CSpan,
    ) -> RValue {
        let a = self.lower_expr_rvalue(a_expr);
        let b = self.lower_expr_rvalue(b_expr);
        let out_ptr = out_ptr_expr.map(|ep| {
            let rp = self.lower_expr_rvalue(ep);
            self.ensure_ptr(rp, &ep.span)
        });
        let eff_out_c = if let Some(ep) = out_ptr_expr {
            match self
                .ml
                .checked
                .types
                .get(self.ml.checked.expr_type(ep.expr_id))
                .kind
            {
                CTypeKind::Ptr(p) => p,
                _ => out_c,
            }
        } else {
            out_c
        };
        let out_ssa = self.ml.lower_value_type(eff_out_c);
        let out_bits = self.ml.type_cache.int_bits(out_ssa).unwrap_or(32);
        let r_signed = self.ml.c_is_signed(eff_out_c);
        let a_bits = self.ml.type_cache.int_bits(a.ssa_ty).unwrap_or(32);
        let b_bits = self.ml.type_cache.int_bits(b.ssa_ty).unwrap_or(32);
        let a_signed = self.ml.c_is_signed(a.c_ty);
        let b_signed = self.ml.c_is_signed(b.c_ty);

        let same_domain = a_bits == out_bits
            && b_bits == out_bits
            && a_signed == r_signed
            && b_signed == r_signed;

        let (res, ovf_i1) = if same_domain {
            let av = self.cast_to_ssa(a, eff_out_c, out_ssa, Some(&a_expr.span));
            let bv = self.cast_to_ssa(b, eff_out_c, out_ssa, Some(&b_expr.span));
            let res = self.emit(
                out_ssa,
                Inst::BinOp {
                    op: bop,
                    lhs: av,
                    rhs: bv,
                },
                Some(span),
            );
            let zero = self.emit_const_int(out_ssa, 0, Some(span));
            let ovf = if bop == BinOp::Add && r_signed {
                // P0 #1: b_neg ^ r_lt_a directly (NO trailing xor 1!).
                let b_neg = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Slt,
                        lhs: bv,
                        rhs: zero,
                    },
                    Some(span),
                );
                let r_lt_a = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Slt,
                        lhs: res,
                        rhs: av,
                    },
                    Some(span),
                );
                self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::Xor,
                        lhs: b_neg,
                        rhs: r_lt_a,
                    },
                    Some(span),
                )
            } else if bop == BinOp::Add {
                self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ult,
                        lhs: res,
                        rhs: av,
                    },
                    Some(span),
                )
            } else if bop == BinOp::Sub && r_signed {
                let b_neg = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Slt,
                        lhs: bv,
                        rhs: zero,
                    },
                    Some(span),
                );
                let r_gt_a = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Sgt,
                        lhs: res,
                        rhs: av,
                    },
                    Some(span),
                );
                self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::Xor,
                        lhs: b_neg,
                        rhs: r_gt_a,
                    },
                    Some(span),
                )
            } else if bop == BinOp::Sub {
                self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ult,
                        lhs: av,
                        rhs: bv,
                    },
                    Some(span),
                )
            } else if r_signed {
                // P0 #2: explicitly guard `a == -1 && b == INT_MIN` so SDiv(INT_MIN, -1) never traps!
                let a_nz = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ne,
                        lhs: av,
                        rhs: zero,
                    },
                    Some(span),
                );
                let neg1_bits = mask_to_bits(out_bits, u128::MAX);
                let int_min_bits = if out_bits >= 128 {
                    1u128 << 127
                } else {
                    1u128 << (out_bits - 1)
                };
                let neg1_v = self.emit_const_int(out_ssa, neg1_bits, Some(span));
                let min_v = self.emit_const_int(out_ssa, int_min_bits, Some(span));
                let a_is_neg1 = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Eq,
                        lhs: av,
                        rhs: neg1_v,
                    },
                    Some(span),
                );
                let b_is_min = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Eq,
                        lhs: bv,
                        rhs: min_v,
                    },
                    Some(span),
                );
                let is_neg1_min = self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: a_is_neg1,
                        rhs: b_is_min,
                    },
                    Some(span),
                );
                let one_i1 = self.emit_const_int(SsaTypeTable::I1, 1, Some(span));
                let not_neg1_min = self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::Xor,
                        lhs: is_neg1_min,
                        rhs: one_i1,
                    },
                    Some(span),
                );
                let safe_cond = self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: a_nz,
                        rhs: not_neg1_min,
                    },
                    Some(span),
                );
                let one_val = self.emit_const_int(out_ssa, 1, Some(span));
                let safe_a = self.emit(
                    out_ssa,
                    Inst::Select {
                        cond: safe_cond,
                        then_val: av,
                        else_val: one_val,
                    },
                    Some(span),
                );
                let q = self.emit(
                    out_ssa,
                    Inst::BinOp {
                        op: BinOp::SDiv,
                        lhs: res,
                        rhs: safe_a,
                    },
                    Some(span),
                );
                let mismatch = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ne,
                        lhs: q,
                        rhs: bv,
                    },
                    Some(span),
                );
                let div_ovf = self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: a_nz,
                        rhs: mismatch,
                    },
                    Some(span),
                );
                self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::Or,
                        lhs: is_neg1_min,
                        rhs: div_ovf,
                    },
                    Some(span),
                )
            } else {
                let a_nz = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ne,
                        lhs: av,
                        rhs: zero,
                    },
                    Some(span),
                );
                let one_val = self.emit_const_int(out_ssa, 1, Some(span));
                let safe_a = self.emit(
                    out_ssa,
                    Inst::Select {
                        cond: a_nz,
                        then_val: av,
                        else_val: one_val,
                    },
                    Some(span),
                );
                let q = self.emit(
                    out_ssa,
                    Inst::BinOp {
                        op: BinOp::UDiv,
                        lhs: res,
                        rhs: safe_a,
                    },
                    Some(span),
                );
                let mismatch = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ne,
                        lhs: q,
                        rhs: bv,
                    },
                    Some(span),
                );
                self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: a_nz,
                        rhs: mismatch,
                    },
                    Some(span),
                )
            };
            (res, ovf)
        } else {
            // P1 #2: mixed-width or mixed-signedness — compute on wider common domain
            // without prematurely truncating operands to the result type.
            let need_bits = if bop == BinOp::Mul {
                a_bits
                    .saturating_add(b_bits)
                    .saturating_add(2)
                    .max(out_bits + 1)
            } else {
                a_bits.max(b_bits).max(out_bits).saturating_add(2)
            };
            let work_bits = need_bits.clamp(32, 128);
            let work_ty = self.ml.int_ssa_ty(work_bits);
            let av_w = self.cast_int(a.val, a.ssa_ty, work_ty, a_signed, Some(&a_expr.span));
            let bv_w = self.cast_int(b.val, b.ssa_ty, work_ty, b_signed, Some(&b_expr.span));
            let res_w = self.emit(
                work_ty,
                Inst::BinOp {
                    op: bop,
                    lhs: av_w,
                    rhs: bv_w,
                },
                Some(span),
            );
            let res = self.cast_int(res_w, work_ty, out_ssa, r_signed, Some(span));
            let roundtrip = self.cast_int(res, out_ssa, work_ty, r_signed, Some(span));
            let ovf = self.emit(
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred: ICmpPred::Ne,
                    lhs: res_w,
                    rhs: roundtrip,
                },
                Some(span),
            );
            (res, ovf)
        };

        if let Some(ptr) = out_ptr {
            self.emit(
                SsaTypeTable::VOID,
                Inst::Store {
                    ptr,
                    val: res,
                    align: self.ml.c_alignof(eff_out_c),
                    volatile: false,
                    atomic: None,
                },
                Some(span),
            );
        }
        let out = self.emit(
            SsaTypeTable::I8,
            Inst::ZExt {
                val: ovf_i1,
                to: SsaTypeTable::I8,
            },
            Some(span),
        );
        RValue {
            val: out,
            c_ty: CTypeArena::BOOL,
            ssa_ty: SsaTypeTable::I8,
        }
    }

    pub(in crate::c_v2::lower::expr) fn try_lower_builtin(
        &mut self,
        name: &str,
        args: &[Expr],
        res_c_ty: CTypeId,
        span: &CSpan,
    ) -> Option<RValue> {
        if let Some(rv) = self.try_lower_atomic_builtin(name, args, res_c_ty, span) {
            return Some(rv);
        }
        if let Some(rv) = self.try_lower_float_meta_builtin(name, args, res_c_ty, span) {
            return Some(rv);
        }
        let void_rv = |fl: &mut Self| fl.emit_builtin_void_rv(span);

        match name {
            "__builtin_expect" if !args.is_empty() => {
                let v = self.lower_expr_rvalue(&args[0]);
                if let Some(exp) = args.get(1) {
                    let _ = self.lower_expr_rvalue(exp);
                }
                Some(v)
            }
            "__builtin_constant_p" if !args.is_empty() => {
                let is_const = self
                    .ml
                    .checked
                    .const_values
                    .contains_key(&(args[0].expr_id as u32))
                    || self.ml.eval_const_expr(&args[0]).is_some();
                let v = self.emit_const_int(SsaTypeTable::I32, u128::from(is_const), Some(span));
                Some(RValue {
                    val: v,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                })
            }
            "__builtin_unreachable" => {
                self.terminate(Term::Trap(TrapCode::Unreachable));
                Some(void_rv(self))
            }
            "__builtin_trap" | "__builtin_abort" => {
                self.terminate(Term::Trap(TrapCode::ExplicitTrap));
                Some(void_rv(self))
            }
            "__builtin_alloca" | "__builtin_alloca_uninitialized" => {
                let count = if let Some(a) = args.first() {
                    let rv = self.lower_expr_rvalue(a);
                    self.cast_int(rv.val, rv.ssa_ty, SsaTypeTable::I64, false, Some(&a.span))
                } else {
                    self.emit_const_int(SsaTypeTable::I64, 0, Some(span))
                };
                let ptr = self.emit(
                    SsaTypeTable::PTR,
                    Inst::Alloca {
                        ty: SsaTypeTable::I8,
                        align: 16,
                        count: Some(count),
                    },
                    Some(span),
                );
                Some(RValue {
                    val: ptr,
                    c_ty: CTypeArena::VOID_PTR,
                    ssa_ty: SsaTypeTable::PTR,
                })
            }
            "__builtin_memcpy" | "__builtin_memmove" if args.len() >= 3 => {
                let allow_overlap = name == "__builtin_memmove";
                let dst_rv = self.lower_expr_rvalue(&args[0]);
                let src_rv = self.lower_expr_rvalue(&args[1]);
                let len_rv = self.lower_expr_rvalue(&args[2]);
                let dst = self.ensure_ptr(dst_rv, &args[0].span);
                let src = self.ensure_ptr(src_rv, &args[1].span);
                let len = self.cast_int(
                    len_rv.val,
                    len_rv.ssa_ty,
                    SsaTypeTable::I64,
                    false,
                    Some(&args[2].span),
                );
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Memcpy {
                        dst,
                        src,
                        len,
                        volatile: false,
                        allow_overlap,
                    },
                    Some(span),
                );
                Some(RValue {
                    val: dst,
                    c_ty: CTypeArena::VOID_PTR,
                    ssa_ty: SsaTypeTable::PTR,
                })
            }
            "__builtin_memset" if args.len() >= 3 => {
                let dst_rv = self.lower_expr_rvalue(&args[0]);
                let val_rv = self.lower_expr_rvalue(&args[1]);
                let len_rv = self.lower_expr_rvalue(&args[2]);
                let dst = self.ensure_ptr(dst_rv, &args[0].span);
                let val = self.cast_int(
                    val_rv.val,
                    val_rv.ssa_ty,
                    SsaTypeTable::I8,
                    false,
                    Some(&args[1].span),
                );
                let len = self.cast_int(
                    len_rv.val,
                    len_rv.ssa_ty,
                    SsaTypeTable::I64,
                    false,
                    Some(&args[2].span),
                );
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Memset {
                        dst,
                        val,
                        len,
                        volatile: false,
                    },
                    Some(span),
                );
                Some(RValue {
                    val: dst,
                    c_ty: CTypeArena::VOID_PTR,
                    ssa_ty: SsaTypeTable::PTR,
                })
            }
            "__builtin_bzero" if args.len() >= 2 => {
                let dst_rv = self.lower_expr_rvalue(&args[0]);
                let len_rv = self.lower_expr_rvalue(&args[1]);
                let dst = self.ensure_ptr(dst_rv, &args[0].span);
                let val = self.emit_const_int(SsaTypeTable::I8, 0, Some(span));
                let len = self.cast_int(
                    len_rv.val,
                    len_rv.ssa_ty,
                    SsaTypeTable::I64,
                    false,
                    Some(&args[1].span),
                );
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Memset {
                        dst,
                        val,
                        len,
                        volatile: false,
                    },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__builtin_strlen" if !args.is_empty() => {
                let s_rv = self.lower_expr_rvalue(&args[0]);
                let s_ptr = self.ensure_ptr(s_rv, &args[0].span);
                let ret_ty = self.ml.ptr_int_ty;
                let fid =
                    self.ml
                        .get_or_declare_func("strlen", vec![SsaTypeTable::PTR], ret_ty, false);
                let v = self.emit(
                    ret_ty,
                    Inst::Call {
                        callee: fid,
                        args: vec![s_ptr],
                    },
                    Some(span),
                );
                Some(RValue {
                    val: v,
                    c_ty: res_c_ty,
                    ssa_ty: ret_ty,
                })
            }
            "__builtin_strcmp" if args.len() >= 2 => {
                let a_rv = self.lower_expr_rvalue(&args[0]);
                let b_rv = self.lower_expr_rvalue(&args[1]);
                let a_ptr = self.ensure_ptr(a_rv, &args[0].span);
                let b_ptr = self.ensure_ptr(b_rv, &args[1].span);
                let fid = self.ml.get_or_declare_func(
                    "strcmp",
                    vec![SsaTypeTable::PTR, SsaTypeTable::PTR],
                    SsaTypeTable::I32,
                    false,
                );
                let v = self.emit(
                    SsaTypeTable::I32,
                    Inst::Call {
                        callee: fid,
                        args: vec![a_ptr, b_ptr],
                    },
                    Some(span),
                );
                Some(RValue {
                    val: v,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                })
            }
            "__builtin_strncmp" | "__builtin_memcmp" if args.len() >= 3 => {
                let lib_name = if name == "__builtin_strncmp" {
                    "strncmp"
                } else {
                    "memcmp"
                };
                let a_rv = self.lower_expr_rvalue(&args[0]);
                let b_rv = self.lower_expr_rvalue(&args[1]);
                let n_rv = self.lower_expr_rvalue(&args[2]);
                let a_ptr = self.ensure_ptr(a_rv, &args[0].span);
                let b_ptr = self.ensure_ptr(b_rv, &args[1].span);
                let size_ty = self.ml.ptr_int_ty;
                let n_val =
                    self.cast_int(n_rv.val, n_rv.ssa_ty, size_ty, false, Some(&args[2].span));
                let fid = self.ml.get_or_declare_func(
                    lib_name,
                    vec![SsaTypeTable::PTR, SsaTypeTable::PTR, size_ty],
                    SsaTypeTable::I32,
                    false,
                );
                let v = self.emit(
                    SsaTypeTable::I32,
                    Inst::Call {
                        callee: fid,
                        args: vec![a_ptr, b_ptr, n_val],
                    },
                    Some(span),
                );
                Some(RValue {
                    val: v,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                })
            }
            "__builtin_return_address" | "__builtin_frame_address" => {
                let level = args
                    .first()
                    .and_then(|e| self.ml.eval_const_expr(e))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as u32;
                let intr_name = if name == "__builtin_return_address" {
                    "llvm.returnaddress"
                } else {
                    "llvm.frameaddress.p0"
                };
                let fid = self.ml.get_or_declare_func(
                    intr_name,
                    vec![SsaTypeTable::I32],
                    SsaTypeTable::PTR,
                    false,
                );
                let lvl = self.emit_const_int(SsaTypeTable::I32, u128::from(level), Some(span));
                let v = self.emit(
                    SsaTypeTable::PTR,
                    Inst::Call {
                        callee: fid,
                        args: vec![lvl],
                    },
                    Some(span),
                );
                Some(RValue {
                    val: v,
                    c_ty: CTypeArena::VOID_PTR,
                    ssa_ty: SsaTypeTable::PTR,
                })
            }
            "__builtin_extract_return_addr" if !args.is_empty() => {
                let rv = self.lower_expr_rvalue(&args[0]);
                let val = self.ensure_ptr(rv, &args[0].span);
                Some(RValue {
                    val,
                    c_ty: CTypeArena::VOID_PTR,
                    ssa_ty: SsaTypeTable::PTR,
                })
            }
            "__builtin_memchr" if args.len() >= 3 => {
                let s_rv = self.lower_expr_rvalue(&args[0]);
                let c_rv = self.lower_expr_rvalue(&args[1]);
                let n_rv = self.lower_expr_rvalue(&args[2]);
                let s_ptr = self.ensure_ptr(s_rv, &args[0].span);
                let c_val = self.cast_int(
                    c_rv.val,
                    c_rv.ssa_ty,
                    SsaTypeTable::I32,
                    true,
                    Some(&args[1].span),
                );
                let size_ty = self.ml.ptr_int_ty;
                let n_val =
                    self.cast_int(n_rv.val, n_rv.ssa_ty, size_ty, false, Some(&args[2].span));
                let fid = self.ml.get_or_declare_func(
                    "memchr",
                    vec![SsaTypeTable::PTR, SsaTypeTable::I32, size_ty],
                    SsaTypeTable::PTR,
                    false,
                );
                let v = self.emit(
                    SsaTypeTable::PTR,
                    Inst::Call {
                        callee: fid,
                        args: vec![s_ptr, c_val, n_val],
                    },
                    Some(span),
                );
                Some(RValue {
                    val: v,
                    c_ty: CTypeArena::VOID_PTR,
                    ssa_ty: SsaTypeTable::PTR,
                })
            }
            "__builtin_strcpy" | "__builtin_strcat" if args.len() >= 2 => {
                let lib_name = if name == "__builtin_strcpy" {
                    "strcpy"
                } else {
                    "strcat"
                };
                let dst_rv = self.lower_expr_rvalue(&args[0]);
                let src_rv = self.lower_expr_rvalue(&args[1]);
                let dst_ptr = self.ensure_ptr(dst_rv, &args[0].span);
                let src_ptr = self.ensure_ptr(src_rv, &args[1].span);
                let fid = self.ml.get_or_declare_func(
                    lib_name,
                    vec![SsaTypeTable::PTR, SsaTypeTable::PTR],
                    SsaTypeTable::PTR,
                    false,
                );
                let v = self.emit(
                    SsaTypeTable::PTR,
                    Inst::Call {
                        callee: fid,
                        args: vec![dst_ptr, src_ptr],
                    },
                    Some(span),
                );
                Some(RValue {
                    val: v,
                    c_ty: res_c_ty,
                    ssa_ty: SsaTypeTable::PTR,
                })
            }
            "__builtin_strncpy" | "__builtin_strncat" if args.len() >= 3 => {
                let lib_name = if name == "__builtin_strncpy" {
                    "strncpy"
                } else {
                    "strncat"
                };
                let dst_rv = self.lower_expr_rvalue(&args[0]);
                let src_rv = self.lower_expr_rvalue(&args[1]);
                let n_rv = self.lower_expr_rvalue(&args[2]);
                let dst_ptr = self.ensure_ptr(dst_rv, &args[0].span);
                let src_ptr = self.ensure_ptr(src_rv, &args[1].span);
                let size_ty = self.ml.ptr_int_ty;
                let n_val =
                    self.cast_int(n_rv.val, n_rv.ssa_ty, size_ty, false, Some(&args[2].span));
                let fid = self.ml.get_or_declare_func(
                    lib_name,
                    vec![SsaTypeTable::PTR, SsaTypeTable::PTR, size_ty],
                    SsaTypeTable::PTR,
                    false,
                );
                let v = self.emit(
                    SsaTypeTable::PTR,
                    Inst::Call {
                        callee: fid,
                        args: vec![dst_ptr, src_ptr, n_val],
                    },
                    Some(span),
                );
                Some(RValue {
                    val: v,
                    c_ty: res_c_ty,
                    ssa_ty: SsaTypeTable::PTR,
                })
            }
            "__builtin_object_size" | "__builtin_dynamic_object_size" if !args.is_empty() => {
                let kind = args
                    .get(1)
                    .and_then(|e| self.ml.eval_const_expr(e))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let size_ty = self.ml.ptr_int_ty;
                let bits = self.ml.type_cache.int_bits(size_ty).unwrap_or(64);
                let unknown = if (kind & 2) != 0 {
                    0u128
                } else {
                    mask_to_bits(bits, u128::MAX)
                };
                let v = self.emit_const_int(size_ty, unknown, Some(span));
                Some(RValue {
                    val: v,
                    c_ty: res_c_ty,
                    ssa_ty: size_ty,
                })
            }
            "__builtin_va_start" if !args.is_empty() => {
                let ap = self.lower_va_list_ptr(&args[0]);
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::VaCtl {
                        op: VaOp::Start,
                        ap,
                        src: None,
                    },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__builtin_va_end" if !args.is_empty() => {
                let ap = self.lower_va_list_ptr(&args[0]);
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::VaCtl {
                        op: VaOp::End,
                        ap,
                        src: None,
                    },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__builtin_va_copy" if args.len() >= 2 => {
                let ap = self.lower_va_list_ptr(&args[0]);
                let src = self.lower_va_list_ptr(&args[1]);
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::VaCtl {
                        op: VaOp::Copy,
                        ap,
                        src: Some(src),
                    },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__builtin_prefetch" | "__builtin_assume" => {
                for a in args {
                    let _ = self.lower_expr_rvalue(a);
                }
                Some(void_rv(self))
            }
            "__builtin_add_overflow" | "__builtin_sub_overflow" | "__builtin_mul_overflow"
                if args.len() >= 3 =>
            {
                let bop = match name {
                    "__builtin_add_overflow" => BinOp::Add,
                    "__builtin_sub_overflow" => BinOp::Sub,
                    _ => BinOp::Mul,
                };
                Some(self.lower_overflow_builtin(
                    bop,
                    &args[0],
                    &args[1],
                    CTypeArena::INT,
                    Some(&args[2]),
                    span,
                ))
            }
            "__builtin_add_overflow_p"
            | "__builtin_sub_overflow_p"
            | "__builtin_mul_overflow_p"
                if args.len() >= 3 =>
            {
                let bop = match name {
                    "__builtin_add_overflow_p" => BinOp::Add,
                    "__builtin_sub_overflow_p" => BinOp::Sub,
                    _ => BinOp::Mul,
                };
                let out_c = self.ml.checked.expr_type(args[2].expr_id);
                Some(self.lower_overflow_builtin(bop, &args[0], &args[1], out_c, None, span))
            }
            _ => None,
        }
    }
}

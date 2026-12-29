//! Compiler builtins, atomics, cmpxchg, overflow builtins, and bit-manipulation emitters.

use crate::c_v2::Expr;
use crate::c_v2::lower::{FuncLower, RValue, mask_to_bits};
use crate::c_v2::types::{CTypeArena, CTypeKind, TypeId as CTypeId};
use utiny_base::diagnostic::SourceSpan;
use utiny_ir::ssa::{
    AtomicOrdering, AtomicRmwOp, BinOp, FCmpPred, FpCastOp, GepIndex, ICmpPred, Inst, SsaType,
    SsaTypeTable, Term, TrapCode, TypeId as SsaTypeId, UnaryOp as SsaUnaryOp, VaOp, ValueId,
};

impl<'a, 'b> FuncLower<'a, 'b> {
    #[allow(clippy::too_many_arguments)]
    fn lower_cmpxchg_common(
        &mut self,
        ptr_expr: &Expr,
        exp_expr: &Expr,
        desired_expr: &Expr,
        desired_is_ptr: bool,
        succ_expr: Option<&Expr>,
        fail_expr: Option<&Expr>,
        span: &SourceSpan,
    ) -> RValue {
        let ptr_rv = self.lower_expr_rvalue(ptr_expr);
        let ptr = self.ensure_ptr(ptr_rv, &ptr_expr.span);
        let exp_ptr_rv = self.lower_expr_rvalue(exp_expr);
        let exp_ptr = self.ensure_ptr(exp_ptr_rv, &exp_expr.span);
        let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
            CTypeKind::Ptr(p) => p,
            _ => CTypeArena::INT,
        };
        let val_ssa = self.ml.lower_value_type(val_c_ty);
        let align = self.ml.c_alignof(val_c_ty);
        let desired = if desired_is_ptr {
            let des_ptr_rv = self.lower_expr_rvalue(desired_expr);
            let des_ptr = self.ensure_ptr(des_ptr_rv, &desired_expr.span);
            self.emit(
                val_ssa,
                Inst::Load {
                    ptr: des_ptr,
                    ty: val_ssa,
                    align,
                    volatile: false,
                    atomic: None,
                },
                Some(&desired_expr.span),
            )
        } else {
            let desired_rv = self.lower_expr_rvalue(desired_expr);
            self.cast_to_ssa(desired_rv, val_c_ty, val_ssa, Some(&desired_expr.span))
        };
        let expected = self.emit(
            val_ssa,
            Inst::Load {
                ptr: exp_ptr,
                ty: val_ssa,
                align,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        let succ = self.eval_ordering(succ_expr);
        let fail = clamp_cmpxchg_failure(succ, self.eval_ordering(fail_expr));
        let pair_ty = self.ml.intern_type(SsaType::Struct {
            name: None,
            fields: vec![val_ssa, SsaTypeTable::I1],
            packed: false,
        });
        let pair = self.emit(
            pair_ty,
            Inst::CmpXchg {
                ptr,
                expected,
                new_val: desired,
                success: succ,
                failure: fail,
            },
            Some(span),
        );
        let old_val = self.emit(
            val_ssa,
            Inst::ExtractValue {
                agg: pair,
                agg_ty: pair_ty,
                indices: vec![0],
            },
            Some(span),
        );
        let ok_i1 = self.emit(
            SsaTypeTable::I1,
            Inst::ExtractValue {
                agg: pair,
                agg_ty: pair_ty,
                indices: vec![1],
            },
            Some(span),
        );
        // C11/GCC semantics (P0 #7): update *expected ONLY on failure.
        let fail_bb = self.new_block("cmpxchg.fail");
        let done_bb = self.new_block("cmpxchg.done");
        self.terminate(Term::CondBr {
            cond: ok_i1,
            then_bb: done_bb,
            else_bb: fail_bb,
        });
        self.switch_to_block(fail_bb);
        self.emit(
            SsaTypeTable::VOID,
            Inst::Store {
                ptr: exp_ptr,
                val: old_val,
                align,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        self.terminate(Term::Br(done_bb));
        self.switch_to_block(done_bb);
        let out = self.emit(
            SsaTypeTable::I8,
            Inst::ZExt {
                val: ok_i1,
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

    fn lower_overflow_builtin(
        &mut self,
        bop: BinOp,
        a_expr: &Expr,
        b_expr: &Expr,
        out_c: CTypeId,
        out_ptr_expr: Option<&Expr>,
        span: &SourceSpan,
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

    pub(super) fn try_lower_builtin(
        &mut self,
        name: &str,
        args: &[Expr],
        res_c_ty: CTypeId,
        span: &SourceSpan,
    ) -> Option<RValue> {
        let void_rv = |fl: &mut Self| {
            let z = fl.emit_const_int(SsaTypeTable::I8, 0, Some(span));
            RValue {
                val: z,
                c_ty: CTypeArena::VOID,
                ssa_ty: SsaTypeTable::I8,
            }
        };

        match name {
            "__atomic_load_n" | "__c11_atomic_load" if !args.is_empty() => {
                let ptr_rv = self.lower_expr_rvalue(&args[0]);
                let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
                let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    _ => res_c_ty,
                };
                let val_ssa = self.ml.lower_value_type(val_c_ty);
                let ord = clamp_load_ordering(self.eval_ordering(args.get(1)));
                let v = self.emit(
                    val_ssa,
                    Inst::Load {
                        ptr,
                        ty: val_ssa,
                        align: self.ml.c_alignof(val_c_ty),
                        volatile: false,
                        atomic: Some(ord),
                    },
                    Some(span),
                );
                Some(RValue {
                    val: v,
                    c_ty: val_c_ty,
                    ssa_ty: val_ssa,
                })
            }
            "__atomic_load" if args.len() >= 2 => {
                let ptr_rv = self.lower_expr_rvalue(&args[0]);
                let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
                let ret_rv = self.lower_expr_rvalue(&args[1]);
                let ret_ptr = self.ensure_ptr(ret_rv, &args[1].span);
                let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    _ => CTypeArena::INT,
                };
                let val_ssa = self.ml.lower_value_type(val_c_ty);
                let align = self.ml.c_alignof(val_c_ty);
                let ord = clamp_load_ordering(self.eval_ordering(args.get(2)));
                let v = self.emit(
                    val_ssa,
                    Inst::Load {
                        ptr,
                        ty: val_ssa,
                        align,
                        volatile: false,
                        atomic: Some(ord),
                    },
                    Some(span),
                );
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Store {
                        ptr: ret_ptr,
                        val: v,
                        align,
                        volatile: false,
                        atomic: None,
                    },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__c11_atomic_init" if args.len() >= 2 => {
                let ptr_rv = self.lower_expr_rvalue(&args[0]);
                let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
                let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    _ => CTypeArena::INT,
                };
                let val_ssa = self.ml.lower_value_type(val_c_ty);
                let v_rv = self.lower_expr_rvalue(&args[1]);
                let v = self.cast_to_ssa(v_rv, val_c_ty, val_ssa, Some(&args[1].span));
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Store {
                        ptr,
                        val: v,
                        align: self.ml.c_alignof(val_c_ty),
                        volatile: false,
                        atomic: None,
                    },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__atomic_store_n" | "__c11_atomic_store" if args.len() >= 2 => {
                let ptr_rv = self.lower_expr_rvalue(&args[0]);
                let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
                let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    _ => CTypeArena::INT,
                };
                let val_ssa = self.ml.lower_value_type(val_c_ty);
                let v_rv = self.lower_expr_rvalue(&args[1]);
                let v = self.cast_to_ssa(v_rv, val_c_ty, val_ssa, Some(&args[1].span));
                let ord = clamp_store_ordering(self.eval_ordering(args.get(2)));
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Store {
                        ptr,
                        val: v,
                        align: self.ml.c_alignof(val_c_ty),
                        volatile: false,
                        atomic: Some(ord),
                    },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__atomic_store" if args.len() >= 2 => {
                let ptr_rv = self.lower_expr_rvalue(&args[0]);
                let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
                let val_ptr_rv = self.lower_expr_rvalue(&args[1]);
                let val_ptr = self.ensure_ptr(val_ptr_rv, &args[1].span);
                let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    _ => CTypeArena::INT,
                };
                let val_ssa = self.ml.lower_value_type(val_c_ty);
                let align = self.ml.c_alignof(val_c_ty);
                let v = self.emit(
                    val_ssa,
                    Inst::Load {
                        ptr: val_ptr,
                        ty: val_ssa,
                        align,
                        volatile: false,
                        atomic: None,
                    },
                    Some(span),
                );
                let ord = clamp_store_ordering(self.eval_ordering(args.get(2)));
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Store {
                        ptr,
                        val: v,
                        align,
                        volatile: false,
                        atomic: Some(ord),
                    },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__sync_lock_release" if !args.is_empty() => {
                let ptr_rv = self.lower_expr_rvalue(&args[0]);
                let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
                let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    _ => CTypeArena::INT,
                };
                let val_ssa = self.ml.lower_value_type(val_c_ty);
                let z = self.emit_zero_val(val_ssa, Some(span));
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Store {
                        ptr,
                        val: z,
                        align: self.ml.c_alignof(val_c_ty),
                        volatile: false,
                        atomic: Some(AtomicOrdering::Release),
                    },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__atomic_exchange_n" | "__c11_atomic_exchange" | "__sync_lock_test_and_set"
                if args.len() >= 2 =>
            {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Xchg, args, res_c_ty, false, false, span))
            }
            "__atomic_fetch_add" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Add, args, res_c_ty, false, false, span))
            }
            "__atomic_fetch_sub" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Sub, args, res_c_ty, false, false, span))
            }
            "__c11_atomic_fetch_add" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Add, args, res_c_ty, false, true, span))
            }
            "__c11_atomic_fetch_sub" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Sub, args, res_c_ty, false, true, span))
            }
            "__atomic_fetch_and" | "__c11_atomic_fetch_and" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::And, args, res_c_ty, false, false, span))
            }
            "__atomic_fetch_or" | "__c11_atomic_fetch_or" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Or, args, res_c_ty, false, false, span))
            }
            "__atomic_fetch_xor" | "__c11_atomic_fetch_xor" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Xor, args, res_c_ty, false, false, span))
            }
            "__atomic_fetch_nand" | "__sync_fetch_and_nand" => {
                Some(self.lower_atomic_nand(args, res_c_ty, false, span))
            }
            "__atomic_add_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Add, args, res_c_ty, true, false, span))
            }
            "__atomic_sub_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Sub, args, res_c_ty, true, false, span))
            }
            "__atomic_and_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::And, args, res_c_ty, true, false, span))
            }
            "__atomic_or_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Or, args, res_c_ty, true, false, span))
            }
            "__atomic_xor_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Xor, args, res_c_ty, true, false, span))
            }
            "__atomic_nand_fetch" | "__sync_nand_and_fetch" => {
                Some(self.lower_atomic_nand(args, res_c_ty, true, span))
            }
            "__sync_fetch_and_add" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Add, args, res_c_ty, false, false, span))
            }
            "__sync_fetch_and_sub" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Sub, args, res_c_ty, false, false, span))
            }
            "__sync_fetch_and_and" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::And, args, res_c_ty, false, false, span))
            }
            "__sync_fetch_and_or" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Or, args, res_c_ty, false, false, span))
            }
            "__sync_fetch_and_xor" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Xor, args, res_c_ty, false, false, span))
            }
            "__sync_add_and_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Add, args, res_c_ty, true, false, span))
            }
            "__sync_sub_and_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Sub, args, res_c_ty, true, false, span))
            }
            "__sync_and_and_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::And, args, res_c_ty, true, false, span))
            }
            "__sync_or_and_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Or, args, res_c_ty, true, false, span))
            }
            "__sync_xor_and_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Xor, args, res_c_ty, true, false, span))
            }
            "__atomic_compare_exchange_n" if args.len() >= 3 => Some(self.lower_cmpxchg_common(
                &args[0],
                &args[1],
                &args[2],
                false,
                args.get(4),
                args.get(5),
                span,
            )),
            "__c11_atomic_compare_exchange_strong" | "__c11_atomic_compare_exchange_weak"
                if args.len() >= 3 =>
            {
                Some(self.lower_cmpxchg_common(
                    &args[0],
                    &args[1],
                    &args[2],
                    false,
                    args.get(3),
                    args.get(4),
                    span,
                ))
            }
            "__atomic_compare_exchange" if args.len() >= 3 => Some(self.lower_cmpxchg_common(
                &args[0],
                &args[1],
                &args[2],
                true,
                args.get(4),
                args.get(5),
                span,
            )),
            "__sync_bool_compare_and_swap" | "__sync_val_compare_and_swap" if args.len() >= 3 => {
                let is_bool = name == "__sync_bool_compare_and_swap";
                let ptr_rv = self.lower_expr_rvalue(&args[0]);
                let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
                let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    _ => CTypeArena::INT,
                };
                let val_ssa = self.ml.lower_value_type(val_c_ty);
                let old_rv = self.lower_expr_rvalue(&args[1]);
                let new_rv = self.lower_expr_rvalue(&args[2]);
                let expected = self.cast_to_ssa(old_rv, val_c_ty, val_ssa, Some(&args[1].span));
                let new_val = self.cast_to_ssa(new_rv, val_c_ty, val_ssa, Some(&args[2].span));
                let pair_ty = self.ml.intern_type(SsaType::Struct {
                    name: None,
                    fields: vec![val_ssa, SsaTypeTable::I1],
                    packed: false,
                });
                let pair = self.emit(
                    pair_ty,
                    Inst::CmpXchg {
                        ptr,
                        expected,
                        new_val,
                        success: AtomicOrdering::SeqCst,
                        failure: AtomicOrdering::SeqCst,
                    },
                    Some(span),
                );
                if is_bool {
                    let ok_i1 = self.emit(
                        SsaTypeTable::I1,
                        Inst::ExtractValue {
                            agg: pair,
                            agg_ty: pair_ty,
                            indices: vec![1],
                        },
                        Some(span),
                    );
                    let out = self.emit(
                        SsaTypeTable::I8,
                        Inst::ZExt {
                            val: ok_i1,
                            to: SsaTypeTable::I8,
                        },
                        Some(span),
                    );
                    Some(RValue {
                        val: out,
                        c_ty: CTypeArena::BOOL,
                        ssa_ty: SsaTypeTable::I8,
                    })
                } else {
                    let old_val = self.emit(
                        val_ssa,
                        Inst::ExtractValue {
                            agg: pair,
                            agg_ty: pair_ty,
                            indices: vec![0],
                        },
                        Some(span),
                    );
                    Some(RValue {
                        val: old_val,
                        c_ty: val_c_ty,
                        ssa_ty: val_ssa,
                    })
                }
            }
            "__atomic_thread_fence"
            | "__atomic_signal_fence"
            | "__c11_atomic_thread_fence"
            | "__c11_atomic_signal_fence"
            | "__sync_synchronize" => {
                let ord = if name == "__sync_synchronize" {
                    AtomicOrdering::SeqCst
                } else {
                    clamp_fence_ordering(self.eval_ordering(args.first()))
                };
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Fence { ordering: ord },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__c11_atomic_is_lock_free" if !args.is_empty() => {
                let max_w = if self.ml.config.target.arch == "wasm32" {
                    8
                } else {
                    u64::from(self.ml.config.target.pointer_width)
                };
                let out = if let Some(cv) = self.ml.eval_const_expr(&args[0]) {
                    let sz = cv.as_u128().unwrap_or(0);
                    let ok = sz >= 1 && sz <= u128::from(max_w) && sz.is_power_of_two();
                    self.emit_const_int(SsaTypeTable::I8, u128::from(ok), Some(span))
                } else {
                    let rv = self.lower_expr_rvalue(&args[0]);
                    let cmp_ty = match self.ml.type_cache.get(rv.ssa_ty) {
                        Some(SsaType::Int { bits }) if *bits > 64 => {
                            self.ml.intern_type(SsaType::Int { bits: *bits })
                        }
                        _ => SsaTypeTable::I64,
                    };
                    let sz = self.cast_int(rv.val, rv.ssa_ty, cmp_ty, false, Some(&args[0].span));
                    let zero = self.emit_const_int(cmp_ty, 0, Some(span));
                    let one = self.emit_const_int(cmp_ty, 1, Some(span));
                    let max_val = self.emit_const_int(cmp_ty, u128::from(max_w), Some(span));
                    let ge_one = self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Uge,
                            lhs: sz,
                            rhs: one,
                        },
                        Some(span),
                    );
                    let le_max = self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Ule,
                            lhs: sz,
                            rhs: max_val,
                        },
                        Some(span),
                    );
                    let sz_m1 = self.emit(
                        cmp_ty,
                        Inst::BinOp {
                            op: BinOp::Sub,
                            lhs: sz,
                            rhs: one,
                        },
                        Some(span),
                    );
                    let masked = self.emit(
                        cmp_ty,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: sz,
                            rhs: sz_m1,
                        },
                        Some(span),
                    );
                    let is_pow2 = self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Eq,
                            lhs: masked,
                            rhs: zero,
                        },
                        Some(span),
                    );
                    let ok1 = self.emit(
                        SsaTypeTable::I1,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: ge_one,
                            rhs: le_max,
                        },
                        Some(span),
                    );
                    let ok = self.emit(
                        SsaTypeTable::I1,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: ok1,
                            rhs: is_pow2,
                        },
                        Some(span),
                    );
                    self.emit(
                        SsaTypeTable::I8,
                        Inst::ZExt {
                            val: ok,
                            to: SsaTypeTable::I8,
                        },
                        Some(span),
                    )
                };
                Some(RValue {
                    val: out,
                    c_ty: CTypeArena::BOOL,
                    ssa_ty: SsaTypeTable::I8,
                })
            }
            "__builtin_expect" if !args.is_empty() => {
                let v = self.lower_expr_rvalue(&args[0]);
                if let Some(exp) = args.get(1) {
                    let _ = self.lower_expr_rvalue(exp);
                }
                Some(v)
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

    fn lower_atomic_rmw(
        &mut self,
        op: AtomicRmwOp,
        args: &[Expr],
        res_c_ty: CTypeId,
        return_new: bool,
        scale_ptr: bool,
        span: &SourceSpan,
    ) -> RValue {
        if args.len() < 2 {
            let z = self.emit_const_int(SsaTypeTable::I32, 0, Some(span));
            return RValue {
                val: z,
                c_ty: CTypeArena::INT,
                ssa_ty: SsaTypeTable::I32,
            };
        }
        let ptr_rv = self.lower_expr_rvalue(&args[0]);
        let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
        let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
            CTypeKind::Ptr(p) => p,
            _ => res_c_ty,
        };
        let val_ssa = self.ml.lower_value_type(val_c_ty);
        let is_ptr_val = val_ssa == SsaTypeTable::PTR;
        let rmw_ssa = if is_ptr_val {
            self.ml.ptr_int_ty
        } else {
            val_ssa
        };
        let rhs_rv = self.lower_expr_rvalue(&args[1]);
        let mut rhs = if is_ptr_val {
            if rhs_rv.ssa_ty == SsaTypeTable::PTR {
                self.emit(
                    rmw_ssa,
                    Inst::PtrToInt {
                        val: rhs_rv.val,
                        to: rmw_ssa,
                    },
                    Some(&args[1].span),
                )
            } else {
                self.cast_int(
                    rhs_rv.val,
                    rhs_rv.ssa_ty,
                    rmw_ssa,
                    self.ml.c_is_signed(rhs_rv.c_ty),
                    Some(&args[1].span),
                )
            }
        } else {
            self.cast_to_ssa(rhs_rv, val_c_ty, rmw_ssa, Some(&args[1].span))
        };
        if scale_ptr
            && matches!(op, AtomicRmwOp::Add | AtomicRmwOp::Sub)
            && rhs_rv.ssa_ty != SsaTypeTable::PTR
        {
            if let CTypeKind::Ptr(elem) = self.ml.checked.types.get(val_c_ty).kind {
                let sz = self.ml.c_sizeof(elem);
                if sz > 1 {
                    let sz_val = self.emit_const_int(rmw_ssa, u128::from(sz), Some(span));
                    rhs = self.emit(
                        rmw_ssa,
                        Inst::BinOp {
                            op: BinOp::Mul,
                            lhs: rhs,
                            rhs: sz_val,
                        },
                        Some(span),
                    );
                }
            }
        }
        let ord = self.eval_ordering(args.get(2));
        let old = self.emit(
            rmw_ssa,
            Inst::AtomicRmw {
                op,
                ptr,
                val: rhs,
                ordering: ord,
            },
            Some(span),
        );
        let out_int = if return_new {
            let bop = match op {
                AtomicRmwOp::Add => Some(BinOp::Add),
                AtomicRmwOp::Sub => Some(BinOp::Sub),
                AtomicRmwOp::And => Some(BinOp::And),
                AtomicRmwOp::Or => Some(BinOp::Or),
                AtomicRmwOp::Xor => Some(BinOp::Xor),
                _ => None,
            };
            if let Some(op_bin) = bop {
                self.emit(
                    rmw_ssa,
                    Inst::BinOp {
                        op: op_bin,
                        lhs: old,
                        rhs,
                    },
                    Some(span),
                )
            } else {
                rhs
            }
        } else {
            old
        };
        let out = if is_ptr_val {
            self.emit(
                SsaTypeTable::PTR,
                Inst::IntToPtr {
                    val: out_int,
                    to: SsaTypeTable::PTR,
                },
                Some(span),
            )
        } else {
            out_int
        };
        RValue {
            val: out,
            c_ty: val_c_ty,
            ssa_ty: val_ssa,
        }
    }

    fn lower_atomic_nand(
        &mut self,
        args: &[Expr],
        res_c_ty: CTypeId,
        return_new: bool,
        span: &SourceSpan,
    ) -> RValue {
        if args.len() < 2 {
            let z = self.emit_const_int(SsaTypeTable::I32, 0, Some(span));
            return RValue {
                val: z,
                c_ty: CTypeArena::INT,
                ssa_ty: SsaTypeTable::I32,
            };
        }
        let ptr_rv = self.lower_expr_rvalue(&args[0]);
        let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
        let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
            CTypeKind::Ptr(p) => p,
            _ => res_c_ty,
        };
        let val_ssa = self.ml.lower_value_type(val_c_ty);
        let rmw_ssa = if self.ml.type_cache.is_int(val_ssa) {
            val_ssa
        } else {
            self.ml.ptr_int_ty
        };
        let rhs_rv = self.lower_expr_rvalue(&args[1]);
        let rhs = self.cast_to_ssa(rhs_rv, val_c_ty, rmw_ssa, Some(&args[1].span));
        let succ = self.eval_ordering(args.get(2));
        let fail = clamp_cmpxchg_failure(succ, succ);
        let align = self.ml.c_alignof(val_c_ty);

        let cur_slot = self.emit_entry_alloca(rmw_ssa, align);
        let new_slot = self.emit_entry_alloca(rmw_ssa, align);
        let init_val = self.emit(
            rmw_ssa,
            Inst::Load {
                ptr,
                ty: rmw_ssa,
                align,
                volatile: false,
                atomic: Some(AtomicOrdering::Relaxed),
            },
            Some(span),
        );
        self.emit(
            SsaTypeTable::VOID,
            Inst::Store {
                ptr: cur_slot,
                val: init_val,
                align,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        let loop_bb = self.new_block("atomic.nand.loop");
        let done_bb = self.new_block("atomic.nand.done");
        self.terminate(Term::Br(loop_bb));
        self.switch_to_block(loop_bb);
        let exp = self.emit(
            rmw_ssa,
            Inst::Load {
                ptr: cur_slot,
                ty: rmw_ssa,
                align,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        let and_v = self.emit(
            rmw_ssa,
            Inst::BinOp {
                op: BinOp::And,
                lhs: exp,
                rhs,
            },
            Some(span),
        );
        let nand_v = self.emit(
            rmw_ssa,
            Inst::UnaryOp {
                op: SsaUnaryOp::BitNot,
                operand: and_v,
            },
            Some(span),
        );
        self.emit(
            SsaTypeTable::VOID,
            Inst::Store {
                ptr: new_slot,
                val: nand_v,
                align,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        let pair_ty = self.ml.intern_type(SsaType::Struct {
            name: None,
            fields: vec![rmw_ssa, SsaTypeTable::I1],
            packed: false,
        });
        let pair = self.emit(
            pair_ty,
            Inst::CmpXchg {
                ptr,
                expected: exp,
                new_val: nand_v,
                success: succ,
                failure: fail,
            },
            Some(span),
        );
        let old_val = self.emit(
            rmw_ssa,
            Inst::ExtractValue {
                agg: pair,
                agg_ty: pair_ty,
                indices: vec![0],
            },
            Some(span),
        );
        let ok_i1 = self.emit(
            SsaTypeTable::I1,
            Inst::ExtractValue {
                agg: pair,
                agg_ty: pair_ty,
                indices: vec![1],
            },
            Some(span),
        );
        self.emit(
            SsaTypeTable::VOID,
            Inst::Store {
                ptr: cur_slot,
                val: old_val,
                align,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        self.terminate(Term::CondBr {
            cond: ok_i1,
            then_bb: done_bb,
            else_bb: loop_bb,
        });
        self.switch_to_block(done_bb);
        let out_slot = if return_new { new_slot } else { cur_slot };
        let res = self.emit(
            rmw_ssa,
            Inst::Load {
                ptr: out_slot,
                ty: rmw_ssa,
                align,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        RValue {
            val: res,
            c_ty: val_c_ty,
            ssa_ty: rmw_ssa,
        }
    }

    fn emit_bswap32(&mut self, v: ValueId, span: &SourceSpan) -> ValueId {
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

    fn emit_bswap64(&mut self, v: ValueId, span: &SourceSpan) -> ValueId {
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

    fn emit_popcount(
        &mut self,
        mut x: ValueId,
        ty: SsaTypeId,
        bits: u16,
        span: &SourceSpan,
    ) -> ValueId {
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

    fn emit_clz(&mut self, mut x: ValueId, ty: SsaTypeId, bits: u16, span: &SourceSpan) -> ValueId {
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

    fn emit_ctz(&mut self, x: ValueId, ty: SsaTypeId, bits: u16, span: &SourceSpan) -> ValueId {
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

    fn eval_ordering(&self, expr: Option<&Expr>) -> AtomicOrdering {
        let code = expr
            .and_then(|e| self.ml.eval_const_expr(e))
            .and_then(|v| v.as_i128())
            .unwrap_or(5);
        match code {
            0 => AtomicOrdering::Relaxed,
            1 | 2 => AtomicOrdering::Acquire,
            3 => AtomicOrdering::Release,
            4 => AtomicOrdering::AcqRel,
            _ => AtomicOrdering::SeqCst,
        }
    }
}

fn clamp_load_ordering(ord: AtomicOrdering) -> AtomicOrdering {
    match ord {
        AtomicOrdering::Release => AtomicOrdering::Acquire,
        AtomicOrdering::AcqRel => AtomicOrdering::Acquire,
        other => other,
    }
}

fn clamp_store_ordering(ord: AtomicOrdering) -> AtomicOrdering {
    match ord {
        AtomicOrdering::Acquire => AtomicOrdering::Release,
        AtomicOrdering::AcqRel => AtomicOrdering::Release,
        other => other,
    }
}

fn clamp_fence_ordering(ord: AtomicOrdering) -> AtomicOrdering {
    match ord {
        AtomicOrdering::Relaxed => AtomicOrdering::Acquire,
        other => other,
    }
}

fn clamp_cmpxchg_failure(succ: AtomicOrdering, fail: AtomicOrdering) -> AtomicOrdering {
    let base = match fail {
        AtomicOrdering::Release | AtomicOrdering::AcqRel => AtomicOrdering::Acquire,
        other => other,
    };
    match (succ, base) {
        (
            AtomicOrdering::Relaxed | AtomicOrdering::Release,
            AtomicOrdering::Acquire | AtomicOrdering::SeqCst,
        ) => AtomicOrdering::Relaxed,
        (AtomicOrdering::Acquire | AtomicOrdering::AcqRel, AtomicOrdering::SeqCst) => {
            AtomicOrdering::Acquire
        }
        _ => base,
    }
}

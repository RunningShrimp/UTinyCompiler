//! Atomic (`__atomic_*`, `__c11_atomic_*`, `__sync_*`), cmpxchg, and fence builtin lowering.

use crate::c_v2::Expr;
use crate::c_v2::lower::{FuncLower, RValue};
use crate::c_v2::span::CSpan;
use crate::c_v2::types::{CTypeArena, CTypeKind, TypeId as CTypeId};
use utiny_ir::ssa::{
    AtomicOrdering, AtomicRmwOp, BinOp, ICmpPred, Inst, SsaType, SsaTypeTable, Term,
    UnaryOp as SsaUnaryOp,
};

impl<'a, 'b> FuncLower<'a, 'b> {
    pub(super) fn try_lower_atomic_builtin(
        &mut self,
        name: &str,
        args: &[Expr],
        res_c_ty: CTypeId,
        span: &CSpan,
    ) -> Option<RValue> {
        let void_rv = |fl: &mut Self| fl.emit_builtin_void_rv(span);
        let name = crate::c_v2::sema::canonical_c11_atomic_name(name);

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
            _ => None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_cmpxchg_common(
        &mut self,
        ptr_expr: &Expr,
        exp_expr: &Expr,
        desired_expr: &Expr,
        desired_is_ptr: bool,
        succ_expr: Option<&Expr>,
        fail_expr: Option<&Expr>,
        span: &CSpan,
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

    fn lower_atomic_rmw(
        &mut self,
        op: AtomicRmwOp,
        args: &[Expr],
        res_c_ty: CTypeId,
        return_new: bool,
        scale_ptr: bool,
        span: &CSpan,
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
        span: &CSpan,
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

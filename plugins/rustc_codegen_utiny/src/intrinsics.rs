use rustc_abi::{BackendRepr, Primitive};
use rustc_middle::mir::Operand;
use rustc_middle::ty::{GenericArgs, Instance, Ty, TyCtxt, TyKind, TypingEnv};
use utiny_ir::ssa::{
    AtomicOrdering, AtomicRmwOp, BinOp, GepIndex, ICmpPred, Inst, SsaTypeTable, Term, TrapCode,
    ValueId,
};

use crate::lower::{FnCtx, PlaceAddr};
use crate::types::{int_type, is_valid_mem_align, mask_int, prim_is_signed};

/// Lowers a Rust compiler intrinsic call. Returns `true` if handled as an inline call
/// (caller should jump to `target` if `Some`), or `false` if the intrinsic already emitted
/// a diverging terminator (`abort`, `unreachable`).
pub fn lower_intrinsic<'a, 'tcx>(
    fx: &mut FnCtx<'a, 'tcx>,
    instance: Instance<'tcx>,
    name: &str,
    generic_args: GenericArgs<'tcx>,
    args: &[Operand<'tcx>],
    dest: PlaceAddr<'tcx>,
) -> bool {
    let tcx = fx.cx.tcx;
    match name {
        "abort" | "abort_immediate" => {
            fx.terminate_trap(TrapCode::ExplicitTrap);
            return false;
        }
        "unreachable" => {
            fx.terminate(Term::Unreachable);
            return false;
        }
        "cold_path"
        | "assume"
        | "assert_inhabited"
        | "assert_zero_valid"
        | "assert_mem_uninitialized_valid"
        | "forget"
        | "pref_align_of" => {
            if name == "pref_align_of" {
                let ty = generic_args.type_at(0);
                let val = fx.layout_of(ty).align.bytes() as u128;
                let c = fx.const_int(fx.usize_ty(), val);
                fx.store_scalar(dest, c);
            }
            return true;
        }
        "size_of" | "align_of" | "min_align_of" => {
            let ty = generic_args.type_at(0);
            let layout = fx.layout_of(ty);
            let val = if name == "size_of" {
                layout.size.bytes() as u128
            } else {
                layout.align.bytes() as u128
            };
            let c = fx.const_int(fx.usize_ty(), val);
            fx.store_scalar(dest, c);
            return true;
        }
        "size_of_val" | "align_of_val" | "min_align_of_val" => {
            let ptr_val = fx.eval_operand_to_place(&args[0]);
            let ty = generic_args.type_at(0);
            let val = compute_size_or_align_of_val(fx, ty, ptr_val, name == "size_of_val");
            fx.store_scalar(dest, val);
            return true;
        }
        "needs_drop" => {
            let ty = generic_args.type_at(0);
            let needs = ty.needs_drop(tcx, TypingEnv::fully_monomorphized());
            let c = fx.const_bool(needs);
            fx.store_scalar(dest, c);
            return true;
        }
        "variant_count" => {
            let ty = generic_args.type_at(0);
            let count = match ty.kind() {
                rustc_middle::ty::TyKind::Adt(def, _) if def.is_enum() => def.variants().len(),
                _ => 1,
            };
            let c = fx.const_int(fx.usize_ty(), count as u128);
            fx.store_scalar(dest, c);
            return true;
        }
        "likely" | "unlikely" | "black_box" => {
            let src = fx.eval_operand_to_place(&args[0]);
            fx.copy_place(dest, src);
            return true;
        }
        "select_unpredictable" => {
            let cond = fx.eval_operand_scalar(&args[0]);
            let a = fx.eval_operand_to_place(&args[1]);
            let b = fx.eval_operand_to_place(&args[2]);
            let cond_i1 = fx.coerce_to_i1(cond);
            if dest.layout.size.bytes() == 0 {
                return true;
            }
            if let Some(ty) = fx.try_scalar_ssa_ty(dest.layout) {
                let va = fx.load_scalar(a, ty);
                let vb = fx.load_scalar(b, ty);
                let sel = fx.emit(
                    ty,
                    Inst::Select {
                        cond: cond_i1,
                        then_val: va,
                        else_val: vb,
                    },
                );
                fx.store_scalar(dest, sel);
            } else {
                let sel_ptr = fx.emit(
                    SsaTypeTable::PTR,
                    Inst::Select {
                        cond: cond_i1,
                        then_val: a.ptr,
                        else_val: b.ptr,
                    },
                );
                let len = fx.const_int(fx.usize_ty(), dest.layout.size.bytes() as u128);
                fx.emit_void(Inst::Memcpy {
                    dst: dest.ptr,
                    src: sel_ptr,
                    len,
                    volatile: false,
                    allow_overlap: true,
                });
            }
            return true;
        }
        "is_val_statically_known" => {
            let c = fx.const_bool(false);
            fx.store_scalar(dest, c);
            return true;
        }
        "ub_checks" => {
            let c = fx.const_bool(tcx.sess.ub_checks());
            fx.store_scalar(dest, c);
            return true;
        }
        "contract_checks" => {
            let c = fx.const_bool(tcx.sess.contract_checks());
            fx.store_scalar(dest, c);
            return true;
        }
        "transmute" | "transmute_unchecked" => {
            let src = fx.eval_operand_to_place(&args[0]);
            let copy_len = src.layout.size.bytes().min(dest.layout.size.bytes());
            if copy_len > 0 {
                let len = fx.const_int(fx.usize_ty(), copy_len as u128);
                fx.emit_void(Inst::Memcpy {
                    dst: dest.ptr,
                    src: src.ptr,
                    len,
                    volatile: false,
                    allow_overlap: true,
                });
            }
            return true;
        }
        "copy_nonoverlapping" | "copy" => {
            let src = fx.eval_operand_scalar(&args[0]);
            let dst = fx.eval_operand_scalar(&args[1]);
            let count = fx.eval_operand_scalar(&args[2]);
            let elem_ty = generic_args.type_at(0);
            let elem_size = fx.layout_of(elem_ty).size.bytes();
            if elem_size > 0 {
                let bytes = fx.mul_usize(count, elem_size);
                fx.emit_void(Inst::Memcpy {
                    dst,
                    src,
                    len: bytes,
                    volatile: false,
                    allow_overlap: name == "copy",
                });
            }
            return true;
        }
        "typed_swap_nonoverlapping" => {
            let x = fx.eval_operand_scalar(&args[0]);
            let y = fx.eval_operand_scalar(&args[1]);
            let elem_ty = generic_args.type_at(0);
            let size = fx.layout_of(elem_ty).size.bytes();
            if size > 0 {
                let align = is_valid_mem_align(fx.layout_of(elem_ty).align.bytes());
                let tmp = fx.alloc_temp_bytes(size, align);
                let len = fx.const_int(fx.usize_ty(), size as u128);
                fx.emit_void(Inst::Memcpy {
                    dst: tmp,
                    src: x,
                    len,
                    volatile: false,
                    allow_overlap: false,
                });
                fx.emit_void(Inst::Memcpy {
                    dst: x,
                    src: y,
                    len,
                    volatile: false,
                    allow_overlap: false,
                });
                fx.emit_void(Inst::Memcpy {
                    dst: y,
                    src: tmp,
                    len,
                    volatile: false,
                    allow_overlap: false,
                });
            }
            return true;
        }
        "write_bytes" => {
            let dst = fx.eval_operand_scalar(&args[0]);
            let val = fx.eval_operand_scalar(&args[1]);
            let count = fx.eval_operand_scalar(&args[2]);
            let elem_ty = generic_args.type_at(0);
            let elem_size = fx.layout_of(elem_ty).size.bytes();
            if elem_size > 0 {
                let bytes = fx.mul_usize(count, elem_size);
                fx.emit_void(Inst::Memset {
                    dst,
                    val,
                    len: bytes,
                    volatile: false,
                });
            }
            return true;
        }
        "volatile_load" | "unaligned_volatile_load" => {
            let ptr = fx.eval_operand_scalar(&args[0]);
            let size = dest.layout.size.bytes();
            if size > 0 {
                if let Some(ty) = fx.try_scalar_ssa_ty(dest.layout) {
                    let align = if name == "unaligned_volatile_load" {
                        1
                    } else {
                        is_valid_mem_align(dest.layout.align.bytes())
                    };
                    let val = fx.load_raw(ptr, ty, align, true, None);
                    fx.store_scalar(dest, val);
                } else {
                    let len = fx.const_int(fx.usize_ty(), size as u128);
                    fx.emit_void(Inst::Memcpy {
                        dst: dest.ptr,
                        src: ptr,
                        len,
                        volatile: true,
                        allow_overlap: false,
                    });
                }
            }
            return true;
        }
        "volatile_store" | "unaligned_volatile_store" | "nontemporal_store" => {
            let ptr = fx.eval_operand_scalar(&args[0]);
            let val_place = fx.eval_operand_to_place(&args[1]);
            let size = val_place.layout.size.bytes();
            if size > 0 {
                if let Some(ty) = fx.try_scalar_ssa_ty(val_place.layout) {
                    let v = fx.load_scalar(val_place, ty);
                    let align = if name == "unaligned_volatile_store" {
                        1
                    } else {
                        is_valid_mem_align(val_place.layout.align.bytes())
                    };
                    let volatile = name != "nontemporal_store";
                    fx.store_raw(ptr, v, ty, align, volatile, None);
                } else {
                    let len = fx.const_int(fx.usize_ty(), size as u128);
                    fx.emit_void(Inst::Memcpy {
                        dst: ptr,
                        src: val_place.ptr,
                        len,
                        volatile: name != "nontemporal_store",
                        allow_overlap: false,
                    });
                }
            }
            return true;
        }
        "volatile_copy_nonoverlapping_memory" | "volatile_copy_memory" => {
            let dst = fx.eval_operand_scalar(&args[0]);
            let src = fx.eval_operand_scalar(&args[1]);
            let count = fx.eval_operand_scalar(&args[2]);
            let elem_ty = generic_args.type_at(0);
            let elem_size = fx.layout_of(elem_ty).size.bytes();
            if elem_size > 0 {
                let bytes = fx.mul_usize(count, elem_size);
                fx.emit_void(Inst::Memcpy {
                    dst,
                    src,
                    len: bytes,
                    volatile: true,
                    allow_overlap: name == "volatile_copy_memory",
                });
            }
            return true;
        }
        "volatile_set_memory" => {
            let dst = fx.eval_operand_scalar(&args[0]);
            let val = fx.eval_operand_scalar(&args[1]);
            let count = fx.eval_operand_scalar(&args[2]);
            let elem_ty = generic_args.type_at(0);
            let elem_size = fx.layout_of(elem_ty).size.bytes();
            if elem_size > 0 {
                let bytes = fx.mul_usize(count, elem_size);
                fx.emit_void(Inst::Memset {
                    dst,
                    val,
                    len: bytes,
                    volatile: true,
                });
            }
            return true;
        }
        "offset" | "arith_offset" => {
            let base = fx.eval_operand_scalar(&args[0]);
            let count = fx.eval_operand_scalar(&args[1]);
            let ptr_ty = fx.operand_layout(&args[0]).ty;
            let pointee = ptr_ty
                .builtin_deref(true)
                .unwrap_or_else(|| generic_args.type_at(0));
            let elem_size = fx.layout_of(pointee).size.bytes();
            let res = if elem_size == 0 {
                base
            } else {
                let off_bytes = fx.mul_isize(count, elem_size as i64);
                fx.emit(
                    SsaTypeTable::PTR,
                    Inst::Gep {
                        base,
                        base_ty: SsaTypeTable::I8,
                        indices: vec![GepIndex::Elem(off_bytes)],
                    },
                )
            };
            fx.store_scalar(dest, res);
            return true;
        }
        "ptr_offset_from" | "ptr_offset_from_unsigned" => {
            let p1 = fx.eval_operand_scalar(&args[0]);
            let p2 = fx.eval_operand_scalar(&args[1]);
            let u_ty = fx.usize_ty();
            let a = fx.emit(u_ty, Inst::PtrToInt { val: p1, to: u_ty });
            let b = fx.emit(u_ty, Inst::PtrToInt { val: p2, to: u_ty });
            let diff = fx.emit(
                u_ty,
                Inst::BinOp {
                    op: BinOp::Sub,
                    lhs: a,
                    rhs: b,
                },
            );
            let elem_ty = generic_args.type_at(0);
            let elem_size = fx.layout_of(elem_ty).size.bytes();
            let res = if elem_size <= 1 {
                diff
            } else {
                let div = fx.const_int(u_ty, elem_size as u128);
                fx.emit(
                    u_ty,
                    Inst::BinOp {
                        op: if name == "ptr_offset_from" {
                            BinOp::SDiv
                        } else {
                            BinOp::UDiv
                        },
                        lhs: diff,
                        rhs: div,
                    },
                )
            };
            fx.store_scalar(dest, res);
            return true;
        }
        "ptr_metadata" => {
            let src = fx.eval_operand_to_place(&args[0]);
            if dest.layout.size.bytes() > 0 {
                let (_, meta) = fx.load_fat_ptr(src);
                fx.store_scalar(dest, meta);
            }
            return true;
        }
        "aggregate_raw_ptr" => {
            let data = fx.eval_operand_scalar(&args[0]);
            let meta_place = fx.eval_operand_to_place(&args[1]);
            if meta_place.layout.size.bytes() == 0 {
                fx.store_scalar(dest, data);
            } else {
                let meta_ty = fx
                    .try_scalar_ssa_ty(meta_place.layout)
                    .unwrap_or(fx.usize_ty());
                let meta = fx.load_scalar(meta_place, meta_ty);
                fx.store_pair(dest, data, SsaTypeTable::PTR, meta, meta_ty);
            }
            return true;
        }
        "ptr_mask" => {
            let ptr = fx.eval_operand_scalar(&args[0]);
            let mask = fx.eval_operand_scalar(&args[1]);
            let u_ty = fx.usize_ty();
            let p_int = fx.emit(u_ty, Inst::PtrToInt { val: ptr, to: u_ty });
            let masked = fx.emit(
                u_ty,
                Inst::BinOp {
                    op: BinOp::And,
                    lhs: p_int,
                    rhs: mask,
                },
            );
            let res = fx.emit(
                SsaTypeTable::PTR,
                Inst::IntToPtr {
                    val: masked,
                    to: SsaTypeTable::PTR,
                },
            );
            fx.store_scalar(dest, res);
            return true;
        }
        "compare_bytes" => {
            let a = fx.eval_operand_scalar(&args[0]);
            let b = fx.eval_operand_scalar(&args[1]);
            let n = fx.eval_operand_scalar(&args[2]);
            let fid = fx.cx.get_or_declare_raw_fn(
                "memcmp",
                vec![SsaTypeTable::PTR, SsaTypeTable::PTR, fx.usize_ty()],
                SsaTypeTable::I32,
                false,
            );
            let cmp = fx.emit(
                SsaTypeTable::I32,
                Inst::Call {
                    callee: fid,
                    args: vec![a, b, n],
                },
            );
            fx.store_scalar(dest, cmp);
            return true;
        }
        "raw_eq" => {
            let a = fx.eval_operand_scalar(&args[0]);
            let b = fx.eval_operand_scalar(&args[1]);
            let ty = generic_args.type_at(0);
            let size = fx.layout_of(ty).size.bytes();
            let eq = if size == 0 {
                fx.const_bool(true)
            } else {
                let fid = fx.cx.get_or_declare_raw_fn(
                    "memcmp",
                    vec![SsaTypeTable::PTR, SsaTypeTable::PTR, fx.usize_ty()],
                    SsaTypeTable::I32,
                    false,
                );
                let n = fx.const_int(fx.usize_ty(), size as u128);
                let cmp = fx.emit(
                    SsaTypeTable::I32,
                    Inst::Call {
                        callee: fid,
                        args: vec![a, b, n],
                    },
                );
                let zero = fx.const_int(SsaTypeTable::I32, 0);
                fx.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Eq,
                        lhs: cmp,
                        rhs: zero,
                    },
                )
            };
            fx.store_scalar(dest, eq);
            return true;
        }
        "wrapping_add" | "wrapping_sub" | "wrapping_mul" | "unchecked_add" | "unchecked_sub"
        | "unchecked_mul" | "unchecked_div" | "unchecked_rem" | "unchecked_shl"
        | "unchecked_shr" | "exact_div" | "disjoint_bitor" => {
            let lhs = fx.eval_operand_scalar(&args[0]);
            let rhs = fx.eval_operand_scalar(&args[1]);
            let layout = fx.operand_layout(&args[0]);
            let (bits, is_signed) = int_layout_info(layout);
            let ty = int_type(&mut fx.cx.module, bits);
            let res = match name {
                "wrapping_add" | "unchecked_add" => fx.emit(
                    ty,
                    Inst::BinOp {
                        op: BinOp::Add,
                        lhs,
                        rhs,
                    },
                ),
                "wrapping_sub" | "unchecked_sub" => fx.emit(
                    ty,
                    Inst::BinOp {
                        op: BinOp::Sub,
                        lhs,
                        rhs,
                    },
                ),
                "wrapping_mul" | "unchecked_mul" => fx.emit(
                    ty,
                    Inst::BinOp {
                        op: BinOp::Mul,
                        lhs,
                        rhs,
                    },
                ),
                "unchecked_div" | "exact_div" => fx.emit(
                    ty,
                    Inst::BinOp {
                        op: if is_signed { BinOp::SDiv } else { BinOp::UDiv },
                        lhs,
                        rhs,
                    },
                ),
                "unchecked_rem" => fx.emit(
                    ty,
                    Inst::BinOp {
                        op: if is_signed { BinOp::SRem } else { BinOp::URem },
                        lhs,
                        rhs,
                    },
                ),
                "unchecked_shl" => {
                    let s = fx.coerce_int(rhs, bits, false);
                    let m = fx.const_int(ty, (bits - 1) as u128);
                    let sm = fx.emit(
                        ty,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: s,
                            rhs: m,
                        },
                    );
                    fx.emit(
                        ty,
                        Inst::BinOp {
                            op: BinOp::Shl,
                            lhs,
                            rhs: sm,
                        },
                    )
                }
                "unchecked_shr" => {
                    let s = fx.coerce_int(rhs, bits, false);
                    let m = fx.const_int(ty, (bits - 1) as u128);
                    let sm = fx.emit(
                        ty,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: s,
                            rhs: m,
                        },
                    );
                    fx.emit(
                        ty,
                        Inst::BinOp {
                            op: if is_signed { BinOp::AShr } else { BinOp::LShr },
                            lhs,
                            rhs: sm,
                        },
                    )
                }
                "disjoint_bitor" => fx.emit(
                    ty,
                    Inst::BinOp {
                        op: BinOp::Or,
                        lhs,
                        rhs,
                    },
                ),
                _ => unreachable!(),
            };
            fx.store_scalar(dest, res);
            return true;
        }
        "add_with_overflow" | "sub_with_overflow" | "mul_with_overflow" => {
            let lhs = fx.eval_operand_scalar(&args[0]);
            let rhs = fx.eval_operand_scalar(&args[1]);
            let layout = fx.operand_layout(&args[0]);
            let (bits, is_signed) = int_layout_info(layout);
            let op = match name {
                "add_with_overflow" => BinOp::Add,
                "sub_with_overflow" => BinOp::Sub,
                _ => BinOp::Mul,
            };
            let (val, ovf) = fx.emit_binop_with_overflow(op, lhs, rhs, bits, is_signed);
            let val_ty = int_type(&mut fx.cx.module, bits);
            fx.store_pair(dest, val, val_ty, ovf, SsaTypeTable::I1);
            return true;
        }
        "carrying_mul_add" => {
            let a = fx.eval_operand_scalar(&args[0]);
            let b = fx.eval_operand_scalar(&args[1]);
            let c = fx.eval_operand_scalar(&args[2]);
            let d = fx.eval_operand_scalar(&args[3]);
            let layout = fx.operand_layout(&args[0]);
            let (bits, is_signed) = int_layout_info(layout);
            if bits <= 64 {
                let wide_bits = bits * 2;
                let wide_ty = int_type(&mut fx.cx.module, wide_bits);
                let narrow_ty = int_type(&mut fx.cx.module, bits);
                let wa = fx.coerce_int(a, wide_bits, is_signed);
                let wb = fx.coerce_int(b, wide_bits, is_signed);
                let wc = fx.coerce_int(c, wide_bits, is_signed);
                let wd = fx.coerce_int(d, wide_bits, is_signed);
                let prod = fx.emit(
                    wide_ty,
                    Inst::BinOp {
                        op: BinOp::Mul,
                        lhs: wa,
                        rhs: wb,
                    },
                );
                let sum1 = fx.emit(
                    wide_ty,
                    Inst::BinOp {
                        op: BinOp::Add,
                        lhs: prod,
                        rhs: wc,
                    },
                );
                let sum2 = fx.emit(
                    wide_ty,
                    Inst::BinOp {
                        op: BinOp::Add,
                        lhs: sum1,
                        rhs: wd,
                    },
                );
                let lo = fx.emit(
                    narrow_ty,
                    Inst::Trunc {
                        val: sum2,
                        to: narrow_ty,
                    },
                );
                let sh = fx.const_int(wide_ty, bits as u128);
                let hi_w = fx.emit(
                    wide_ty,
                    Inst::BinOp {
                        op: if is_signed { BinOp::AShr } else { BinOp::LShr },
                        lhs: sum2,
                        rhs: sh,
                    },
                );
                let hi = fx.emit(
                    narrow_ty,
                    Inst::Trunc {
                        val: hi_w,
                        to: narrow_ty,
                    },
                );
                fx.store_pair(dest, lo, narrow_ty, hi, narrow_ty);
                return true;
            }
            if bits == 128 {
                let t128 = int_type(&mut fx.cx.module, 128);
                let mask64 = fx.const_int(t128, u64::MAX as u128);
                let sh64 = fx.const_int(t128, 64);
                let a_lo = fx.emit(
                    t128,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: a,
                        rhs: mask64,
                    },
                );
                let a_hi = fx.emit(
                    t128,
                    Inst::BinOp {
                        op: BinOp::LShr,
                        lhs: a,
                        rhs: sh64,
                    },
                );
                let b_lo = fx.emit(
                    t128,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: b,
                        rhs: mask64,
                    },
                );
                let b_hi = fx.emit(
                    t128,
                    Inst::BinOp {
                        op: BinOp::LShr,
                        lhs: b,
                        rhs: sh64,
                    },
                );
                let p0 = fx.emit(
                    t128,
                    Inst::BinOp {
                        op: BinOp::Mul,
                        lhs: a_lo,
                        rhs: b_lo,
                    },
                );
                let p1 = fx.emit(
                    t128,
                    Inst::BinOp {
                        op: BinOp::Mul,
                        lhs: a_lo,
                        rhs: b_hi,
                    },
                );
                let p2 = fx.emit(
                    t128,
                    Inst::BinOp {
                        op: BinOp::Mul,
                        lhs: a_hi,
                        rhs: b_lo,
                    },
                );
                let p3 = fx.emit(
                    t128,
                    Inst::BinOp {
                        op: BinOp::Mul,
                        lhs: a_hi,
                        rhs: b_hi,
                    },
                );
                let p0_hi = fx.emit(
                    t128,
                    Inst::BinOp {
                        op: BinOp::LShr,
                        lhs: p0,
                        rhs: sh64,
                    },
                );
                let p0_lo = fx.emit(
                    t128,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: p0,
                        rhs: mask64,
                    },
                );
                let p1_hi = fx.emit(
                    t128,
                    Inst::BinOp {
                        op: BinOp::LShr,
                        lhs: p1,
                        rhs: sh64,
                    },
                );
                let p1_lo = fx.emit(
                    t128,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: p1,
                        rhs: mask64,
                    },
                );
                let p2_hi = fx.emit(
                    t128,
                    Inst::BinOp {
                        op: BinOp::LShr,
                        lhs: p2,
                        rhs: sh64,
                    },
                );
                let p2_lo = fx.emit(
                    t128,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: p2,
                        rhs: mask64,
                    },
                );
                let mid1 = fx.emit(
                    t128,
                    Inst::BinOp {
                        op: BinOp::Add,
                        lhs: p0_hi,
                        rhs: p1_lo,
                    },
                );
                let mid = fx.emit(
                    t128,
                    Inst::BinOp {
                        op: BinOp::Add,
                        lhs: mid1,
                        rhs: p2_lo,
                    },
                );
                let mid_lo = fx.emit(
                    t128,
                    Inst::BinOp {
                        op: BinOp::Shl,
                        lhs: mid,
                        rhs: sh64,
                    },
                );
                let mid_hi = fx.emit(
                    t128,
                    Inst::BinOp {
                        op: BinOp::LShr,
                        lhs: mid,
                        rhs: sh64,
                    },
                );
                let prod_lo = fx.emit(
                    t128,
                    Inst::BinOp {
                        op: BinOp::Or,
                        lhs: mid_lo,
                        rhs: p0_lo,
                    },
                );
                let h1 = fx.emit(
                    t128,
                    Inst::BinOp {
                        op: BinOp::Add,
                        lhs: p3,
                        rhs: p1_hi,
                    },
                );
                let h2 = fx.emit(
                    t128,
                    Inst::BinOp {
                        op: BinOp::Add,
                        lhs: h1,
                        rhs: p2_hi,
                    },
                );
                let mut prod_hi = fx.emit(
                    t128,
                    Inst::BinOp {
                        op: BinOp::Add,
                        lhs: h2,
                        rhs: mid_hi,
                    },
                );
                let zero = fx.const_int(t128, 0);
                if is_signed {
                    let a_neg = fx.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Slt,
                            lhs: a,
                            rhs: zero,
                        },
                    );
                    let a_adj = fx.emit(
                        t128,
                        Inst::Select {
                            cond: a_neg,
                            then_val: b,
                            else_val: zero,
                        },
                    );
                    prod_hi = fx.emit(
                        t128,
                        Inst::BinOp {
                            op: BinOp::Sub,
                            lhs: prod_hi,
                            rhs: a_adj,
                        },
                    );
                    let b_neg = fx.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Slt,
                            lhs: b,
                            rhs: zero,
                        },
                    );
                    let b_adj = fx.emit(
                        t128,
                        Inst::Select {
                            cond: b_neg,
                            then_val: a,
                            else_val: zero,
                        },
                    );
                    prod_hi = fx.emit(
                        t128,
                        Inst::BinOp {
                            op: BinOp::Sub,
                            lhs: prod_hi,
                            rhs: b_adj,
                        },
                    );
                }
                let lo1 = fx.emit(
                    t128,
                    Inst::BinOp {
                        op: BinOp::Add,
                        lhs: prod_lo,
                        rhs: c,
                    },
                );
                let c1_b = fx.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ult,
                        lhs: lo1,
                        rhs: prod_lo,
                    },
                );
                let c1 = fx.emit(
                    t128,
                    Inst::ZExt {
                        val: c1_b,
                        to: t128,
                    },
                );
                let lo = fx.emit(
                    t128,
                    Inst::BinOp {
                        op: BinOp::Add,
                        lhs: lo1,
                        rhs: d,
                    },
                );
                let c2_b = fx.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ult,
                        lhs: lo,
                        rhs: lo1,
                    },
                );
                let c2 = fx.emit(
                    t128,
                    Inst::ZExt {
                        val: c2_b,
                        to: t128,
                    },
                );
                let hi1 = fx.emit(
                    t128,
                    Inst::BinOp {
                        op: BinOp::Add,
                        lhs: prod_hi,
                        rhs: c1,
                    },
                );
                let mut hi = fx.emit(
                    t128,
                    Inst::BinOp {
                        op: BinOp::Add,
                        lhs: hi1,
                        rhs: c2,
                    },
                );
                if is_signed {
                    let sh127 = fx.const_int(t128, 127);
                    let c_sgn = fx.emit(
                        t128,
                        Inst::BinOp {
                            op: BinOp::AShr,
                            lhs: c,
                            rhs: sh127,
                        },
                    );
                    let d_sgn = fx.emit(
                        t128,
                        Inst::BinOp {
                            op: BinOp::AShr,
                            lhs: d,
                            rhs: sh127,
                        },
                    );
                    hi = fx.emit(
                        t128,
                        Inst::BinOp {
                            op: BinOp::Add,
                            lhs: hi,
                            rhs: c_sgn,
                        },
                    );
                    hi = fx.emit(
                        t128,
                        Inst::BinOp {
                            op: BinOp::Add,
                            lhs: hi,
                            rhs: d_sgn,
                        },
                    );
                }
                fx.store_pair(dest, lo, t128, hi, t128);
                return true;
            }
            tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: unsupported carrying_mul_add width {bits}"
            ));
        }
        "saturating_add" | "saturating_sub" => {
            let lhs = fx.eval_operand_scalar(&args[0]);
            let rhs = fx.eval_operand_scalar(&args[1]);
            let layout = fx.operand_layout(&args[0]);
            let (bits, is_signed) = int_layout_info(layout);
            let ty = int_type(&mut fx.cx.module, bits);
            let op = if name == "saturating_add" {
                BinOp::Add
            } else {
                BinOp::Sub
            };
            let (res, ovf) = fx.emit_binop_with_overflow(op, lhs, rhs, bits, is_signed);
            let sat_val = if !is_signed {
                if name == "saturating_add" {
                    fx.const_int(ty, mask_int(bits, u128::MAX))
                } else {
                    fx.const_int(ty, 0)
                }
            } else {
                let sign_max = (1u128 << (bits - 1)) - 1;
                let sign_min = 1u128 << (bits - 1);
                let max_v = fx.const_int(ty, sign_max);
                let min_v = fx.const_int(ty, sign_min);
                let zero = fx.const_int(ty, 0);
                let lhs_neg = fx.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Slt,
                        lhs,
                        rhs: zero,
                    },
                );
                fx.emit(
                    ty,
                    Inst::Select {
                        cond: lhs_neg,
                        then_val: min_v,
                        else_val: max_v,
                    },
                )
            };
            let final_v = fx.emit(
                ty,
                Inst::Select {
                    cond: ovf,
                    then_val: sat_val,
                    else_val: res,
                },
            );
            fx.store_scalar(dest, final_v);
            return true;
        }
        "ctlz" | "ctlz_nonzero" | "cttz" | "cttz_nonzero" | "ctpop" | "bswap" | "bitreverse" => {
            let src = fx.eval_operand_scalar(&args[0]);
            let layout = fx.operand_layout(&args[0]);
            let (bits, _) = int_layout_info(layout);
            let res = lower_bit_intrinsic(fx, name, src, bits);
            let out_ty = fx
                .try_scalar_ssa_ty(dest.layout)
                .unwrap_or_else(|| int_type(&mut fx.cx.module, bits));
            let res_bits = fx.cx.module.types().int_bits(out_ty).unwrap_or(bits);
            let coerced = fx.coerce_int(res, res_bits, false);
            fx.store_scalar(dest, coerced);
            return true;
        }
        "rotate_left" | "rotate_right" => {
            let val = fx.eval_operand_scalar(&args[0]);
            let shift = fx.eval_operand_scalar(&args[1]);
            let layout = fx.operand_layout(&args[0]);
            let (bits, _) = int_layout_info(layout);
            let ty = int_type(&mut fx.cx.module, bits);
            let sh = fx.coerce_int(shift, bits, false);
            let mask = fx.const_int(ty, (bits - 1) as u128);
            let s1 = fx.emit(
                ty,
                Inst::BinOp {
                    op: BinOp::And,
                    lhs: sh,
                    rhs: mask,
                },
            );
            let zero = fx.const_int(ty, 0);
            let neg_s = fx.emit(
                ty,
                Inst::BinOp {
                    op: BinOp::Sub,
                    lhs: zero,
                    rhs: s1,
                },
            );
            let s2 = fx.emit(
                ty,
                Inst::BinOp {
                    op: BinOp::And,
                    lhs: neg_s,
                    rhs: mask,
                },
            );
            let (op1, op2) = if name == "rotate_left" {
                (BinOp::Shl, BinOp::LShr)
            } else {
                (BinOp::LShr, BinOp::Shl)
            };
            let p1 = fx.emit(
                ty,
                Inst::BinOp {
                    op: op1,
                    lhs: val,
                    rhs: s1,
                },
            );
            let p2 = fx.emit(
                ty,
                Inst::BinOp {
                    op: op2,
                    lhs: val,
                    rhs: s2,
                },
            );
            let res = fx.emit(
                ty,
                Inst::BinOp {
                    op: BinOp::Or,
                    lhs: p1,
                    rhs: p2,
                },
            );
            fx.store_scalar(dest, res);
            return true;
        }
        "unchecked_funnel_shl" | "unchecked_funnel_shr" => {
            let a = fx.eval_operand_scalar(&args[0]);
            let b = fx.eval_operand_scalar(&args[1]);
            let shift_raw = fx.eval_operand_scalar(&args[2]);
            let layout = fx.operand_layout(&args[0]);
            let (bits, _) = int_layout_info(layout);
            let ty = int_type(&mut fx.cx.module, bits);
            let s = fx.coerce_int(shift_raw, bits, false);
            let zero = fx.const_int(ty, 0);
            let is_zero = fx.emit(
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred: ICmpPred::Eq,
                    lhs: s,
                    rhs: zero,
                },
            );
            let bits_val = fx.const_int(ty, u128::from(bits));
            let inv_s = fx.emit(
                ty,
                Inst::BinOp {
                    op: BinOp::Sub,
                    lhs: bits_val,
                    rhs: s,
                },
            );
            let (combined, zero_res) = if name == "unchecked_funnel_shl" {
                let hi = fx.emit(
                    ty,
                    Inst::BinOp {
                        op: BinOp::Shl,
                        lhs: a,
                        rhs: s,
                    },
                );
                let lo = fx.emit(
                    ty,
                    Inst::BinOp {
                        op: BinOp::LShr,
                        lhs: b,
                        rhs: inv_s,
                    },
                );
                (
                    fx.emit(
                        ty,
                        Inst::BinOp {
                            op: BinOp::Or,
                            lhs: hi,
                            rhs: lo,
                        },
                    ),
                    a,
                )
            } else {
                let lo = fx.emit(
                    ty,
                    Inst::BinOp {
                        op: BinOp::LShr,
                        lhs: b,
                        rhs: s,
                    },
                );
                let hi = fx.emit(
                    ty,
                    Inst::BinOp {
                        op: BinOp::Shl,
                        lhs: a,
                        rhs: inv_s,
                    },
                );
                (
                    fx.emit(
                        ty,
                        Inst::BinOp {
                            op: BinOp::Or,
                            lhs: lo,
                            rhs: hi,
                        },
                    ),
                    b,
                )
            };
            let res = fx.emit(
                ty,
                Inst::Select {
                    cond: is_zero,
                    then_val: zero_res,
                    else_val: combined,
                },
            );
            fx.store_scalar(dest, res);
            return true;
        }
        "integer_min" | "integer_max" => {
            let lhs = fx.eval_operand_scalar(&args[0]);
            let rhs = fx.eval_operand_scalar(&args[1]);
            let layout = fx.operand_layout(&args[0]);
            let (bits, is_signed) = int_layout_info(layout);
            let ty = int_type(&mut fx.cx.module, bits);
            let pred = match (name, is_signed) {
                ("integer_min", true) => ICmpPred::Slt,
                ("integer_min", false) => ICmpPred::Ult,
                ("integer_max", true) => ICmpPred::Sgt,
                _ => ICmpPred::Ugt,
            };
            let cmp = fx.emit(SsaTypeTable::I1, Inst::ICmp { pred, lhs, rhs });
            let res = fx.emit(
                ty,
                Inst::Select {
                    cond: cmp,
                    then_val: lhs,
                    else_val: rhs,
                },
            );
            fx.store_scalar(dest, res);
            return true;
        }
        "three_way_compare" => {
            let lhs = fx.eval_operand_scalar(&args[0]);
            let rhs = fx.eval_operand_scalar(&args[1]);
            let layout = fx.operand_layout(&args[0]);
            let (_, is_signed) = int_layout_info(layout);
            let res = fx.emit_three_way_cmp(lhs, rhs, is_signed);
            fx.store_scalar(dest, res);
            return true;
        }
        "discriminant_value" => {
            let ptr = fx.eval_operand_scalar(&args[0]);
            let ty = generic_args.type_at(0);
            let layout = fx.layout_of(ty);
            let place = PlaceAddr {
                ptr,
                layout,
                align: is_valid_mem_align(layout.align.bytes()),
                meta: None,
            };
            let discr = fx.read_discriminant(place, dest.layout);
            fx.store_scalar(dest, discr);
            return true;
        }
        "caller_location" => {
            let loc = fx.caller_location();
            fx.store_scalar(dest, loc);
            return true;
        }
        "type_id" => {
            let ty = generic_args.type_at(0);
            let id = tcx.type_id_hash(ty);
            let bits = dest.layout.size.bits() as u16;
            let ty_id = int_type(&mut fx.cx.module, bits);
            let val = fx.const_int(ty_id, id.as_u128());
            fx.store_scalar(dest, val);
            return true;
        }
        "type_name" => {
            let ty = generic_args.type_at(0);
            let name_str = format!("{ty}");
            let (ptr, len) = fx.const_str_slice(&name_str);
            fx.store_pair(dest, ptr, SsaTypeTable::PTR, len, fx.usize_ty());
            return true;
        }
        "vtable_size" | "vtable_align" => {
            let vtable_ptr = fx.eval_operand_scalar(&args[0]);
            let slot_idx = if name == "vtable_size" { 1u64 } else { 2u64 };
            let off = fx.const_int(fx.usize_ty(), (slot_idx * fx.cx.ptr_bytes) as u128);
            let slot_p = fx.emit(
                SsaTypeTable::PTR,
                Inst::Gep {
                    base: vtable_ptr,
                    base_ty: SsaTypeTable::I8,
                    indices: vec![GepIndex::Elem(off)],
                },
            );
            let u_ty = fx.usize_ty();
            let val = fx.load_raw(slot_p, u_ty, fx.cx.ptr_bytes as u32, false, None);
            fx.store_scalar(dest, val);
            return true;
        }
        "atomic_load"
        | "atomic_store"
        | "atomic_xchg"
        | "atomic_cxchg"
        | "atomic_cxchgweak"
        | "atomic_xadd"
        | "atomic_xsub"
        | "atomic_and"
        | "atomic_or"
        | "atomic_xor"
        | "atomic_max"
        | "atomic_min"
        | "atomic_umax"
        | "atomic_umin"
        | "atomic_fence"
        | "atomic_singlethreadfence"
        | "atomic_nand" => {
            lower_atomic(fx, instance, name, generic_args, args, dest);
            return true;
        }
        "sqrt"
        | "powi"
        | "sin"
        | "cos"
        | "powf"
        | "exp"
        | "exp2"
        | "log"
        | "log10"
        | "log2"
        | "fma"
        | "floor"
        | "ceil"
        | "trunc"
        | "round_ties_even"
        | "round"
        | "fabs"
        | "copysign"
        | "minnum"
        | "maxnum"
        | "minimum_number_nsz"
        | "maximum_number_nsz"
        | "sqrtf32"
        | "sqrtf64"
        | "sinf32"
        | "sinf64"
        | "cosf32"
        | "cosf64"
        | "fabsf32"
        | "fabsf64"
        | "floorf32"
        | "floorf64"
        | "ceilf32"
        | "ceilf64"
        | "truncf32"
        | "truncf64"
        | "roundf32"
        | "roundf64"
        | "round_ties_even_f32"
        | "round_ties_even_f64"
        | "expf32"
        | "expf64"
        | "exp2f32"
        | "exp2f64"
        | "logf32"
        | "logf64"
        | "log2f32"
        | "log2f64"
        | "log10f32"
        | "log10f64"
        | "powf32"
        | "powf64"
        | "fmaf32"
        | "fmaf64"
        | "minnumf32"
        | "minnumf64"
        | "maxnumf32"
        | "maxnumf64"
        | "copysignf32"
        | "copysignf64"
        | "powif32"
        | "powif64"
        | "fadd_fast"
        | "fsub_fast"
        | "fmul_fast"
        | "fdiv_fast"
        | "frem_fast"
        | "fadd_algebraic"
        | "fsub_algebraic"
        | "fmul_algebraic"
        | "fdiv_algebraic"
        | "frem_algebraic"
        | "float_to_int_unchecked" => {
            lower_float_intrinsic(fx, name, args, dest);
            return true;
        }
        "const_allocate" => {
            fx.terminate_trap(TrapCode::ExplicitTrap);
            return false;
        }
        "const_deallocate"
        | "prefetch_read_data"
        | "prefetch_write_data"
        | "prefetch_read_instruction"
        | "prefetch_write_instruction" => {
            return true;
        }
        "const_eval_select" => {
            let tup = fx.eval_operand_to_place(&args[1]);
            let rt_fn = fx.eval_operand_to_place(&args[3]);
            fx.call_fn_value_with_tuple(rt_fn, tup, dest);
            return true;
        }
        "simd_splat" | "simd_and" | "simd_or" | "simd_xor" | "simd_add" | "simd_sub"
        | "simd_mul" | "simd_shl" | "simd_shr" | "simd_eq" | "simd_ne" | "simd_lt"
        | "simd_le" | "simd_gt" | "simd_ge" | "simd_reduce_all" | "simd_reduce_any"
        | "simd_bitmask" | "simd_shuffle" | "simd_extract" | "simd_insert" => {
            lower_simd_intrinsic(fx, instance, name, args, dest);
            return true;
        }
        other => {
            tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: unsupported intrinsic `{other}` in `{instance}`"
            ));
        }
    }
}

pub(crate) fn lower_llvm_intrinsic<'a, 'tcx>(
    fx: &mut FnCtx<'a, 'tcx>,
    instance: Instance<'tcx>,
    name: &str,
    args: &[Operand<'tcx>],
    dest: PlaceAddr<'tcx>,
) -> bool {
    let tcx = fx.cx.tcx;
    match name {
        // Unsigned high 16-bit lane multiply: ((a_i as u32) * (b_i as u32)) >> 16
        "llvm.x86.sse2.pmulhu.w" | "llvm.x86.avx2.pmulhu.w" => {
            let a = fx.eval_operand_to_place(&args[0]);
            let b = fx.eval_operand_to_place(&args[1]);
            let n = dest.layout.size.bytes() / 2;
            let shift = fx.const_int(SsaTypeTable::I32, 16);
            for i in 0..n {
                let off = i * 2;
                let pa = fx.gep_bytes(a.ptr, off);
                let pb = fx.gep_bytes(b.ptr, off);
                let pd = fx.gep_bytes(dest.ptr, off);
                let va = fx.load_raw(pa, SsaTypeTable::I16, 1, false, None);
                let vb = fx.load_raw(pb, SsaTypeTable::I16, 1, false, None);
                let ea = fx.emit(SsaTypeTable::I32, Inst::ZExt { val: va, to: SsaTypeTable::I32 });
                let eb = fx.emit(SsaTypeTable::I32, Inst::ZExt { val: vb, to: SsaTypeTable::I32 });
                let prod = fx.emit(SsaTypeTable::I32, Inst::BinOp { op: BinOp::Mul, lhs: ea, rhs: eb });
                let hi = fx.emit(SsaTypeTable::I32, Inst::BinOp { op: BinOp::LShr, lhs: prod, rhs: shift });
                let tr = fx.emit(SsaTypeTable::I16, Inst::Trunc { val: hi, to: SsaTypeTable::I16 });
                fx.store_raw(pd, tr, SsaTypeTable::I16, 1, false, None);
            }
            true
        }
        // Byte shuffle per 128-bit lane: mask bit 7 -> 0, else a[lane_base + (mask & 0x0f)]
        "llvm.x86.ssse3.pshuf.b.128" | "llvm.x86.avx2.pshuf.b" => {
            let a = fx.eval_operand_to_place(&args[0]);
            let b = fx.eval_operand_to_place(&args[1]);
            let total = dest.layout.size.bytes();
            let c_hi = fx.const_int(SsaTypeTable::I8, 0x80);
            let c_lo = fx.const_int(SsaTypeTable::I8, 0x0f);
            let c_zero = fx.const_int(SsaTypeTable::I8, 0);
            let usize_ty = fx.usize_ty();
            for i in 0..total {
                let lane_base = (i / 16) * 16;
                let pc = fx.gep_bytes(b.ptr, i);
                let ctrl = fx.load_raw(pc, SsaTypeTable::I8, 1, false, None);
                let masked_hi = fx.emit(SsaTypeTable::I8, Inst::BinOp { op: BinOp::And, lhs: ctrl, rhs: c_hi });
                let is_zero = fx.emit(SsaTypeTable::I1, Inst::ICmp { pred: ICmpPred::Ne, lhs: masked_hi, rhs: c_zero });
                let idx8 = fx.emit(SsaTypeTable::I8, Inst::BinOp { op: BinOp::And, lhs: ctrl, rhs: c_lo });
                let idx_u = fx.emit(usize_ty, Inst::ZExt { val: idx8, to: usize_ty });
                let base_ptr = fx.gep_bytes(a.ptr, lane_base);
                let src_ptr = fx.emit(
                    SsaTypeTable::PTR,
                    Inst::Gep {
                        base: base_ptr,
                        base_ty: SsaTypeTable::I8,
                        indices: vec![utiny_ir::ssa::GepIndex::Elem(idx_u)],
                    },
                );
                let byte = fx.load_raw(src_ptr, SsaTypeTable::I8, 1, false, None);
                let res = fx.emit(SsaTypeTable::I8, Inst::Select { cond: is_zero, then_val: c_zero, else_val: byte });
                let pd = fx.gep_bytes(dest.ptr, i);
                fx.store_raw(pd, res, SsaTypeTable::I8, 1, false, None);
            }
            true
        }
        // SSE2/AVX2 variable-count lane shifts (zero out when count >= lane_bits)
        "llvm.x86.sse2.psll.w"
        | "llvm.x86.sse2.psll.d"
        | "llvm.x86.sse2.psll.q"
        | "llvm.x86.sse2.psrl.w"
        | "llvm.x86.sse2.psrl.d"
        | "llvm.x86.sse2.psrl.q" => {
            let a = fx.eval_operand_to_place(&args[0]);
            let cnt = fx.eval_operand_to_place(&args[1]);
            let (bits, op) = match name {
                "llvm.x86.sse2.psll.w" => (16u16, BinOp::Shl),
                "llvm.x86.sse2.psll.d" => (32u16, BinOp::Shl),
                "llvm.x86.sse2.psll.q" => (64u16, BinOp::Shl),
                "llvm.x86.sse2.psrl.w" => (16u16, BinOp::LShr),
                "llvm.x86.sse2.psrl.d" => (32u16, BinOp::LShr),
                _ => (64u16, BinOp::LShr),
            };
            let lane_bytes = u64::from(bits / 8);
            let n = dest.layout.size.bytes() / lane_bytes;
            let ty = int_type(&mut fx.cx.module, bits);
            let cnt64 = fx.load_raw(cnt.ptr, SsaTypeTable::I64, 1, false, None);
            let limit = fx.const_int(SsaTypeTable::I64, u128::from(bits));
            let too_big = fx.emit(SsaTypeTable::I1, Inst::ICmp { pred: ICmpPred::Uge, lhs: cnt64, rhs: limit });
            let zero = fx.const_int(ty, 0);
            let safe_cnt = if bits == 64 {
                cnt64
            } else {
                fx.emit(ty, Inst::Trunc { val: cnt64, to: ty })
            };
            let masked_cnt = fx.emit(ty, Inst::Select { cond: too_big, then_val: zero, else_val: safe_cnt });
            for i in 0..n {
                let off = i * lane_bytes;
                let pa = fx.gep_bytes(a.ptr, off);
                let pd = fx.gep_bytes(dest.ptr, off);
                let va = fx.load_raw(pa, ty, 1, false, None);
                let shifted = fx.emit(ty, Inst::BinOp { op, lhs: va, rhs: masked_cnt });
                let vr = fx.emit(ty, Inst::Select { cond: too_big, then_val: zero, else_val: shifted });
                fx.store_raw(pd, vr, ty, 1, false, None);
            }
            true
        }
        other => {
            tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: unsupported LLVM intrinsic `{other}` in `{instance}`"
            ));
        }
    }
}

fn simd_int_elem_info<'tcx>(
    tcx: TyCtxt<'tcx>,
    instance: Instance<'tcx>,
    name: &str,
    elem_ty: Ty<'tcx>,
    ptr_bits: u16,
) -> (u16, u64) {
    let bits = match elem_ty.kind() {
        TyKind::Int(i) => i.bit_width().unwrap_or(u64::from(ptr_bits)),
        TyKind::Uint(u) => u.bit_width().unwrap_or(u64::from(ptr_bits)),
        _ => tcx.dcx().fatal(format!(
            "rustc_codegen_utiny: unsupported non-integer element `{elem_ty}` in `{name}` (`{instance}`)"
        )),
    };
    let bits_u16 = bits as u16;
    (bits_u16, u64::from(bits_u16 / 8))
}

fn lower_simd_intrinsic<'a, 'tcx>(
    fx: &mut FnCtx<'a, 'tcx>,
    instance: Instance<'tcx>,
    name: &str,
    args: &[Operand<'tcx>],
    dest: PlaceAddr<'tcx>,
) {
    let tcx = fx.cx.tcx;
    let ptr_bits = fx.cx.ptr_bits;
    match name {
        "simd_splat" => {
            let (n, elem_ty) = dest.layout.ty.simd_size_and_type(tcx);
            let elem = fx.eval_operand_to_place(&args[0]);
            let elem_bytes = elem.layout.size.bytes();
            if n == 0 || elem_bytes == 0 {
                return;
            }
            if elem_bytes == 1 {
                let b = fx.load_raw(elem.ptr, SsaTypeTable::I8, 1, false, None);
                let len = fx.const_int(fx.usize_ty(), n as u128);
                fx.emit_void(Inst::Memset {
                    dst: dest.ptr,
                    val: b,
                    len,
                    volatile: false,
                });
                return;
            }
            let _ = elem_ty;
            let len = fx.const_int(fx.usize_ty(), elem_bytes as u128);
            for i in 0..n {
                let dst = fx.gep_bytes(dest.ptr, i * elem_bytes);
                fx.emit_void(Inst::Memcpy {
                    dst,
                    src: elem.ptr,
                    len,
                    volatile: false,
                    allow_overlap: false,
                });
            }
        }
        "simd_and" | "simd_or" | "simd_xor" => {
            let a = fx.eval_operand_to_place(&args[0]);
            let b = fx.eval_operand_to_place(&args[1]);
            let total = dest.layout.size.bytes();
            let op = match name {
                "simd_and" => BinOp::And,
                "simd_or" => BinOp::Or,
                _ => BinOp::Xor,
            };
            for i in 0..total {
                let pa = fx.gep_bytes(a.ptr, i);
                let pb = fx.gep_bytes(b.ptr, i);
                let pd = fx.gep_bytes(dest.ptr, i);
                let va = fx.load_raw(pa, SsaTypeTable::I8, 1, false, None);
                let vb = fx.load_raw(pb, SsaTypeTable::I8, 1, false, None);
                let vr = fx.emit(
                    SsaTypeTable::I8,
                    Inst::BinOp {
                        op,
                        lhs: va,
                        rhs: vb,
                    },
                );
                fx.store_raw(pd, vr, SsaTypeTable::I8, 1, false, None);
            }
        }
        "simd_add" | "simd_sub" | "simd_mul" | "simd_shl" | "simd_shr" => {
            let a = fx.eval_operand_to_place(&args[0]);
            let b = fx.eval_operand_to_place(&args[1]);
            let (n, elem_ty) = a.layout.ty.simd_size_and_type(tcx);
            let (bits, elem_bytes) = simd_int_elem_info(tcx, instance, name, elem_ty, ptr_bits);
            let ty = int_type(&mut fx.cx.module, bits);
            let signed = matches!(elem_ty.kind(), TyKind::Int(_));
            let op = match (name, signed) {
                ("simd_add", _) => BinOp::Add,
                ("simd_sub", _) => BinOp::Sub,
                ("simd_mul", _) => BinOp::Mul,
                ("simd_shl", _) => BinOp::Shl,
                ("simd_shr", true) => BinOp::AShr,
                ("simd_shr", false) => BinOp::LShr,
                _ => unreachable!(),
            };
            for i in 0..n {
                let pa = fx.gep_bytes(a.ptr, i * elem_bytes);
                let pb = fx.gep_bytes(b.ptr, i * elem_bytes);
                let pd = fx.gep_bytes(dest.ptr, i * elem_bytes);
                let va = fx.load_raw(pa, ty, 1, false, None);
                let vb = fx.load_raw(pb, ty, 1, false, None);
                let vr = fx.emit(
                    ty,
                    Inst::BinOp {
                        op,
                        lhs: va,
                        rhs: vb,
                    },
                );
                fx.store_raw(pd, vr, ty, 1, false, None);
            }
        }
        "simd_eq" | "simd_ne" | "simd_lt" | "simd_le" | "simd_gt" | "simd_ge" => {
            let a = fx.eval_operand_to_place(&args[0]);
            let b = fx.eval_operand_to_place(&args[1]);
            let (n, in_elem_ty) = a.layout.ty.simd_size_and_type(tcx);
            let (_, out_elem_ty) = dest.layout.ty.simd_size_and_type(tcx);
            let (in_bits, in_bytes) = simd_int_elem_info(tcx, instance, name, in_elem_ty, ptr_bits);
            let (out_bits, out_bytes) =
                simd_int_elem_info(tcx, instance, name, out_elem_ty, ptr_bits);
            let in_ty = int_type(&mut fx.cx.module, in_bits);
            let out_ty = int_type(&mut fx.cx.module, out_bits);
            let signed = matches!(in_elem_ty.kind(), TyKind::Int(_));
            let pred = match (name, signed) {
                ("simd_eq", _) => ICmpPred::Eq,
                ("simd_ne", _) => ICmpPred::Ne,
                ("simd_lt", true) => ICmpPred::Slt,
                ("simd_lt", false) => ICmpPred::Ult,
                ("simd_le", true) => ICmpPred::Sle,
                ("simd_le", false) => ICmpPred::Ule,
                ("simd_gt", true) => ICmpPred::Sgt,
                ("simd_gt", false) => ICmpPred::Ugt,
                ("simd_ge", true) => ICmpPred::Sge,
                ("simd_ge", false) => ICmpPred::Uge,
                _ => unreachable!(),
            };
            let ones = fx.const_int(out_ty, mask_int(out_bits, u128::MAX));
            let zeros = fx.const_int(out_ty, 0);
            for i in 0..n {
                let pa = fx.gep_bytes(a.ptr, i * in_bytes);
                let pb = fx.gep_bytes(b.ptr, i * in_bytes);
                let pd = fx.gep_bytes(dest.ptr, i * out_bytes);
                let va = fx.load_raw(pa, in_ty, 1, false, None);
                let vb = fx.load_raw(pb, in_ty, 1, false, None);
                let cond = fx.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred,
                        lhs: va,
                        rhs: vb,
                    },
                );
                let vr = fx.emit(
                    out_ty,
                    Inst::Select {
                        cond,
                        then_val: ones,
                        else_val: zeros,
                    },
                );
                fx.store_raw(pd, vr, out_ty, 1, false, None);
            }
        }
        "simd_extract" => {
            let v = fx.eval_operand_to_place(&args[0]);
            let idx = fx.eval_operand_scalar(&args[1]);
            let (_, elem_ty) = v.layout.ty.simd_size_and_type(tcx);
            let elem_bytes = fx.layout_of(elem_ty).size.bytes();
            let usize_ty = fx.usize_ty();
            let idx_u = fx.coerce_int(idx, ptr_bits, false);
            let stride = fx.const_int(usize_ty, elem_bytes as u128);
            let off = fx.emit(usize_ty, Inst::BinOp { op: BinOp::Mul, lhs: idx_u, rhs: stride });
            let src_ptr = fx.emit(
                SsaTypeTable::PTR,
                Inst::Gep {
                    base: v.ptr,
                    base_ty: SsaTypeTable::I8,
                    indices: vec![utiny_ir::ssa::GepIndex::Elem(off)],
                },
            );
            let len = fx.const_int(usize_ty, elem_bytes as u128);
            fx.emit_void(Inst::Memcpy {
                dst: dest.ptr,
                src: src_ptr,
                len,
                volatile: false,
                allow_overlap: false,
            });
        }
        "simd_insert" => {
            let v = fx.eval_operand_to_place(&args[0]);
            let idx = fx.eval_operand_scalar(&args[1]);
            let val = fx.eval_operand_to_place(&args[2]);
            let total = dest.layout.size.bytes();
            let (_, elem_ty) = v.layout.ty.simd_size_and_type(tcx);
            let elem_bytes = fx.layout_of(elem_ty).size.bytes();
            let usize_ty = fx.usize_ty();
            let total_val = fx.const_int(usize_ty, total as u128);
            fx.emit_void(Inst::Memcpy {
                dst: dest.ptr,
                src: v.ptr,
                len: total_val,
                volatile: false,
                allow_overlap: false,
            });
            let idx_u = fx.coerce_int(idx, ptr_bits, false);
            let stride = fx.const_int(usize_ty, elem_bytes as u128);
            let off = fx.emit(usize_ty, Inst::BinOp { op: BinOp::Mul, lhs: idx_u, rhs: stride });
            let dst_ptr = fx.emit(
                SsaTypeTable::PTR,
                Inst::Gep {
                    base: dest.ptr,
                    base_ty: SsaTypeTable::I8,
                    indices: vec![utiny_ir::ssa::GepIndex::Elem(off)],
                },
            );
            let elem_len = fx.const_int(usize_ty, elem_bytes as u128);
            fx.emit_void(Inst::Memcpy {
                dst: dst_ptr,
                src: val.ptr,
                len: elem_len,
                volatile: false,
                allow_overlap: false,
            });
        }
        "simd_reduce_all" | "simd_reduce_any" => {
            let a = fx.eval_operand_to_place(&args[0]);
            let (n, elem_ty) = a.layout.ty.simd_size_and_type(tcx);
            let (bits, elem_bytes) = simd_int_elem_info(tcx, instance, name, elem_ty, ptr_bits);
            let elem_ty_ssa = int_type(&mut fx.cx.module, bits);
            let zero = fx.const_int(elem_ty_ssa, 0);
            let is_all = name == "simd_reduce_all";
            let mut acc = fx.const_int(SsaTypeTable::I1, u128::from(is_all));
            for i in 0..n {
                let pa = fx.gep_bytes(a.ptr, i * elem_bytes);
                let va = fx.load_raw(pa, elem_ty_ssa, 1, false, None);
                let lane_nz = fx.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ne,
                        lhs: va,
                        rhs: zero,
                    },
                );
                acc = fx.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: if is_all { BinOp::And } else { BinOp::Or },
                        lhs: acc,
                        rhs: lane_nz,
                    },
                );
            }
            fx.store_scalar(dest, acc);
        }
        "simd_bitmask" => {
            let a = fx.eval_operand_to_place(&args[0]);
            let (n, elem_ty) = a.layout.ty.simd_size_and_type(tcx);
            let (bits, elem_bytes) = simd_int_elem_info(tcx, instance, name, elem_ty, ptr_bits);
            let elem_ty_ssa = int_type(&mut fx.cx.module, bits);
            let (res_bits, _) = int_layout_info(dest.layout);
            let res_ty = int_type(&mut fx.cx.module, res_bits);
            let zero = fx.const_int(elem_ty_ssa, 0);
            let mut acc = fx.const_int(res_ty, 0);
            for i in 0..n {
                let pa = fx.gep_bytes(a.ptr, i * elem_bytes);
                let va = fx.load_raw(pa, elem_ty_ssa, 1, false, None);
                let bit = fx.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ne,
                        lhs: va,
                        rhs: zero,
                    },
                );
                let ext = fx.emit(
                    res_ty,
                    Inst::ZExt {
                        val: bit,
                        to: res_ty,
                    },
                );
                let shifted = if i == 0 {
                    ext
                } else {
                    let sh = fx.const_int(res_ty, i as u128);
                    fx.emit(
                        res_ty,
                        Inst::BinOp {
                            op: BinOp::Shl,
                            lhs: ext,
                            rhs: sh,
                        },
                    )
                };
                acc = fx.emit(
                    res_ty,
                    Inst::BinOp {
                        op: BinOp::Or,
                        lhs: acc,
                        rhs: shifted,
                    },
                );
            }
            fx.store_scalar(dest, acc);
        }
        "simd_shuffle" => {
            let a = fx.eval_operand_to_place(&args[0]);
            let b = fx.eval_operand_to_place(&args[1]);
            let idx = fx.eval_operand_to_place(&args[2]);
            let (in_len, elem_ty) = a.layout.ty.simd_size_and_type(tcx);
            let (out_len, _) = dest.layout.ty.simd_size_and_type(tcx);
            let elem_bytes = fx.layout_of(elem_ty).size.bytes();
            let usize_ty = fx.usize_ty();
            let in_len_val = fx.const_int(usize_ty, in_len as u128);
            let two_in_len_val = fx.const_int(usize_ty, (in_len as u128) * 2);
            let elem_bytes_val = fx.const_int(usize_ty, elem_bytes as u128);
            for i in 0..out_len {
                let pi = fx.gep_bytes(idx.ptr, i * 4);
                let raw_i = fx.load_raw(pi, SsaTypeTable::I32, 1, false, None);
                let lane_i = fx.coerce_int(raw_i, ptr_bits, false);
                let in_bounds = fx.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ult,
                        lhs: lane_i,
                        rhs: two_in_len_val,
                    },
                );
                let ok_bb = fx.new_block("shuffle_ok");
                let oob_bb = fx.new_block("shuffle_oob");
                fx.terminate(Term::CondBr {
                    cond: in_bounds,
                    then_bb: ok_bb,
                    else_bb: oob_bb,
                });
                fx.cur_bb = oob_bb;
                fx.terminate_trap(utiny_ir::ssa::TrapCode::ExplicitTrap);
                fx.cur_bb = ok_bb;
                let in_first = fx.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ult,
                        lhs: lane_i,
                        rhs: in_len_val,
                    },
                );
                let b_lane = fx.emit(
                    usize_ty,
                    Inst::BinOp {
                        op: BinOp::Sub,
                        lhs: lane_i,
                        rhs: in_len_val,
                    },
                );
                let sel_lane = fx.emit(
                    usize_ty,
                    Inst::Select {
                        cond: in_first,
                        then_val: lane_i,
                        else_val: b_lane,
                    },
                );
                let byte_off = fx.emit(
                    usize_ty,
                    Inst::BinOp {
                        op: BinOp::Mul,
                        lhs: sel_lane,
                        rhs: elem_bytes_val,
                    },
                );
                let sel_base = fx.emit(
                    SsaTypeTable::PTR,
                    Inst::Select {
                        cond: in_first,
                        then_val: a.ptr,
                        else_val: b.ptr,
                    },
                );
                let src = fx.emit(
                    SsaTypeTable::PTR,
                    Inst::Gep {
                        base: sel_base,
                        base_ty: SsaTypeTable::I8,
                        indices: vec![GepIndex::Elem(byte_off)],
                    },
                );
                let dst = fx.gep_bytes(dest.ptr, i * elem_bytes);
                fx.emit_void(Inst::Memcpy {
                    dst,
                    src,
                    len: elem_bytes_val,
                    volatile: false,
                    allow_overlap: false,
                });
            }
        }
        other => tcx.dcx().fatal(format!(
            "rustc_codegen_utiny: unsupported SIMD intrinsic `{other}` in `{instance}`"
        )),
    }
}

fn int_layout_info<'tcx>(layout: rustc_abi::TyAndLayout<'tcx, Ty<'tcx>>) -> (u16, bool) {
    match layout.backend_repr {
        BackendRepr::Scalar(s) => match s.primitive() {
            Primitive::Bool => (1, false),
            Primitive::Int(i, sign) => (
                i.size().bits() as u16,
                prim_is_signed(Primitive::Int(i, sign)),
            ),
            _ => (layout.size.bits() as u16, false),
        },
        _ => (layout.size.bits() as u16, false),
    }
}

pub fn emit_umax<'a, 'tcx>(fx: &mut FnCtx<'a, 'tcx>, lhs: ValueId, rhs: ValueId) -> ValueId {
    let u_ty = fx.usize_ty();
    let gt = fx.emit(
        SsaTypeTable::I1,
        Inst::ICmp {
            pred: ICmpPred::Ugt,
            lhs,
            rhs,
        },
    );
    fx.emit(
        u_ty,
        Inst::Select {
            cond: gt,
            then_val: lhs,
            else_val: rhs,
        },
    )
}

pub fn emit_umin<'a, 'tcx>(fx: &mut FnCtx<'a, 'tcx>, lhs: ValueId, rhs: ValueId) -> ValueId {
    let u_ty = fx.usize_ty();
    let lt = fx.emit(
        SsaTypeTable::I1,
        Inst::ICmp {
            pred: ICmpPred::Ult,
            lhs,
            rhs,
        },
    );
    fx.emit(
        u_ty,
        Inst::Select {
            cond: lt,
            then_val: lhs,
            else_val: rhs,
        },
    )
}

pub fn emit_align_up<'a, 'tcx>(fx: &mut FnCtx<'a, 'tcx>, val: ValueId, align: ValueId) -> ValueId {
    let u_ty = fx.usize_ty();
    let one = fx.const_int(u_ty, 1);
    let mask_lo = fx.emit(
        u_ty,
        Inst::BinOp {
            op: BinOp::Sub,
            lhs: align,
            rhs: one,
        },
    );
    let added = fx.emit(
        u_ty,
        Inst::BinOp {
            op: BinOp::Add,
            lhs: val,
            rhs: mask_lo,
        },
    );
    let all_ones = fx.const_int(u_ty, mask_int(fx.cx.ptr_bits, u128::MAX));
    let mask = fx.emit(
        u_ty,
        Inst::BinOp {
            op: BinOp::Xor,
            lhs: mask_lo,
            rhs: all_ones,
        },
    );
    fx.emit(
        u_ty,
        Inst::BinOp {
            op: BinOp::And,
            lhs: added,
            rhs: mask,
        },
    )
}

pub fn compute_unsized_size_and_align<'a, 'tcx>(
    fx: &mut FnCtx<'a, 'tcx>,
    ty: Ty<'tcx>,
    meta: ValueId,
) -> (ValueId, ValueId) {
    let u_ty = fx.usize_ty();
    let layout = fx.layout_of(ty);
    if !layout.is_unsized() {
        return (
            fx.const_int(u_ty, layout.size.bytes() as u128),
            fx.const_int(u_ty, layout.align.bytes() as u128),
        );
    }
    match ty.kind() {
        TyKind::Str => (meta, fx.const_int(u_ty, 1)),
        TyKind::Slice(elem) => {
            let elem_layout = fx.layout_of(elem);
            let sz = fx.mul_usize(meta, elem_layout.size.bytes());
            let al = fx.const_int(u_ty, elem_layout.align.bytes() as u128);
            (sz, al)
        }
        TyKind::Dynamic(..) => {
            let sz_off = fx.const_int(u_ty, fx.cx.ptr_bytes as u128);
            let al_off = fx.const_int(u_ty, (2u64 * fx.cx.ptr_bytes) as u128);
            let sz_p = fx.emit(
                SsaTypeTable::PTR,
                Inst::Gep {
                    base: meta,
                    base_ty: SsaTypeTable::I8,
                    indices: vec![GepIndex::Elem(sz_off)],
                },
            );
            let al_p = fx.emit(
                SsaTypeTable::PTR,
                Inst::Gep {
                    base: meta,
                    base_ty: SsaTypeTable::I8,
                    indices: vec![GepIndex::Elem(al_off)],
                },
            );
            let sz = fx.load_raw(sz_p, u_ty, fx.cx.ptr_bytes as u32, false, None);
            let al = fx.load_raw(al_p, u_ty, fx.cx.ptr_bytes as u32, false, None);
            (sz, al)
        }
        TyKind::Adt(def, args) if def.is_struct() => {
            let count = layout.fields.count();
            if count == 0 {
                fx.cx.tcx.dcx().fatal(format!(
                    "rustc_codegen_utiny: unsized empty struct `{ty}` in size_of_val/align_of_val"
                ));
            }
            let tail_idx = count - 1;
            let field = &def.non_enum_variant().fields[rustc_abi::FieldIdx::from_usize(tail_idx)];
            let tail_ty = fx.cx.tcx.normalize_erasing_regions(
                TypingEnv::fully_monomorphized(),
                field.ty(fx.cx.tcx, args),
            );
            combine_unsized_tail(fx, layout, tail_idx, tail_ty, def.repr().pack, meta)
        }
        TyKind::Tuple(elems) => {
            let count = elems.len();
            if count == 0 {
                fx.cx.tcx.dcx().fatal(format!(
                    "rustc_codegen_utiny: unsized empty tuple `{ty}` in size_of_val/align_of_val"
                ));
            }
            let tail_idx = count - 1;
            combine_unsized_tail(fx, layout, tail_idx, elems[tail_idx], None, meta)
        }
        _ => fx.cx.tcx.dcx().fatal(format!(
            "rustc_codegen_utiny: unsupported unsized size_of_val/align_of_val for `{ty}`"
        )),
    }
}

fn combine_unsized_tail<'a, 'tcx>(
    fx: &mut FnCtx<'a, 'tcx>,
    layout: rustc_abi::TyAndLayout<'tcx, Ty<'tcx>>,
    tail_idx: usize,
    tail_ty: Ty<'tcx>,
    pack: Option<rustc_abi::Align>,
    meta: ValueId,
) -> (ValueId, ValueId) {
    let u_ty = fx.usize_ty();
    let (tail_size, mut tail_align) = compute_unsized_size_and_align(fx, tail_ty, meta);
    if let Some(p) = pack {
        let pack_c = fx.const_int(u_ty, p.bytes() as u128);
        tail_align = emit_umin(fx, tail_align, pack_c);
    }
    let prefix_size = fx.const_int(u_ty, layout.fields.offset(tail_idx).bytes() as u128);
    let prefix_align = fx.const_int(u_ty, layout.align.bytes() as u128);
    let total_align = emit_umax(fx, prefix_align, tail_align);
    let tail_off = emit_align_up(fx, prefix_size, tail_align);
    let raw_end = fx.emit(
        u_ty,
        Inst::BinOp {
            op: BinOp::Add,
            lhs: tail_off,
            rhs: tail_size,
        },
    );
    let total_size = emit_align_up(fx, raw_end, total_align);
    (total_size, total_align)
}

fn compute_size_or_align_of_val<'a, 'tcx>(
    fx: &mut FnCtx<'a, 'tcx>,
    ty: Ty<'tcx>,
    ptr_place: PlaceAddr<'tcx>,
    want_size: bool,
) -> ValueId {
    let layout = fx.layout_of(ty);
    if !layout.is_unsized() {
        let v = if want_size {
            layout.size.bytes()
        } else {
            layout.align.bytes()
        };
        return fx.const_int(fx.usize_ty(), v as u128);
    }
    let (_, meta) = fx.load_fat_ptr(ptr_place);
    let (sz, al) = compute_unsized_size_and_align(fx, ty, meta);
    if want_size { sz } else { al }
}

fn lower_bit_intrinsic<'a, 'tcx>(
    fx: &mut FnCtx<'a, 'tcx>,
    name: &str,
    src: ValueId,
    bits: u16,
) -> ValueId {
    let ty = int_type(&mut fx.cx.module, bits);
    let llvm_name = match name {
        "ctlz" | "ctlz_nonzero" => format!("llvm.ctlz.i{bits}"),
        "cttz" | "cttz_nonzero" => format!("llvm.cttz.i{bits}"),
        "ctpop" => format!("llvm.ctpop.i{bits}"),
        "bswap" => {
            if bits == 8 {
                return src;
            }
            format!("llvm.bswap.i{bits}")
        }
        "bitreverse" => format!("llvm.bitreverse.i{bits}"),
        _ => unreachable!(),
    };
    let is_zero_poison = matches!(name, "ctlz" | "ctlz_nonzero" | "cttz" | "cttz_nonzero");
    let (params, args) = if is_zero_poison {
        let zero_poison = fx.const_bool(name.ends_with("nonzero"));
        (vec![ty, SsaTypeTable::I1], vec![src, zero_poison])
    } else {
        (vec![ty], vec![src])
    };
    let fid = fx.cx.get_or_declare_raw_fn(&llvm_name, params, ty, false);
    fx.emit(ty, Inst::Call { callee: fid, args })
}

fn parse_ordering_const(val: u128) -> AtomicOrdering {
    match val {
        0 => AtomicOrdering::Relaxed,
        1 => AtomicOrdering::Release,
        2 => AtomicOrdering::Acquire,
        3 => AtomicOrdering::AcqRel,
        _ => AtomicOrdering::SeqCst,
    }
}

fn ordering_from_generic<'tcx>(
    tcx: TyCtxt<'tcx>,
    c: rustc_middle::ty::Const<'tcx>,
) -> AtomicOrdering {
    let valtree = c.to_value().valtree;
    let leaf = valtree.try_to_leaf().or_else(|| {
        valtree
            .try_to_branch()
            .and_then(|b| b.first())
            .and_then(|inner| inner.to_value().valtree.try_to_leaf())
    });
    if let Some(leaf) = leaf {
        let bits = leaf.to_bits(leaf.size());
        if bits <= 4 {
            return parse_ordering_const(bits);
        }
        tcx.dcx().fatal(format!(
            "rustc_codegen_utiny: unrecognized atomic ordering discriminant `{bits}`"
        ));
    }
    tcx.dcx().fatal(format!(
        "rustc_codegen_utiny: unrecognized atomic ordering constant `{c:?}`"
    ));
}

fn lower_atomic<'a, 'tcx>(
    fx: &mut FnCtx<'a, 'tcx>,
    instance: Instance<'tcx>,
    name: &str,
    generic_args: GenericArgs<'tcx>,
    args: &[Operand<'tcx>],
    dest: PlaceAddr<'tcx>,
) {
    let tcx = fx.cx.tcx;
    let ord_of =
        |idx: usize| -> AtomicOrdering { ordering_from_generic(tcx, generic_args.const_at(idx)) };
    match name {
        "atomic_fence" | "atomic_singlethreadfence" => {
            let ord = match ord_of(0) {
                AtomicOrdering::Relaxed => AtomicOrdering::Acquire,
                other => other,
            };
            fx.emit_void(Inst::Fence { ordering: ord });
        }
        "atomic_load" => {
            let ptr = fx.eval_operand_scalar(&args[0]);
            let ord = ord_of(1);
            let ty = fx.try_scalar_ssa_ty(dest.layout).unwrap_or_else(|| {
                tcx.dcx().fatal(format!(
                    "rustc_codegen_utiny: non-scalar atomic_load in {instance}"
                ))
            });
            let align = is_valid_mem_align(dest.layout.align.bytes());
            let val = fx.load_raw(ptr, ty, align, false, Some(ord));
            fx.store_scalar(dest, val);
        }
        "atomic_store" => {
            let ptr = fx.eval_operand_scalar(&args[0]);
            let val_place = fx.eval_operand_to_place(&args[1]);
            let ord = ord_of(1);
            let ty = fx.try_scalar_ssa_ty(val_place.layout).unwrap_or_else(|| {
                tcx.dcx().fatal(format!(
                    "rustc_codegen_utiny: non-scalar atomic_store in {instance}"
                ))
            });
            let val = fx.load_scalar(val_place, ty);
            let align = is_valid_mem_align(val_place.layout.align.bytes());
            fx.store_raw(ptr, val, ty, align, false, Some(ord));
        }
        "atomic_cxchg" | "atomic_cxchgweak" => {
            let ptr = fx.eval_operand_scalar(&args[0]);
            let expected = fx.eval_operand_scalar(&args[1]);
            let desired = fx.eval_operand_scalar(&args[2]);
            let succ = ord_of(1);
            let fail = ord_of(2);
            let val_layout = fx.operand_layout(&args[1]);
            let ty = fx.try_scalar_ssa_ty(val_layout).unwrap_or_else(|| {
                tcx.dcx().fatal(format!(
                    "rustc_codegen_utiny: non-scalar atomic_cxchg in {instance}"
                ))
            });
            let res_struct =
                crate::types::struct_type(&mut fx.cx.module, vec![ty, SsaTypeTable::I1], false);
            let pair = fx.emit(
                res_struct,
                Inst::CmpXchg {
                    ptr,
                    expected,
                    new_val: desired,
                    success: succ,
                    failure: fail,
                },
            );
            let old_val = fx.emit(
                ty,
                Inst::ExtractValue {
                    agg: pair,
                    agg_ty: res_struct,
                    indices: vec![0],
                },
            );
            let ok = fx.emit(
                SsaTypeTable::I1,
                Inst::ExtractValue {
                    agg: pair,
                    agg_ty: res_struct,
                    indices: vec![1],
                },
            );
            fx.store_pair(dest, old_val, ty, ok, SsaTypeTable::I1);
        }
        "atomic_nand" => {
            tcx.dcx()
                .fatal("rustc_codegen_utiny: atomic_nand is not supported by UTiny SSA IR");
        }
        _ => {
            let ptr = fx.eval_operand_scalar(&args[0]);
            let val_place = fx.eval_operand_to_place(&args[1]);
            let ord = ord_of(2);
            let ty = fx.try_scalar_ssa_ty(val_place.layout).unwrap_or_else(|| {
                tcx.dcx().fatal(format!(
                    "rustc_codegen_utiny: non-scalar atomic rmw in {instance}"
                ))
            });
            let val = fx.load_scalar(val_place, ty);
            let op = match name {
                "atomic_xchg" => AtomicRmwOp::Xchg,
                "atomic_xadd" => AtomicRmwOp::Add,
                "atomic_xsub" => AtomicRmwOp::Sub,
                "atomic_and" => AtomicRmwOp::And,
                "atomic_or" => AtomicRmwOp::Or,
                "atomic_xor" => AtomicRmwOp::Xor,
                "atomic_max" => AtomicRmwOp::Max,
                "atomic_min" => AtomicRmwOp::Min,
                "atomic_umax" => AtomicRmwOp::UMax,
                "atomic_umin" => AtomicRmwOp::UMin,
                _ => unreachable!(),
            };
            let old = fx.emit(
                ty,
                Inst::AtomicRmw {
                    op,
                    ptr,
                    val,
                    ordering: ord,
                },
            );
            fx.store_scalar(dest, old);
        }
    }
}

fn lower_float_intrinsic<'a, 'tcx>(
    fx: &mut FnCtx<'a, 'tcx>,
    name: &str,
    args: &[Operand<'tcx>],
    dest: PlaceAddr<'tcx>,
) {
    match name {
        "fadd_fast" | "fadd_algebraic" | "fsub_fast" | "fsub_algebraic" | "fmul_fast"
        | "fmul_algebraic" | "fdiv_fast" | "fdiv_algebraic" | "frem_fast" | "frem_algebraic" => {
            let lhs = fx.eval_operand_scalar(&args[0]);
            let rhs = fx.eval_operand_scalar(&args[1]);
            let ty = fx.try_scalar_ssa_ty(dest.layout).unwrap_or_else(|| {
                fx.cx.tcx.dcx().fatal(format!(
                    "rustc_codegen_utiny: unsupported float intrinsic `{name}` for `{}`",
                    dest.layout.ty
                ))
            });
            let op = match name {
                "fadd_fast" | "fadd_algebraic" => BinOp::FAdd,
                "fsub_fast" | "fsub_algebraic" => BinOp::FSub,
                "fmul_fast" | "fmul_algebraic" => BinOp::FMul,
                "fdiv_fast" | "fdiv_algebraic" => BinOp::FDiv,
                _ => BinOp::FRem,
            };
            let res = fx.emit(ty, Inst::BinOp { op, lhs, rhs });
            fx.store_scalar(dest, res);
        }
        "float_to_int_unchecked" => {
            let src = fx.eval_operand_scalar(&args[0]);
            let (bits, is_signed) = int_layout_info(dest.layout);
            let to = int_type(&mut fx.cx.module, bits);
            let op = if is_signed {
                utiny_ir::ssa::FpCastOp::FpToSI
            } else {
                utiny_ir::ssa::FpCastOp::FpToUI
            };
            let res = fx.emit(to, Inst::FpCast { op, val: src, to });
            fx.store_scalar(dest, res);
        }
        _ => {
            let (ty, is_f32) = if name.ends_with("f32") {
                (SsaTypeTable::F32, true)
            } else if name.ends_with("f64") {
                (SsaTypeTable::F64, false)
            } else {
                match dest.layout.ty.kind() {
                    TyKind::Float(rustc_middle::ty::FloatTy::F32) => (SsaTypeTable::F32, true),
                    TyKind::Float(rustc_middle::ty::FloatTy::F64) => (SsaTypeTable::F64, false),
                    other => fx.cx.tcx.dcx().fatal(format!(
                        "rustc_codegen_utiny: unsupported float intrinsic `{name}` for `{other:?}`"
                    )),
                }
            };
            let mut call_args = Vec::with_capacity(args.len());
            let mut param_tys = Vec::with_capacity(args.len());
            for (i, arg) in args.iter().enumerate() {
                call_args.push(fx.eval_operand_scalar(arg));
                if name.starts_with("powi") && i == 1 {
                    param_tys.push(SsaTypeTable::I32);
                } else {
                    param_tys.push(ty);
                }
            }
            let base = name
                .strip_suffix("f32")
                .or_else(|| name.strip_suffix("f64"))
                .unwrap_or(name);
            let libm_name = match (base, is_f32) {
                ("round_ties_even" | "round_ties_even_", true) => "rintf".to_owned(),
                ("round_ties_even" | "round_ties_even_", false) => "rint".to_owned(),
                ("minnum" | "minimum_number_nsz", true) => "llvm.minnum.f32".to_owned(),
                ("minnum" | "minimum_number_nsz", false) => "llvm.minnum.f64".to_owned(),
                ("maxnum" | "maximum_number_nsz", true) => "llvm.maxnum.f32".to_owned(),
                ("maxnum" | "maximum_number_nsz", false) => "llvm.maxnum.f64".to_owned(),
                ("fabs", true) => "fabsf".to_owned(),
                ("fabs", false) => "fabs".to_owned(),
                ("powf" | "pow", true) => "powf".to_owned(),
                ("powf" | "pow", false) => "pow".to_owned(),
                ("powi", true) => "llvm.powi.f32.i32".to_owned(),
                ("powi", false) => "llvm.powi.f64.i32".to_owned(),
                (other, true) => format!("{other}f"),
                (other, false) => other.to_owned(),
            };
            let fid = fx
                .cx
                .get_or_declare_raw_fn(&libm_name, param_tys, ty, false);
            let res = fx.emit(
                ty,
                Inst::Call {
                    callee: fid,
                    args: call_args,
                },
            );
            fx.store_scalar(dest, res);
        }
    }
}

use rustc_middle::mir::Operand;
use rustc_middle::ty::{GenericArgs, Instance, TyCtxt, TyKind};
use utiny_ir::ssa::{AtomicOrdering, AtomicRmwOp, BinOp, Inst, SsaTypeTable, ValueId};

use super::int_layout_info;
use crate::lower::{FnCtx, PlaceAddr};
use crate::types::{int_type, is_valid_mem_align};

pub(super) fn lower_bit_intrinsic<'a, 'tcx>(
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

pub(super) fn lower_atomic<'a, 'tcx>(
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
            let ord_idx = match name {
                "atomic_xchg" | "atomic_max" | "atomic_min" | "atomic_umax" | "atomic_umin" => 1,
                _ => 2,
            };
            let ord = ord_of(ord_idx);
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
            let old = if ty == SsaTypeTable::PTR {
                let int_ty = fx.usize_ty();
                let val_i = fx.emit(int_ty, Inst::PtrToInt { val, to: int_ty });
                let old_i = fx.emit(
                    int_ty,
                    Inst::AtomicRmw {
                        op,
                        ptr,
                        val: val_i,
                        ordering: ord,
                    },
                );
                fx.emit(
                    SsaTypeTable::PTR,
                    Inst::IntToPtr {
                        val: old_i,
                        to: SsaTypeTable::PTR,
                    },
                )
            } else {
                fx.emit(
                    ty,
                    Inst::AtomicRmw {
                        op,
                        ptr,
                        val,
                        ordering: ord,
                    },
                )
            };
            fx.store_scalar(dest, old);
        }
    }
}

pub(super) fn lower_float_intrinsic<'a, 'tcx>(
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

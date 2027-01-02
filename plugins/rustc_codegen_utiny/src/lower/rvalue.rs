//! MIR rvalue, aggregate, cast, pointer coercion, and binary/overflow lowering.

use rustc_abi::{BackendRepr, FieldsShape, Primitive, Signedness, TyAndLayout};
use rustc_middle::mir::{AggregateKind, BinOp as MirBinOp, CastKind, Operand, Rvalue, UnOp};
use rustc_middle::ty::adjustment::PointerCoercion;
use rustc_middle::ty::{Instance, Ty, TyKind, TypingEnv};
use utiny_ir::ssa::{
    BinOp, FCmpPred, FpCastOp, GepIndex, ICmpPred, Inst, SsaTypeTable, SymbolRef, Term, UnaryOp,
    ValueId,
};

use crate::types::{int_type, is_ty_packed, is_valid_mem_align, mask_int, scalar_int_bits};

use super::place::find_unsize_tails;
use super::{FnCtx, PlaceAddr};

impl<'a, 'tcx> FnCtx<'a, 'tcx> {
    pub(super) fn lower_rvalue(&mut self, dest: PlaceAddr<'tcx>, rvalue: &Rvalue<'tcx>) {
        match rvalue {
            Rvalue::Use(op, _) => {
                let src = self.eval_operand_to_place(op);
                self.copy_place(dest, src);
            }
            Rvalue::Repeat(op, count) => {
                if dest.layout.size.bytes() == 0 {
                    return;
                }
                let inst_count = self.instance.instantiate_mir_and_normalize_erasing_regions(
                    self.cx.tcx,
                    TypingEnv::fully_monomorphized(),
                    rustc_middle::ty::EarlyBinder::bind(self.cx.tcx, *count),
                );
                let n = inst_count
                    .try_to_target_usize(self.cx.tcx)
                    .unwrap_or_else(|| {
                        self.cx.tcx.dcx().fatal(format!(
                            "rustc_codegen_utiny: non-constant Rvalue::Repeat count `{inst_count}`"
                        ))
                    });
                let elem = self.eval_operand_to_place(op);
                let elem_size = elem.layout.size.bytes();
                if n == 0 || elem_size == 0 {
                    return;
                }
                if elem_size == 1 {
                    let byte = self.load_raw(elem.ptr, SsaTypeTable::I8, 1, false, None);
                    let len = self.const_int(self.usize_ty(), n as u128);
                    self.emit_void(Inst::Memset {
                        dst: dest.ptr,
                        val: byte,
                        len,
                        volatile: false,
                    });
                    return;
                }
                let idx_slot = self.alloc_temp_bytes(self.cx.ptr_bytes, self.cx.ptr_bytes as u32);
                let zero = self.const_int(self.usize_ty(), 0);
                self.store_raw(
                    idx_slot,
                    zero,
                    self.usize_ty(),
                    self.cx.ptr_bytes as u32,
                    false,
                    None,
                );
                let hdr = self.new_block("repeat_hdr");
                let body_bb = self.new_block("repeat_body");
                let done_bb = self.new_block("repeat_done");
                self.terminate(Term::Br(hdr));

                self.cur_bb = hdr;
                let cur_i = self.load_raw(
                    idx_slot,
                    self.usize_ty(),
                    self.cx.ptr_bytes as u32,
                    false,
                    None,
                );
                let limit = self.const_int(self.usize_ty(), n as u128);
                let cond = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ult,
                        lhs: cur_i,
                        rhs: limit,
                    },
                );
                self.terminate(Term::CondBr {
                    cond,
                    then_bb: body_bb,
                    else_bb: done_bb,
                });

                self.cur_bb = body_bb;
                let off = self.mul_usize(cur_i, elem_size);
                let dst_i = self.emit(
                    SsaTypeTable::PTR,
                    Inst::Gep {
                        base: dest.ptr,
                        base_ty: SsaTypeTable::I8,
                        indices: vec![GepIndex::Elem(off)],
                    },
                );
                let len = self.const_int(self.usize_ty(), elem_size as u128);
                self.emit_void(Inst::Memcpy {
                    dst: dst_i,
                    src: elem.ptr,
                    len,
                    volatile: false,
                    allow_overlap: false,
                });
                let one = self.const_int(self.usize_ty(), 1);
                let next_i = self.emit(
                    self.usize_ty(),
                    Inst::BinOp {
                        op: BinOp::Add,
                        lhs: cur_i,
                        rhs: one,
                    },
                );
                self.store_raw(
                    idx_slot,
                    next_i,
                    self.usize_ty(),
                    self.cx.ptr_bytes as u32,
                    false,
                    None,
                );
                self.terminate(Term::Br(hdr));

                self.cur_bb = done_bb;
            }
            Rvalue::Ref(_, _, place) | Rvalue::RawPtr(_, place) | Rvalue::Reborrow(_, _, place) => {
                let target = self.lower_place(place);
                if target.layout.is_unsized() {
                    let meta = target.meta.unwrap_or_else(|| {
                        self.cx.tcx.dcx().fatal(format!(
                            "rustc_codegen_utiny: unsized ref without metadata for `{}`",
                            target.layout.ty
                        ))
                    });
                    let meta_ty = self.value_ty(meta);
                    self.store_pair(dest, target.ptr, SsaTypeTable::PTR, meta, meta_ty);
                } else {
                    self.store_scalar(dest, target.ptr);
                }
            }
            Rvalue::Cast(kind, op, target_ty) => {
                self.lower_cast(dest, *kind, op, *target_ty);
            }
            Rvalue::BinaryOp(op, operands) => {
                let (lhs_op, rhs_op) = &**operands;
                self.lower_binop(dest, *op, lhs_op, rhs_op);
            }
            Rvalue::UnaryOp(op, operand) => {
                if matches!(op, UnOp::PtrMetadata) {
                    let place = self.eval_operand_to_place(operand);
                    if dest.layout.size.bytes() == 0 {
                        return;
                    }
                    let (_, meta) = self.load_fat_ptr(place);
                    self.store_scalar(dest, meta);
                    return;
                }
                let v = self.eval_operand_scalar(operand);
                let ty = self.value_ty(v);
                let res = match op {
                    UnOp::Not => {
                        if ty == SsaTypeTable::I1 {
                            let one = self.const_bool(true);
                            self.emit(
                                SsaTypeTable::I1,
                                Inst::BinOp {
                                    op: BinOp::Xor,
                                    lhs: v,
                                    rhs: one,
                                },
                            )
                        } else {
                            self.emit(
                                ty,
                                Inst::UnaryOp {
                                    op: UnaryOp::BitNot,
                                    operand: v,
                                },
                            )
                        }
                    }
                    UnOp::Neg => {
                        if self.cx.module.types().is_float(ty) {
                            self.emit(
                                ty,
                                Inst::UnaryOp {
                                    op: UnaryOp::FNeg,
                                    operand: v,
                                },
                            )
                        } else {
                            let zero = self.const_int(ty, 0);
                            self.emit(
                                ty,
                                Inst::BinOp {
                                    op: BinOp::Sub,
                                    lhs: zero,
                                    rhs: v,
                                },
                            )
                        }
                    }
                    UnOp::PtrMetadata => unreachable!(),
                };
                self.store_scalar(dest, res);
            }
            Rvalue::Aggregate(kind, fields) => {
                self.lower_aggregate(dest, kind, fields);
            }
            Rvalue::Discriminant(place) => {
                let src = self.lower_place(place);
                let discr = self.read_discriminant(src, dest.layout);
                self.store_scalar(dest, discr);
            }
            Rvalue::CopyForDeref(place) => {
                let src = self.lower_place(place);
                self.copy_place(dest, src);
            }
            Rvalue::ThreadLocalRef(def_id) => {
                let gid = self.cx.get_or_declare_static(*def_id);
                let addr = self.emit(
                    SsaTypeTable::PTR,
                    Inst::ConstAddr {
                        sym: SymbolRef::Global(gid),
                    },
                );
                self.store_scalar(dest, addr);
            }
            Rvalue::WrapUnsafeBinder(op, _ty) => {
                let src = self.eval_operand_to_place(op);
                self.copy_place(dest, src);
            }
        }
    }

    fn lower_aggregate(
        &mut self,
        dest: PlaceAddr<'tcx>,
        kind: &AggregateKind<'tcx>,
        fields: &rustc_index::IndexVec<rustc_abi::FieldIdx, Operand<'tcx>>,
    ) {
        if let AggregateKind::Adt(adt_def_id, variant_idx, args, _, active_field) = kind {
            let adt_def = self.cx.tcx.adt_def(*adt_def_id);
            let adt_ty = Ty::new_adt(self.cx.tcx, adt_def, *args);
            let adt_layout = self.layout_of(adt_ty);
            if adt_def.is_union() {
                if let Some(fidx) = active_field {
                    let f_op = &fields[rustc_abi::FieldIdx::ZERO];
                    let src = self.eval_operand_to_place(f_op);
                    let off = adt_layout.fields.offset(fidx.as_usize()).bytes();
                    let f_ptr = self.gep_bytes(dest.ptr, off);
                    let f_place = PlaceAddr {
                        ptr: f_ptr,
                        layout: src.layout,
                        align: 1,
                        meta: None,
                    };
                    self.copy_place(f_place, src);
                }
                return;
            }
            let layout_cx = rustc_middle::ty::layout::LayoutCx::new(
                self.cx.tcx,
                TypingEnv::fully_monomorphized(),
            );
            let var_layout = adt_layout.for_variant(&layout_cx, *variant_idx);
            for (i, op) in fields.iter().enumerate() {
                let src = self.eval_operand_to_place(op);
                let off = var_layout.fields.offset(i).bytes();
                let f_ptr = self.gep_bytes(dest.ptr, off);
                let f_place = PlaceAddr {
                    ptr: f_ptr,
                    layout: src.layout,
                    align: if is_ty_packed(adt_layout.ty) {
                        1
                    } else {
                        is_valid_mem_align(src.layout.align.bytes()).min(dest.align)
                    },
                    meta: None,
                };
                self.copy_place(f_place, src);
            }
            // Write discriminant AFTER fields so niche variants don't get clobbered.
            self.write_discriminant(dest, *variant_idx);
            return;
        }
        if let AggregateKind::RawPtr(_pointee, _mut) = kind {
            let data = self.eval_operand_scalar(&fields[rustc_abi::FieldIdx::ZERO]);
            let meta_place = self.eval_operand_to_place(&fields[rustc_abi::FieldIdx::from_u32(1)]);
            if meta_place.layout.size.bytes() == 0 {
                self.store_scalar(dest, data);
            } else {
                let meta_ty = self
                    .try_scalar_ssa_ty(meta_place.layout)
                    .unwrap_or(self.usize_ty());
                let meta = self.load_scalar(meta_place, meta_ty);
                self.store_pair(dest, data, SsaTypeTable::PTR, meta, meta_ty);
            }
            return;
        }
        for (i, op) in fields.iter().enumerate() {
            let src = self.eval_operand_to_place(op);
            let off = match &dest.layout.fields {
                FieldsShape::Array { stride, .. } => stride.bytes() * (i as u64),
                FieldsShape::Arbitrary { .. } => dest.layout.fields.offset(i).bytes(),
                _ => 0,
            };
            let f_ptr = self.gep_bytes(dest.ptr, off);
            let f_place = PlaceAddr {
                ptr: f_ptr,
                layout: src.layout,
                align: is_valid_mem_align(src.layout.align.bytes()).min(dest.align),
                meta: None,
            };
            self.copy_place(f_place, src);
        }
    }

    fn lower_cast(
        &mut self,
        dest: PlaceAddr<'tcx>,
        kind: CastKind,
        op: &Operand<'tcx>,
        target_ty: Ty<'tcx>,
    ) {
        let src_layout = self.operand_layout(op);
        let dst_layout = self.layout_of(target_ty);
        match kind {
            CastKind::IntToInt => {
                let src = self.eval_operand_scalar(op);
                let signed = matches!(
                    src_layout.backend_repr,
                    BackendRepr::Scalar(s) if matches!(s.primitive(), Primitive::Int(_, Signedness::Signed))
                );
                let dst_bits = match dst_layout.backend_repr {
                    BackendRepr::Scalar(s) => scalar_int_bits(s.primitive(), self.cx.ptr_bits),
                    _ => dst_layout.size.bits() as u16,
                };
                let res = self.coerce_int(src, dst_bits, signed);
                self.store_scalar(dest, res);
            }
            CastKind::IntToFloat => {
                let src = self.eval_operand_scalar(op);
                let signed = matches!(
                    src_layout.backend_repr,
                    BackendRepr::Scalar(s) if matches!(s.primitive(), Primitive::Int(_, Signedness::Signed))
                );
                let to = self.try_scalar_ssa_ty(dst_layout).unwrap_or_else(|| {
                    self.cx.tcx.dcx().fatal(format!(
                        "rustc_codegen_utiny: unsupported IntToFloat target type `{}` in `{}`",
                        dst_layout.ty, self.instance
                    ))
                });
                let fop = if signed {
                    FpCastOp::SIToFp
                } else {
                    FpCastOp::UIToFp
                };
                let res = self.emit(
                    to,
                    Inst::FpCast {
                        op: fop,
                        val: src,
                        to,
                    },
                );
                self.store_scalar(dest, res);
            }
            CastKind::FloatToInt => {
                let src = self.eval_operand_scalar(op);
                let src_ty = self.value_ty(src);
                let is_f32 = if src_ty == SsaTypeTable::F32 {
                    true
                } else if src_ty == SsaTypeTable::F64 {
                    false
                } else {
                    self.cx.tcx.dcx().fatal(format!(
                        "rustc_codegen_utiny: unsupported FloatToInt source type `{}` in `{}`",
                        src_layout.ty, self.instance
                    ));
                };
                let signed = matches!(
                    dst_layout.backend_repr,
                    BackendRepr::Scalar(s) if matches!(s.primitive(), Primitive::Int(_, Signedness::Signed))
                );
                let dst_bits = match dst_layout.backend_repr {
                    BackendRepr::Scalar(s) => scalar_int_bits(s.primitive(), self.cx.ptr_bits),
                    _ => dst_layout.size.bits() as u16,
                };
                if dst_bits == 0 || dst_bits > 128 {
                    self.cx.tcx.dcx().fatal(format!(
                        "rustc_codegen_utiny: unsupported FloatToInt target width {dst_bits} in `{}`",
                        self.instance
                    ));
                }
                let to = int_type(&mut self.cx.module, dst_bits);
                let (min_bits, upper_bits) = if is_f32 {
                    let pow2 = |exp: u32| -> u128 {
                        if exp <= 127 {
                            ((127 + exp) << 23) as u128
                        } else {
                            0x7f80_0000
                        }
                    };
                    if signed {
                        let p = pow2(u32::from(dst_bits - 1));
                        ((1u128 << 31) | p, p)
                    } else {
                        (0, pow2(u32::from(dst_bits)))
                    }
                } else {
                    let pow2 = |exp: u32| -> u128 {
                        if exp <= 1023 {
                            ((1023 + exp) as u128) << 52
                        } else {
                            0x7ff0_0000_0000_0000
                        }
                    };
                    if signed {
                        let p = pow2(u32::from(dst_bits - 1));
                        ((1u128 << 63) | p, p)
                    } else {
                        (0, pow2(u32::from(dst_bits)))
                    }
                };
                let (min_int_v, max_int_v) = if signed {
                    (1u128 << (dst_bits - 1), (1u128 << (dst_bits - 1)) - 1)
                } else {
                    (0u128, mask_int(dst_bits, u128::MAX))
                };
                let min_f = self.emit(
                    src_ty,
                    Inst::ConstFloat {
                        ty: src_ty,
                        bits: min_bits,
                    },
                );
                let upper_f = self.emit(
                    src_ty,
                    Inst::ConstFloat {
                        ty: src_ty,
                        bits: upper_bits,
                    },
                );
                let zero_f = self.emit(
                    src_ty,
                    Inst::ConstFloat {
                        ty: src_ty,
                        bits: 0,
                    },
                );
                let gt_min = self.emit(
                    SsaTypeTable::I1,
                    Inst::FCmp {
                        pred: FCmpPred::Ogt,
                        lhs: src,
                        rhs: min_f,
                    },
                );
                let lt_upper = self.emit(
                    SsaTypeTable::I1,
                    Inst::FCmp {
                        pred: FCmpPred::Olt,
                        lhs: src,
                        rhs: upper_f,
                    },
                );
                let in_range = self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: gt_min,
                        rhs: lt_upper,
                    },
                );
                let safe_f = self.emit(
                    src_ty,
                    Inst::Select {
                        cond: in_range,
                        then_val: src,
                        else_val: zero_f,
                    },
                );
                let fop = if signed {
                    FpCastOp::FpToSI
                } else {
                    FpCastOp::FpToUI
                };
                let conv = self.emit(
                    to,
                    Inst::FpCast {
                        op: fop,
                        val: safe_f,
                        to,
                    },
                );
                let is_high = self.emit(
                    SsaTypeTable::I1,
                    Inst::FCmp {
                        pred: FCmpPred::Oge,
                        lhs: src,
                        rhs: upper_f,
                    },
                );
                let is_low = self.emit(
                    SsaTypeTable::I1,
                    Inst::FCmp {
                        pred: FCmpPred::Ole,
                        lhs: src,
                        rhs: min_f,
                    },
                );
                let zero_i = self.const_int(to, 0);
                let min_i = self.const_int(to, min_int_v);
                let max_i = self.const_int(to, max_int_v);
                let sat_low = self.emit(
                    to,
                    Inst::Select {
                        cond: is_low,
                        then_val: min_i,
                        else_val: zero_i,
                    },
                );
                let sat_val = self.emit(
                    to,
                    Inst::Select {
                        cond: is_high,
                        then_val: max_i,
                        else_val: sat_low,
                    },
                );
                let res = self.emit(
                    to,
                    Inst::Select {
                        cond: in_range,
                        then_val: conv,
                        else_val: sat_val,
                    },
                );
                self.store_scalar(dest, res);
            }
            CastKind::FloatToFloat => {
                let src = self.eval_operand_scalar(op);
                let from_bits = src_layout.size.bits();
                let to_bits = dst_layout.size.bits();
                let to = self.try_scalar_ssa_ty(dst_layout).unwrap_or_else(|| {
                    self.cx.tcx.dcx().fatal(format!(
                        "rustc_codegen_utiny: unsupported FloatToFloat target type `{}` in `{}`",
                        dst_layout.ty, self.instance
                    ))
                });
                let res = if to_bits < from_bits {
                    self.emit(
                        to,
                        Inst::FpCast {
                            op: FpCastOp::FpTrunc,
                            val: src,
                            to,
                        },
                    )
                } else if to_bits > from_bits {
                    self.emit(
                        to,
                        Inst::FpCast {
                            op: FpCastOp::FpExt,
                            val: src,
                            to,
                        },
                    )
                } else {
                    src
                };
                self.store_scalar(dest, res);
            }
            CastKind::PtrToPtr | CastKind::FnPtrToPtr => {
                let src_place = self.eval_operand_to_place(op);
                if matches!(src_layout.backend_repr, BackendRepr::ScalarPair { .. })
                    && matches!(dst_layout.backend_repr, BackendRepr::Scalar(..))
                {
                    let (data, _) = self.load_fat_ptr(src_place);
                    self.store_scalar(dest, data);
                } else {
                    self.copy_place(dest, src_place);
                }
            }
            CastKind::PointerExposeProvenance => {
                let src_place = self.eval_operand_to_place(op);
                let ptr = if matches!(src_layout.backend_repr, BackendRepr::ScalarPair { .. }) {
                    self.load_fat_ptr(src_place).0
                } else {
                    self.load_raw(
                        src_place.ptr,
                        SsaTypeTable::PTR,
                        src_place.align,
                        false,
                        None,
                    )
                };
                let to = self.usize_ty();
                let res = self.emit(to, Inst::PtrToInt { val: ptr, to });
                self.store_scalar(dest, res);
            }
            CastKind::PointerWithExposedProvenance => {
                let src = self.eval_operand_scalar(op);
                let int_v = self.coerce_int(src, self.cx.ptr_bits, false);
                let res = self.emit(
                    SsaTypeTable::PTR,
                    Inst::IntToPtr {
                        val: int_v,
                        to: SsaTypeTable::PTR,
                    },
                );
                self.store_scalar(dest, res);
            }
            CastKind::Transmute | CastKind::BoxDerefTransmute | CastKind::Subtype => {
                let src = self.eval_operand_to_place(op);
                let copy_len = src.layout.size.bytes().min(dest.layout.size.bytes());
                if copy_len > 0 {
                    let len = self.const_int(self.usize_ty(), copy_len as u128);
                    self.emit_void(Inst::Memcpy {
                        dst: dest.ptr,
                        src: src.ptr,
                        len,
                        volatile: false,
                        allow_overlap: true,
                    });
                }
            }
            CastKind::PointerCoercion(coercion, _) => {
                self.lower_ptr_coercion(dest, op, src_layout, dst_layout, coercion);
            }
        }
    }

    fn lower_ptr_coercion(
        &mut self,
        dest: PlaceAddr<'tcx>,
        op: &Operand<'tcx>,
        src_layout: TyAndLayout<'tcx, Ty<'tcx>>,
        dst_layout: TyAndLayout<'tcx, Ty<'tcx>>,
        coercion: PointerCoercion,
    ) {
        let tcx = self.cx.tcx;
        match coercion {
            PointerCoercion::ReifyFnPointer(_) => {
                let TyKind::FnDef(def_id, args) = src_layout.ty.kind() else {
                    tcx.dcx().fatal(format!(
                        "rustc_codegen_utiny: ReifyFnPointer on non-FnDef `{}`",
                        src_layout.ty
                    ));
                };
                let inst = Instance::expect_resolve(
                    tcx,
                    TypingEnv::fully_monomorphized(),
                    def_id,
                    tcx.instantiate_bound_regions_with_erased(args),
                    self.body.span,
                );
                let fn_abi = tcx
                    .fn_abi_of_instance(
                        TypingEnv::fully_monomorphized()
                            .as_query_input((inst, rustc_middle::ty::List::empty())),
                    )
                    .unwrap_or_else(|e| {
                        tcx.dcx().fatal(format!(
                            "rustc_codegen_utiny: failed to compute FnAbi for reified fn `{inst}`: {e:?}"
                        ))
                    });
                if crate::constant::fn_abi_has_simd(fn_abi) {
                    tcx.dcx().fatal(
                        "rustc_codegen_utiny: cannot reify function pointer for SIMD-vector ABI function",
                    );
                }
                let fid = self.cx.get_or_declare_instance(inst);
                let ptr = self.emit(
                    SsaTypeTable::PTR,
                    Inst::ConstAddr {
                        sym: SymbolRef::Func(fid),
                    },
                );
                self.store_scalar(dest, ptr);
            }
            PointerCoercion::ClosureFnPointer(_) => {
                let TyKind::Closure(def_id, args) = src_layout.ty.kind() else {
                    tcx.dcx().fatal(format!(
                        "rustc_codegen_utiny: ClosureFnPointer on non-Closure `{}`",
                        src_layout.ty
                    ));
                };
                let inst = Instance::resolve_closure(
                    tcx,
                    def_id,
                    args,
                    rustc_middle::ty::ClosureKind::FnOnce,
                );
                let fn_abi = tcx
                    .fn_abi_of_instance(
                        TypingEnv::fully_monomorphized()
                            .as_query_input((inst, rustc_middle::ty::List::empty())),
                    )
                    .unwrap_or_else(|e| {
                        tcx.dcx().fatal(format!(
                            "rustc_codegen_utiny: failed to compute FnAbi for closure fn ptr `{inst}`: {e:?}"
                        ))
                    });
                if crate::constant::fn_abi_has_simd(fn_abi) {
                    tcx.dcx().fatal(
                        "rustc_codegen_utiny: cannot coerce closure to function pointer for SIMD-vector ABI function",
                    );
                }
                let fid = self.cx.get_or_declare_instance(inst);
                let ptr = self.emit(
                    SsaTypeTable::PTR,
                    Inst::ConstAddr {
                        sym: SymbolRef::Func(fid),
                    },
                );
                self.store_scalar(dest, ptr);
            }
            PointerCoercion::Unsize => {
                let src_place = self.eval_operand_to_place(op);
                let src_ptr_ty = src_layout.ty;
                let dst_ptr_ty = dst_layout.ty;
                let src_inner = src_ptr_ty.builtin_deref(true).unwrap_or(src_ptr_ty);
                let dst_inner = dst_ptr_ty.builtin_deref(true).unwrap_or(dst_ptr_ty);
                let data_ptr = if matches!(src_layout.backend_repr, BackendRepr::ScalarPair { .. })
                {
                    self.load_fat_ptr(src_place).0
                } else {
                    self.load_raw(
                        src_place.ptr,
                        SsaTypeTable::PTR,
                        src_place.align,
                        false,
                        None,
                    )
                };
                let meta = match (src_inner.kind(), dst_inner.kind()) {
                    (TyKind::Array(_, n), TyKind::Slice(_)) => {
                        let len = n.try_to_target_usize(tcx).unwrap_or(0);
                        self.const_int(self.usize_ty(), len as u128)
                    }
                    (TyKind::Dynamic(..), TyKind::Dynamic(..)) => {
                        let old_info = self.load_fat_ptr(src_place).1;
                        if let Some(entry_idx) = tcx.supertrait_vtable_slot((src_inner, dst_inner))
                        {
                            let slot_addr =
                                self.gep_bytes(old_info, (entry_idx as u64) * self.cx.ptr_bytes);
                            self.load_raw(
                                slot_addr,
                                SsaTypeTable::PTR,
                                self.cx.ptr_bytes as u32,
                                false,
                                None,
                            )
                        } else {
                            old_info
                        }
                    }
                    (_, TyKind::Dynamic(preds, _)) => {
                        let principal = preds
                            .principal()
                            .map(|p| tcx.instantiate_bound_regions_with_erased(p));
                        let vtable_id = tcx.vtable_allocation((src_inner, principal));
                        let sym = self.cx.resolve_global_alloc(vtable_id);
                        self.emit(SsaTypeTable::PTR, Inst::ConstAddr { sym })
                    }
                    _ => {
                        if let Some((s_tail, d_tail)) = find_unsize_tails(tcx, src_inner, dst_inner)
                        {
                            match (s_tail.kind(), d_tail.kind()) {
                                (TyKind::Array(_, n), TyKind::Slice(_)) => {
                                    let len = n.try_to_target_usize(tcx).unwrap_or(0);
                                    self.const_int(self.usize_ty(), len as u128)
                                }
                                (TyKind::Dynamic(..), TyKind::Dynamic(..)) => {
                                    let old_info = self.load_fat_ptr(src_place).1;
                                    if let Some(entry_idx) =
                                        tcx.supertrait_vtable_slot((s_tail, d_tail))
                                    {
                                        let slot_addr = self.gep_bytes(
                                            old_info,
                                            (entry_idx as u64) * self.cx.ptr_bytes,
                                        );
                                        self.load_raw(
                                            slot_addr,
                                            SsaTypeTable::PTR,
                                            self.cx.ptr_bytes as u32,
                                            false,
                                            None,
                                        )
                                    } else {
                                        old_info
                                    }
                                }
                                (_, TyKind::Dynamic(preds, _)) => {
                                    let principal = preds
                                        .principal()
                                        .map(|p| tcx.instantiate_bound_regions_with_erased(p));
                                    let vtable_id = tcx.vtable_allocation((s_tail, principal));
                                    let sym = self.cx.resolve_global_alloc(vtable_id);
                                    self.emit(SsaTypeTable::PTR, Inst::ConstAddr { sym })
                                }
                                _ if matches!(
                                    src_layout.backend_repr,
                                    BackendRepr::ScalarPair { .. }
                                ) =>
                                {
                                    self.load_fat_ptr(src_place).1
                                }
                                _ => tcx.dcx().fatal(format!(
                                    "rustc_codegen_utiny: unsupported Unsize `{src_ptr_ty}` -> `{dst_ptr_ty}` (tail `{s_tail}` -> `{d_tail}`)"
                                )),
                            }
                        } else if matches!(src_layout.backend_repr, BackendRepr::ScalarPair { .. })
                        {
                            self.load_fat_ptr(src_place).1
                        } else {
                            tcx.dcx().fatal(format!(
                                "rustc_codegen_utiny: unsupported Unsize `{src_ptr_ty}` -> `{dst_ptr_ty}` (no tail)"
                            ))
                        }
                    }
                };
                let meta_ty = self.value_ty(meta);
                self.store_pair(dest, data_ptr, SsaTypeTable::PTR, meta, meta_ty);
            }
            PointerCoercion::MutToConstPointer
            | PointerCoercion::ArrayToPointer
            | PointerCoercion::UnsafeFnPointer => {
                let src = self.eval_operand_to_place(op);
                self.copy_place(dest, src);
            }
        }
    }

    fn lower_binop(
        &mut self,
        dest: PlaceAddr<'tcx>,
        op: MirBinOp,
        lhs_op: &Operand<'tcx>,
        rhs_op: &Operand<'tcx>,
    ) {
        let lhs_layout = self.operand_layout(lhs_op);
        if let BackendRepr::ScalarPair { a: s1, b: s2, .. } = lhs_layout.backend_repr
            && matches!(
                op,
                MirBinOp::Eq
                    | MirBinOp::Ne
                    | MirBinOp::Lt
                    | MirBinOp::Le
                    | MirBinOp::Gt
                    | MirBinOp::Ge
            )
        {
            let is_ptr_or_unsigned = |s: rustc_abi::Scalar| {
                matches!(
                    s.primitive(),
                    Primitive::Pointer(_) | Primitive::Int(_, Signedness::Unsigned)
                )
            };
            let rhs_layout = self.operand_layout(rhs_op);
            let rhs_ok = matches!(
                rhs_layout.backend_repr,
                BackendRepr::ScalarPair { a: r1, b: r2, .. }
                    if is_ptr_or_unsigned(r1) && is_ptr_or_unsigned(r2)
            );
            if !is_ptr_or_unsigned(s1) || !is_ptr_or_unsigned(s2) || !rhs_ok {
                self.cx.tcx.dcx().fatal(format!(
                    "rustc_codegen_utiny: unsupported ScalarPair comparison `{op:?}` on `{}` vs `{}` in `{}`",
                    lhs_layout.ty, rhs_layout.ty, self.instance
                ));
            }
            let lhs_place = self.eval_operand_to_place(lhs_op);
            let rhs_place = self.eval_operand_to_place(rhs_op);
            let (la_raw, lb_raw) = self.load_fat_ptr(lhs_place);
            let (ra_raw, rb_raw) = self.load_fat_ptr(rhs_place);
            let u_ty = self.usize_ty();
            let to_u = |fx: &mut Self, v: ValueId| {
                if fx.value_ty(v) == SsaTypeTable::PTR {
                    fx.emit(u_ty, Inst::PtrToInt { val: v, to: u_ty })
                } else {
                    v
                }
            };
            let la = to_u(self, la_raw);
            let ra = to_u(self, ra_raw);
            let lb = to_u(self, lb_raw);
            let rb = to_u(self, rb_raw);
            let res = match op {
                MirBinOp::Eq => {
                    let ea = self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Eq,
                            lhs: la,
                            rhs: ra,
                        },
                    );
                    let eb = self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Eq,
                            lhs: lb,
                            rhs: rb,
                        },
                    );
                    self.emit(
                        SsaTypeTable::I1,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: ea,
                            rhs: eb,
                        },
                    )
                }
                MirBinOp::Ne => {
                    let na = self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Ne,
                            lhs: la,
                            rhs: ra,
                        },
                    );
                    let nb = self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Ne,
                            lhs: lb,
                            rhs: rb,
                        },
                    );
                    self.emit(
                        SsaTypeTable::I1,
                        Inst::BinOp {
                            op: BinOp::Or,
                            lhs: na,
                            rhs: nb,
                        },
                    )
                }
                _ => {
                    let (a_cmp, b_cmp) = match op {
                        MirBinOp::Lt => (ICmpPred::Ult, ICmpPred::Ult),
                        MirBinOp::Le => (ICmpPred::Ult, ICmpPred::Ule),
                        MirBinOp::Gt => (ICmpPred::Ugt, ICmpPred::Ugt),
                        MirBinOp::Ge => (ICmpPred::Ugt, ICmpPred::Uge),
                        _ => unreachable!(),
                    };
                    let ca = self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: a_cmp,
                            lhs: la,
                            rhs: ra,
                        },
                    );
                    let ea = self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Eq,
                            lhs: la,
                            rhs: ra,
                        },
                    );
                    let cb = self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: b_cmp,
                            lhs: lb,
                            rhs: rb,
                        },
                    );
                    let tie = self.emit(
                        SsaTypeTable::I1,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: ea,
                            rhs: cb,
                        },
                    );
                    self.emit(
                        SsaTypeTable::I1,
                        Inst::BinOp {
                            op: BinOp::Or,
                            lhs: ca,
                            rhs: tie,
                        },
                    )
                }
            };
            self.store_scalar(dest, res);
            return;
        }
        let lhs = self.eval_operand_scalar(lhs_op);
        let rhs = self.eval_operand_scalar(rhs_op);
        let lhs_ty = self.value_ty(lhs);
        let is_float = self.cx.module.types().is_float(lhs_ty);
        let is_signed = matches!(
            lhs_layout.backend_repr,
            BackendRepr::Scalar(s) if matches!(s.primitive(), Primitive::Int(_, Signedness::Signed))
        );
        let bits = self
            .cx
            .module
            .types()
            .int_bits(lhs_ty)
            .unwrap_or(self.cx.ptr_bits);

        match op {
            MirBinOp::AddWithOverflow | MirBinOp::SubWithOverflow | MirBinOp::MulWithOverflow => {
                let bop = match op {
                    MirBinOp::AddWithOverflow => BinOp::Add,
                    MirBinOp::SubWithOverflow => BinOp::Sub,
                    _ => BinOp::Mul,
                };
                let (val, ovf) = self.emit_binop_with_overflow(bop, lhs, rhs, bits, is_signed);
                self.store_pair(dest, val, lhs_ty, ovf, SsaTypeTable::I1);
            }
            MirBinOp::Offset => {
                let pointee = lhs_layout
                    .ty
                    .builtin_deref(true)
                    .unwrap_or(self.cx.tcx.types.u8);
                let elem_size = self.layout_of(pointee).size.bytes();
                let res = if elem_size == 0 {
                    lhs
                } else {
                    let off = self.mul_isize(rhs, elem_size as i64);
                    self.emit(
                        SsaTypeTable::PTR,
                        Inst::Gep {
                            base: lhs,
                            base_ty: SsaTypeTable::I8,
                            indices: vec![GepIndex::Elem(off)],
                        },
                    )
                };
                self.store_scalar(dest, res);
            }
            MirBinOp::Cmp => {
                let res = self.emit_three_way_cmp(lhs, rhs, is_signed);
                self.store_scalar(dest, res);
            }
            MirBinOp::Eq
            | MirBinOp::Ne
            | MirBinOp::Lt
            | MirBinOp::Le
            | MirBinOp::Gt
            | MirBinOp::Ge => {
                let res = if is_float {
                    let pred = match op {
                        MirBinOp::Eq => FCmpPred::Oeq,
                        MirBinOp::Ne => FCmpPred::Une,
                        MirBinOp::Lt => FCmpPred::Olt,
                        MirBinOp::Le => FCmpPred::Ole,
                        MirBinOp::Gt => FCmpPred::Ogt,
                        MirBinOp::Ge => FCmpPred::Oge,
                        _ => unreachable!(),
                    };
                    self.emit(SsaTypeTable::I1, Inst::FCmp { pred, lhs, rhs })
                } else {
                    let (a, b) = if lhs_ty == SsaTypeTable::PTR {
                        let u_ty = self.usize_ty();
                        (
                            self.emit(u_ty, Inst::PtrToInt { val: lhs, to: u_ty }),
                            self.emit(u_ty, Inst::PtrToInt { val: rhs, to: u_ty }),
                        )
                    } else {
                        (lhs, rhs)
                    };
                    let pred = match (op, is_signed) {
                        (MirBinOp::Eq, _) => ICmpPred::Eq,
                        (MirBinOp::Ne, _) => ICmpPred::Ne,
                        (MirBinOp::Lt, true) => ICmpPred::Slt,
                        (MirBinOp::Lt, false) => ICmpPred::Ult,
                        (MirBinOp::Le, true) => ICmpPred::Sle,
                        (MirBinOp::Le, false) => ICmpPred::Ule,
                        (MirBinOp::Gt, true) => ICmpPred::Sgt,
                        (MirBinOp::Gt, false) => ICmpPred::Ugt,
                        (MirBinOp::Ge, true) => ICmpPred::Sge,
                        (MirBinOp::Ge, false) => ICmpPred::Uge,
                        _ => unreachable!(),
                    };
                    self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred,
                            lhs: a,
                            rhs: b,
                        },
                    )
                };
                self.store_scalar(dest, res);
            }
            MirBinOp::Shl | MirBinOp::ShlUnchecked | MirBinOp::Shr | MirBinOp::ShrUnchecked => {
                let s = self.coerce_int(rhs, bits, false);
                let mask = self.const_int(lhs_ty, (bits - 1) as u128);
                let sm = self.emit(
                    lhs_ty,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: s,
                        rhs: mask,
                    },
                );
                let bop = match op {
                    MirBinOp::Shl | MirBinOp::ShlUnchecked => BinOp::Shl,
                    _ if is_signed => BinOp::AShr,
                    _ => BinOp::LShr,
                };
                let res = self.emit(
                    lhs_ty,
                    Inst::BinOp {
                        op: bop,
                        lhs,
                        rhs: sm,
                    },
                );
                self.store_scalar(dest, res);
            }
            _ => {
                let bop = match op {
                    MirBinOp::Add | MirBinOp::AddUnchecked => {
                        if is_float {
                            BinOp::FAdd
                        } else {
                            BinOp::Add
                        }
                    }
                    MirBinOp::Sub | MirBinOp::SubUnchecked => {
                        if is_float {
                            BinOp::FSub
                        } else {
                            BinOp::Sub
                        }
                    }
                    MirBinOp::Mul | MirBinOp::MulUnchecked => {
                        if is_float {
                            BinOp::FMul
                        } else {
                            BinOp::Mul
                        }
                    }
                    MirBinOp::Div => {
                        if is_float {
                            BinOp::FDiv
                        } else if is_signed {
                            BinOp::SDiv
                        } else {
                            BinOp::UDiv
                        }
                    }
                    MirBinOp::Rem => {
                        if is_float {
                            BinOp::FRem
                        } else if is_signed {
                            BinOp::SRem
                        } else {
                            BinOp::URem
                        }
                    }
                    MirBinOp::BitXor => BinOp::Xor,
                    MirBinOp::BitAnd => BinOp::And,
                    MirBinOp::BitOr => BinOp::Or,
                    _ => unreachable!(),
                };
                let res = self.emit(lhs_ty, Inst::BinOp { op: bop, lhs, rhs });
                self.store_scalar(dest, res);
            }
        }
    }

    pub fn emit_binop_with_overflow(
        &mut self,
        op: BinOp,
        lhs: ValueId,
        rhs: ValueId,
        bits: u16,
        is_signed: bool,
    ) -> (ValueId, ValueId) {
        let ty = int_type(&mut self.cx.module, bits);
        let res = self.emit(ty, Inst::BinOp { op, lhs, rhs });
        let zero = self.const_int(ty, 0);
        let ovf = match op {
            BinOp::Add if !is_signed => self.emit(
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred: ICmpPred::Ult,
                    lhs: res,
                    rhs: lhs,
                },
            ),
            BinOp::Sub if !is_signed => self.emit(
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred: ICmpPred::Ult,
                    lhs,
                    rhs,
                },
            ),
            BinOp::Add => {
                let x1 = self.emit(
                    ty,
                    Inst::BinOp {
                        op: BinOp::Xor,
                        lhs,
                        rhs: res,
                    },
                );
                let x2 = self.emit(
                    ty,
                    Inst::BinOp {
                        op: BinOp::Xor,
                        lhs: rhs,
                        rhs: res,
                    },
                );
                let both = self.emit(
                    ty,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: x1,
                        rhs: x2,
                    },
                );
                self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Slt,
                        lhs: both,
                        rhs: zero,
                    },
                )
            }
            BinOp::Sub => {
                let x1 = self.emit(
                    ty,
                    Inst::BinOp {
                        op: BinOp::Xor,
                        lhs,
                        rhs,
                    },
                );
                let x2 = self.emit(
                    ty,
                    Inst::BinOp {
                        op: BinOp::Xor,
                        lhs,
                        rhs: res,
                    },
                );
                let both = self.emit(
                    ty,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: x1,
                        rhs: x2,
                    },
                );
                self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Slt,
                        lhs: both,
                        rhs: zero,
                    },
                )
            }
            BinOp::Mul => {
                if bits <= 64 {
                    let wide_bits = bits * 2;
                    let wide_ty = int_type(&mut self.cx.module, wide_bits);
                    let wl = self.coerce_int(lhs, wide_bits, is_signed);
                    let wr = self.coerce_int(rhs, wide_bits, is_signed);
                    let wp = self.emit(
                        wide_ty,
                        Inst::BinOp {
                            op: BinOp::Mul,
                            lhs: wl,
                            rhs: wr,
                        },
                    );
                    let rt = self.emit(ty, Inst::Trunc { val: wp, to: ty });
                    let rw = self.coerce_int(rt, wide_bits, is_signed);
                    self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Ne,
                            lhs: wp,
                            rhs: rw,
                        },
                    )
                } else {
                    let rhs_nz = self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Ne,
                            lhs: rhs,
                            rhs: zero,
                        },
                    );
                    let div_bb = self.new_block("mul128_div");
                    let ok_bb = self.new_block("mul128_no_ovf");
                    let join_bb = self.new_block("mul128_join");
                    let ovf_slot = self.alloc_temp_bytes(1, 1);
                    let f_val = self.const_bool(false);
                    self.store_raw(ovf_slot, f_val, SsaTypeTable::I1, 1, false, None);
                    self.terminate(Term::CondBr {
                        cond: rhs_nz,
                        then_bb: div_bb,
                        else_bb: ok_bb,
                    });
                    self.cur_bb = div_bb;
                    let o = if is_signed {
                        let neg_one = self.const_int(ty, mask_int(bits, (-1i128) as u128));
                        let min_v = self.const_int(ty, 1u128 << (bits - 1));
                        let l_min = self.emit(
                            SsaTypeTable::I1,
                            Inst::ICmp {
                                pred: ICmpPred::Eq,
                                lhs,
                                rhs: min_v,
                            },
                        );
                        let r_neg1 = self.emit(
                            SsaTypeTable::I1,
                            Inst::ICmp {
                                pred: ICmpPred::Eq,
                                lhs: rhs,
                                rhs: neg_one,
                            },
                        );
                        let bad = self.emit(
                            SsaTypeTable::I1,
                            Inst::BinOp {
                                op: BinOp::And,
                                lhs: l_min,
                                rhs: r_neg1,
                            },
                        );
                        let safe_div_bb = self.new_block("mul128_sdiv");
                        let set_ovf_bb = self.new_block("mul128_sovf");
                        self.terminate(Term::CondBr {
                            cond: bad,
                            then_bb: set_ovf_bb,
                            else_bb: safe_div_bb,
                        });
                        self.cur_bb = set_ovf_bb;
                        let t_val = self.const_bool(true);
                        self.store_raw(ovf_slot, t_val, SsaTypeTable::I1, 1, false, None);
                        self.terminate(Term::Br(join_bb));
                        self.cur_bb = safe_div_bb;
                        let q = self.emit(
                            ty,
                            Inst::BinOp {
                                op: BinOp::SDiv,
                                lhs: res,
                                rhs,
                            },
                        );
                        self.emit(
                            SsaTypeTable::I1,
                            Inst::ICmp {
                                pred: ICmpPred::Ne,
                                lhs: q,
                                rhs: lhs,
                            },
                        )
                    } else {
                        let q = self.emit(
                            ty,
                            Inst::BinOp {
                                op: BinOp::UDiv,
                                lhs: res,
                                rhs,
                            },
                        );
                        self.emit(
                            SsaTypeTable::I1,
                            Inst::ICmp {
                                pred: ICmpPred::Ne,
                                lhs: q,
                                rhs: lhs,
                            },
                        )
                    };
                    self.store_raw(ovf_slot, o, SsaTypeTable::I1, 1, false, None);
                    self.terminate(Term::Br(join_bb));
                    self.cur_bb = ok_bb;
                    self.terminate(Term::Br(join_bb));
                    self.cur_bb = join_bb;
                    self.load_raw(ovf_slot, SsaTypeTable::I1, 1, false, None)
                }
            }
            _ => unreachable!(),
        };
        (res, ovf)
    }

    pub fn emit_three_way_cmp(&mut self, lhs: ValueId, rhs: ValueId, is_signed: bool) -> ValueId {
        let gt_pred = if is_signed {
            ICmpPred::Sgt
        } else {
            ICmpPred::Ugt
        };
        let lt_pred = if is_signed {
            ICmpPred::Slt
        } else {
            ICmpPred::Ult
        };
        let gt = self.emit(
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: gt_pred,
                lhs,
                rhs,
            },
        );
        let lt = self.emit(
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: lt_pred,
                lhs,
                rhs,
            },
        );
        let gt_i8 = self.emit(
            SsaTypeTable::I8,
            Inst::ZExt {
                val: gt,
                to: SsaTypeTable::I8,
            },
        );
        let lt_i8 = self.emit(
            SsaTypeTable::I8,
            Inst::ZExt {
                val: lt,
                to: SsaTypeTable::I8,
            },
        );
        self.emit(
            SsaTypeTable::I8,
            Inst::BinOp {
                op: BinOp::Sub,
                lhs: gt_i8,
                rhs: lt_i8,
            },
        )
    }
}

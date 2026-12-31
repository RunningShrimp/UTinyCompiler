//! MIR place projection, operand materialization, constant writes, and discriminant ops.

use rustc_abi::{Primitive, TagEncoding, TyAndLayout, Variants};
use rustc_middle::mir::interpret::Scalar as InterpScalar;
use rustc_middle::mir::{Const, ConstValue, Operand, Place, PlaceElem};
use rustc_middle::ty::{Ty, TyKind, TypingEnv};
use utiny_ir::ssa::{BinOp, GepIndex, ICmpPred, Inst, SsaType, SsaTypeTable, ValueId};

use crate::types::{
    discriminant_tag_info, int_type, is_ty_packed, is_valid_mem_align, prim_is_signed,
    scalar_int_bits,
};

use super::{FnCtx, PlaceAddr};

impl<'a, 'tcx> FnCtx<'a, 'tcx> {
    pub fn lower_place(&mut self, place: &Place<'tcx>) -> PlaceAddr<'tcx> {
        let mut cur = self.locals[&place.local];
        for elem in place.projection.iter() {
            match elem {
                PlaceElem::Deref => {
                    let pointee_ty = cur.layout.ty.builtin_deref(true).unwrap_or_else(|| {
                        self.cx.tcx.dcx().fatal(format!(
                            "rustc_codegen_utiny: Deref on non-pointer `{}`",
                            cur.layout.ty
                        ))
                    });
                    let pointee_layout = self.layout_of(pointee_ty);
                    let align = is_valid_mem_align(pointee_layout.align.bytes());
                    if pointee_layout.is_unsized() {
                        let (data, meta) = self.load_fat_ptr(cur);
                        cur = PlaceAddr {
                            ptr: data,
                            layout: pointee_layout,
                            align,
                            meta: Some(meta),
                        };
                    } else {
                        let ptr = self.load_raw(cur.ptr, SsaTypeTable::PTR, cur.align, false, None);
                        cur = PlaceAddr {
                            ptr,
                            layout: pointee_layout,
                            align,
                            meta: None,
                        };
                    }
                }
                PlaceElem::Field(field_idx, field_ty) => {
                    let off = cur.layout.fields.offset(field_idx.as_usize()).bytes();
                    let f_layout = self.layout_of(field_ty);
                    let ptr = if off > 0 && cur.layout.is_unsized() && f_layout.is_unsized() {
                        let meta = cur.meta.unwrap_or_else(|| {
                            self.cx.tcx.dcx().fatal(
                                "rustc_codegen_utiny: unsized field projection without metadata",
                            )
                        });
                        let (_, mut tail_align) = crate::intrinsics::compute_unsized_size_and_align(
                            self,
                            f_layout.ty,
                            meta,
                        );
                        if let TyKind::Adt(def, _) = cur.layout.ty.kind()
                            && let Some(pack) = def.repr().pack
                        {
                            let pack_c = self.const_int(self.usize_ty(), pack.bytes() as u128);
                            tail_align = crate::intrinsics::emit_umin(self, tail_align, pack_c);
                        }
                        let off_c = self.const_int(self.usize_ty(), off as u128);
                        let dyn_off = crate::intrinsics::emit_align_up(self, off_c, tail_align);
                        self.emit(
                            SsaTypeTable::PTR,
                            Inst::Gep {
                                base: cur.ptr,
                                base_ty: SsaTypeTable::I8,
                                indices: vec![GepIndex::Elem(dyn_off)],
                            },
                        )
                    } else {
                        self.gep_bytes(cur.ptr, off)
                    };
                    let meta = if f_layout.is_unsized() {
                        cur.meta
                    } else {
                        None
                    };
                    let align = if is_ty_packed(cur.layout.ty) {
                        1
                    } else {
                        is_valid_mem_align(f_layout.align.bytes()).min(cur.align)
                    };
                    cur = PlaceAddr {
                        ptr,
                        layout: f_layout,
                        align,
                        meta,
                    };
                }
                PlaceElem::Index(local) => {
                    let idx_place = self.locals[&local];
                    let idx_val = self.load_scalar(idx_place, self.usize_ty());
                    let elem_layout = self.slice_or_array_elem(cur.layout);
                    let elem_size = elem_layout.size.bytes();
                    let off = self.mul_usize(idx_val, elem_size);
                    let ptr = if elem_size == 0 {
                        cur.ptr
                    } else {
                        self.emit(
                            SsaTypeTable::PTR,
                            Inst::Gep {
                                base: cur.ptr,
                                base_ty: SsaTypeTable::I8,
                                indices: vec![GepIndex::Elem(off)],
                            },
                        )
                    };
                    cur = PlaceAddr {
                        ptr,
                        layout: elem_layout,
                        align: is_valid_mem_align(elem_layout.align.bytes()),
                        meta: None,
                    };
                }
                PlaceElem::ConstantIndex {
                    offset,
                    min_length,
                    from_end,
                } => {
                    let elem_layout = self.slice_or_array_elem(cur.layout);
                    let elem_size = elem_layout.size.bytes();
                    let ptr = if from_end {
                        let len_val = if let TyKind::Array(_, n) = cur.layout.ty.kind() {
                            let c = n.try_to_target_usize(self.cx.tcx).unwrap_or(min_length);
                            self.const_int(self.usize_ty(), c as u128)
                        } else {
                            cur.meta.unwrap_or_else(|| {
                                self.cx.tcx.dcx().fatal(
                                    "rustc_codegen_utiny: ConstantIndex from_end without slice meta",
                                )
                            })
                        };
                        let off_c = self.const_int(self.usize_ty(), offset as u128);
                        let idx = self.emit(
                            self.usize_ty(),
                            Inst::BinOp {
                                op: BinOp::Sub,
                                lhs: len_val,
                                rhs: off_c,
                            },
                        );
                        let byte_off = self.mul_usize(idx, elem_size);
                        self.emit(
                            SsaTypeTable::PTR,
                            Inst::Gep {
                                base: cur.ptr,
                                base_ty: SsaTypeTable::I8,
                                indices: vec![GepIndex::Elem(byte_off)],
                            },
                        )
                    } else {
                        self.gep_bytes(cur.ptr, offset * elem_size)
                    };
                    cur = PlaceAddr {
                        ptr,
                        layout: elem_layout,
                        align: is_valid_mem_align(elem_layout.align.bytes()),
                        meta: None,
                    };
                }
                PlaceElem::Subslice { from, to, from_end } => {
                    let elem_layout = self.slice_or_array_elem(cur.layout);
                    let elem_size = elem_layout.size.bytes();
                    let ptr = self.gep_bytes(cur.ptr, from * elem_size);
                    let meta = if from_end {
                        let orig_len = if let TyKind::Array(_, n) = cur.layout.ty.kind() {
                            let c = n.try_to_target_usize(self.cx.tcx).unwrap_or(0);
                            self.const_int(self.usize_ty(), c as u128)
                        } else {
                            cur.meta.unwrap_or_else(|| {
                                self.cx.tcx.dcx().fatal(
                                    "rustc_codegen_utiny: Subslice from_end without slice meta",
                                )
                            })
                        };
                        let sub = self.const_int(self.usize_ty(), (from + to) as u128);
                        Some(self.emit(
                            self.usize_ty(),
                            Inst::BinOp {
                                op: BinOp::Sub,
                                lhs: orig_len,
                                rhs: sub,
                            },
                        ))
                    } else {
                        None
                    };
                    let sub_ty = place_elem_ty_after_subslice(
                        self.cx.tcx,
                        cur.layout.ty,
                        from,
                        to,
                        from_end,
                    );
                    let sub_layout = self.layout_of(sub_ty);
                    cur = PlaceAddr {
                        ptr,
                        layout: sub_layout,
                        align: is_valid_mem_align(elem_layout.align.bytes()),
                        meta,
                    };
                }
                PlaceElem::Downcast(_, variant_idx) => {
                    let layout_cx = rustc_middle::ty::layout::LayoutCx::new(
                        self.cx.tcx,
                        TypingEnv::fully_monomorphized(),
                    );
                    let var_layout = cur.layout.for_variant(&layout_cx, variant_idx);
                    cur = PlaceAddr {
                        ptr: cur.ptr,
                        layout: var_layout,
                        align: cur.align,
                        meta: cur.meta,
                    };
                }
                PlaceElem::OpaqueCast(ty) | PlaceElem::UnwrapUnsafeBinder(ty) => {
                    let new_layout = self.layout_of(ty);
                    cur = PlaceAddr {
                        ptr: cur.ptr,
                        layout: new_layout,
                        align: cur.align,
                        meta: cur.meta,
                    };
                }
                PlaceElem::PhantomDeref | PlaceElem::Wrap(_) | PlaceElem::View(_) => {
                    self.cx.tcx.dcx().fatal(format!(
                        "rustc_codegen_utiny: unsupported PlaceElem `{elem:?}` in `{}`",
                        self.instance
                    ));
                }
            }
        }
        cur
    }

    fn slice_or_array_elem(
        &self,
        layout: TyAndLayout<'tcx, Ty<'tcx>>,
    ) -> TyAndLayout<'tcx, Ty<'tcx>> {
        let elem_ty = match layout.ty.kind() {
            TyKind::Array(e, _) | TyKind::Slice(e) => e,
            _ => self.cx.tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: expected array/slice, got `{}`",
                layout.ty
            )),
        };
        self.layout_of(elem_ty)
    }

    pub fn eval_operand_to_place(&mut self, op: &Operand<'tcx>) -> PlaceAddr<'tcx> {
        match op {
            Operand::Copy(p) | Operand::Move(p) => self.lower_place(p),
            Operand::Constant(c) => {
                let layout = self.operand_layout(op);
                let val = self.eval_mir_const(c.const_, layout);
                let tmp = self.temp_place(layout);
                self.write_const_value(tmp, val, layout);
                tmp
            }
            Operand::RuntimeChecks(rc) => {
                let layout = self.layout_of(self.cx.tcx.types.bool);
                let tmp = self.temp_place(layout);
                let v = self.const_bool(rc.value(self.cx.tcx.sess));
                self.store_scalar(tmp, v);
                tmp
            }
        }
    }

    pub fn eval_operand_scalar(&mut self, op: &Operand<'tcx>) -> ValueId {
        let place = self.eval_operand_to_place(op);
        let ty = self.try_scalar_ssa_ty(place.layout).unwrap_or_else(|| {
            self.cx.tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: expected scalar operand in `{}` op=`{op:?}`, got `{}` ({:?})",
                self.instance, place.layout.ty, place.layout.backend_repr
            ))
        });
        self.load_scalar(place, ty)
    }

    pub(super) fn eval_mir_const(
        &mut self,
        c: Const<'tcx>,
        layout: TyAndLayout<'tcx, Ty<'tcx>>,
    ) -> ConstValue {
        let inst_c = self.instance.instantiate_mir_and_normalize_erasing_regions(
            self.cx.tcx,
            TypingEnv::fully_monomorphized(),
            rustc_middle::ty::EarlyBinder::bind(self.cx.tcx, c),
        );
        inst_c
            .eval(
                self.cx.tcx,
                TypingEnv::fully_monomorphized(),
                self.body.span,
            )
            .unwrap_or_else(|e| {
                self.cx.tcx.dcx().fatal(format!(
                    "rustc_codegen_utiny: failed to eval const `{inst_c}` (`{}`): {e:?}",
                    layout.ty
                ))
            })
    }

    pub(super) fn write_const_value(
        &mut self,
        dest: PlaceAddr<'tcx>,
        val: ConstValue,
        layout: TyAndLayout<'tcx, Ty<'tcx>>,
    ) {
        if layout.size.bytes() == 0 {
            return;
        }
        match val {
            ConstValue::ZeroSized => {}
            ConstValue::Scalar(scalar) => match scalar {
                InterpScalar::Int(si) => {
                    let bits = si.to_bits(si.size());
                    if let Some(ty) = self.try_scalar_ssa_ty(layout) {
                        let ssa_v = match self.cx.module.types().get(ty) {
                            Some(SsaType::Float(_)) => self.emit(ty, Inst::ConstFloat { ty, bits }),
                            Some(SsaType::Ptr) => {
                                let int_v = self.const_int(self.usize_ty(), bits);
                                self.emit(
                                    SsaTypeTable::PTR,
                                    Inst::IntToPtr {
                                        val: int_v,
                                        to: SsaTypeTable::PTR,
                                    },
                                )
                            }
                            Some(SsaType::Int { .. }) => self.const_int(ty, bits),
                            _ => unreachable!(),
                        };
                        self.store_scalar(dest, ssa_v);
                    } else {
                        let raw_bytes = bits.to_le_bytes();
                        let n = layout.size.bytes() as usize;
                        for (i, &b) in raw_bytes[..n.min(16)].iter().enumerate() {
                            let p = self.gep_bytes(dest.ptr, i as u64);
                            let bv = self.const_int(SsaTypeTable::I8, b as u128);
                            self.store_raw(p, bv, SsaTypeTable::I8, 1, false, None);
                        }
                    }
                }
                InterpScalar::Ptr(ptr, _size) => {
                    let (prov, offset) = ptr.prov_and_relative_offset();
                    let final_ptr = if matches!(
                        self.cx.tcx.global_alloc(prov.alloc_id()),
                        rustc_middle::mir::interpret::GlobalAlloc::TypeId { .. }
                    ) {
                        let int_v = self.const_int(self.usize_ty(), offset.bytes() as u128);
                        self.emit(
                            SsaTypeTable::PTR,
                            Inst::IntToPtr {
                                val: int_v,
                                to: SsaTypeTable::PTR,
                            },
                        )
                    } else {
                        let sym = self.cx.resolve_global_alloc(prov.alloc_id());
                        let base = self.emit(SsaTypeTable::PTR, Inst::ConstAddr { sym });
                        self.gep_bytes(base, offset.bytes())
                    };
                    self.store_scalar(dest, final_ptr);
                }
            },
            ConstValue::Slice { alloc_id, meta } => {
                let sym = self.cx.resolve_global_alloc(alloc_id);
                let ptr = self.emit(SsaTypeTable::PTR, Inst::ConstAddr { sym });
                let len = self.const_int(self.usize_ty(), meta as u128);
                self.store_pair(dest, ptr, SsaTypeTable::PTR, len, self.usize_ty());
            }
            ConstValue::Indirect { alloc_id, offset } => {
                let sym = self.cx.resolve_global_alloc(alloc_id);
                let base = self.emit(SsaTypeTable::PTR, Inst::ConstAddr { sym });
                let src = self.gep_bytes(base, offset.bytes());
                let len = self.const_int(self.usize_ty(), layout.size.bytes() as u128);
                self.emit_void(Inst::Memcpy {
                    dst: dest.ptr,
                    src,
                    len,
                    volatile: false,
                    allow_overlap: false,
                });
            }
        }
    }

    pub fn read_discriminant(
        &mut self,
        place: PlaceAddr<'tcx>,
        dest_layout: TyAndLayout<'tcx, Ty<'tcx>>,
    ) -> ValueId {
        let dest_bits = dest_layout.size.bits() as u16;
        let dest_ty = int_type(&mut self.cx.module, dest_bits);
        let Some((tag_off, tag_prim, encoding)) = discriminant_tag_info(place.layout) else {
            let val = match place.layout.variants {
                Variants::Single { index } => place
                    .layout
                    .ty
                    .discriminant_for_variant(self.cx.tcx, index)
                    .map(|d| d.val)
                    .unwrap_or(0),
                _ => 0,
            };
            return self.const_int(dest_ty, val);
        };

        let tag_ptr = self.gep_bytes(place.ptr, tag_off);
        let tag_bits = scalar_int_bits(tag_prim, self.cx.ptr_bits);
        let tag_ssa = match tag_prim {
            Primitive::Pointer(_) => SsaTypeTable::PTR,
            _ => int_type(&mut self.cx.module, tag_bits),
        };
        let raw_tag = self.load_raw(tag_ptr, tag_ssa, 1, false, None);
        let tag_int_ty = int_type(&mut self.cx.module, tag_bits);
        let tag_val = if tag_ssa == SsaTypeTable::PTR {
            self.emit(
                tag_int_ty,
                Inst::PtrToInt {
                    val: raw_tag,
                    to: tag_int_ty,
                },
            )
        } else {
            raw_tag
        };

        match encoding {
            TagEncoding::Direct => {
                let signed = prim_is_signed(tag_prim);
                self.coerce_int(tag_val, dest_bits, signed)
            }
            TagEncoding::Niche {
                untagged_variant,
                niche_variants,
                niche_start,
            } => {
                let rel = if niche_start == 0 {
                    tag_val
                } else {
                    let ns = self.const_int(tag_int_ty, niche_start);
                    self.emit(
                        tag_int_ty,
                        Inst::BinOp {
                            op: BinOp::Sub,
                            lhs: tag_val,
                            rhs: ns,
                        },
                    )
                };
                let max_rel = niche_variants
                    .last
                    .as_u32()
                    .saturating_sub(niche_variants.start.as_u32());
                let max_c = self.const_int(tag_int_ty, max_rel as u128);
                let in_niche = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ule,
                        lhs: rel,
                        rhs: max_c,
                    },
                );
                let untagged_val = untagged_variant.as_u32() as u128;
                let untagged_c = self.const_int(dest_ty, untagged_val);
                let start_c = self.const_int(dest_ty, niche_variants.start.as_u32() as u128);
                let rel_d = self.coerce_int(rel, dest_bits, false);
                let niche_d = self.emit(
                    dest_ty,
                    Inst::BinOp {
                        op: BinOp::Add,
                        lhs: rel_d,
                        rhs: start_c,
                    },
                );
                self.emit(
                    dest_ty,
                    Inst::Select {
                        cond: in_niche,
                        then_val: niche_d,
                        else_val: untagged_c,
                    },
                )
            }
        }
    }

    pub(super) fn write_discriminant(
        &mut self,
        place: PlaceAddr<'tcx>,
        variant_idx: rustc_abi::VariantIdx,
    ) {
        let Some((tag_off, tag_prim, encoding)) = discriminant_tag_info(place.layout) else {
            return;
        };
        let tag_bits = scalar_int_bits(tag_prim, self.cx.ptr_bits);
        let tag_int_ty = int_type(&mut self.cx.module, tag_bits);
        let tag_ptr = self.gep_bytes(place.ptr, tag_off);
        match encoding {
            TagEncoding::Direct => {
                let d_val = place
                    .layout
                    .ty
                    .discriminant_for_variant(self.cx.tcx, variant_idx)
                    .map(|d| d.val)
                    .unwrap_or(variant_idx.as_u32() as u128);
                let c = self.const_int(tag_int_ty, d_val);
                self.store_raw(tag_ptr, c, tag_int_ty, 1, false, None);
            }
            TagEncoding::Niche {
                untagged_variant,
                niche_variants,
                niche_start,
            } => {
                if variant_idx != untagged_variant {
                    let rel = (variant_idx.as_u32() - niche_variants.start.as_u32()) as u128;
                    let raw = rel.wrapping_add(niche_start);
                    let c = self.const_int(tag_int_ty, raw);
                    self.store_raw(tag_ptr, c, tag_int_ty, 1, false, None);
                }
            }
        }
    }
}

pub(super) fn find_unsize_tails<'tcx>(
    tcx: rustc_middle::ty::TyCtxt<'tcx>,
    src: Ty<'tcx>,
    dst: Ty<'tcx>,
) -> Option<(Ty<'tcx>, Ty<'tcx>)> {
    match (src.kind(), dst.kind()) {
        (TyKind::Adt(s_def, s_args), TyKind::Adt(d_def, d_args)) if s_def == d_def => {
            let env = TypingEnv::fully_monomorphized();
            let var = s_def.non_enum_variant();
            for field in var.fields.iter() {
                let s_f = tcx.normalize_erasing_regions(env, field.ty(tcx, s_args));
                let d_f = tcx.normalize_erasing_regions(env, field.ty(tcx, d_args));
                if s_f != d_f {
                    let both_sized_zst = s_f.is_sized(tcx, env)
                        && d_f.is_sized(tcx, env)
                        && tcx
                            .layout_of(env.as_query_input(s_f))
                            .is_ok_and(|l| l.is_zst())
                        && tcx
                            .layout_of(env.as_query_input(d_f))
                            .is_ok_and(|l| l.is_zst());
                    if both_sized_zst {
                        continue;
                    }
                    return find_unsize_tails(tcx, s_f, d_f).or(Some((s_f, d_f)));
                }
            }
            None
        }
        (TyKind::RawPtr(s_t, _), TyKind::RawPtr(d_t, _))
        | (TyKind::Ref(_, s_t, _), TyKind::Ref(_, d_t, _))
        | (TyKind::Pat(s_t, _), TyKind::Pat(d_t, _)) => find_unsize_tails(tcx, s_t, d_t),
        (TyKind::Tuple(s_elems), TyKind::Tuple(d_elems)) if s_elems.len() == d_elems.len() => {
            let s_f = *s_elems.last()?;
            let d_f = *d_elems.last()?;
            find_unsize_tails(tcx, s_f, d_f).or(Some((s_f, d_f)))
        }
        _ => Some((src, dst)),
    }
}

fn place_elem_ty_after_subslice<'tcx>(
    tcx: rustc_middle::ty::TyCtxt<'tcx>,
    parent_ty: Ty<'tcx>,
    from: u64,
    to: u64,
    from_end: bool,
) -> Ty<'tcx> {
    match parent_ty.kind() {
        TyKind::Array(elem, len) if from_end => {
            let total = len.try_to_target_usize(tcx).unwrap_or(0);
            Ty::new_array(tcx, elem, total.saturating_sub(from + to))
        }
        TyKind::Array(elem, _) => Ty::new_array(tcx, elem, to.saturating_sub(from)),
        TyKind::Slice(elem) => Ty::new_slice(tcx, elem),
        _ => parent_ty,
    }
}

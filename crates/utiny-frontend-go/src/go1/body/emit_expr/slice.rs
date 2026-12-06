use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn emit_slice_expr(&mut self, expr: &Expr, _target_ty: &GoType) -> Go1Result<()> {
        match &expr.kind {
            ExprKind::SliceIndex {
                base,
                index,
                slice_ty,
            } => {
                let bty = base.concrete_ty();
                self.emit_expr(base, &bty)?;
                self.emit_unwrap_to_underlying(&bty);
                let idx_ty = index.ty.clone().unwrap_or(GoType::Int);
                self.emit_expr(index, &idx_ty)?;
                self.emit_unwrap_to_underlying(&idx_ty);
                let sir = self.env.intern_ir(slice_ty);
                self.emit(InstructionV2::SliceGetAt {
                    slice_ty: sir,
                    source: self.span(&index.span),
                });
                Ok(())
            }
            ExprKind::StringIndex { base, index } => {
                let bty = base.concrete_ty();
                self.emit_expr(base, &bty)?;
                self.emit_unwrap_to_underlying(&bty);
                let idx_ty = index.ty.clone().unwrap_or(GoType::Int);
                self.emit_expr(index, &idx_ty)?;
                self.emit_unwrap_to_underlying(&idx_ty);
                self.emit(InstructionV2::StringIndexAt {
                    source: self.span(&index.span),
                });
                Ok(())
            }
            ExprKind::SliceSub {
                base,
                low,
                high,
                max,
                slice_ty,
            } => {
                let bty = base.concrete_ty();
                let bunder_static = self.env.underlying(&bty).clone();
                let s_slot = self.new_local(slice_ty, base.span.clone())?;
                // If slicing an addressable in-memory fixed array (`d.x[:]` or heap-escaped `arr[:]`), alias it in-place!
                let aliased = if matches!(bunder_static, GoType::Array(..)) {
                    match &base.kind {
                        ExprKind::PtrField { base_ptr, path } => {
                            let bp_ty = base_ptr.concrete_ty();
                            self.emit_expr(base_ptr, &bp_ty)?;
                            let mut cur_ptr_ty = bp_ty;
                            for &(sid, fidx) in path {
                                let fty = self.env.structs[sid].fields[fidx].ty.clone();
                                let next_ptr_ty = GoType::Pointer(Box::new(fty));
                                let cur_ir = self.env.intern_ir(&cur_ptr_ty);
                                let next_ir = self.env.intern_ir(&next_ptr_ty);
                                self.emit(InstructionV2::FieldPtr {
                                    ptr_ty: cur_ir,
                                    field_idx: fidx,
                                    out_ptr_ty: next_ir,
                                });
                                cur_ptr_ty = next_ptr_ty;
                            }
                            let sir = self.env.intern_ir(slice_ty);
                            let apir = self.env.intern_ir(&cur_ptr_ty);
                            self.emit(InstructionV2::SliceFromArrayPtr {
                                slice_ty: sir,
                                array_ptr_ty: apir,
                            });
                            self.emit(InstructionV2::StoreLocal(s_slot));
                            true
                        }
                        ExprKind::LoadCell { slot, ty } => {
                            let arr_ptr_ty = GoType::Pointer(Box::new(ty.clone()));
                            let sir = self.env.intern_ir(slice_ty);
                            let apir = self.env.intern_ir(&arr_ptr_ty);
                            self.emit(InstructionV2::LoadLocal(*slot));
                            self.emit(InstructionV2::SliceFromArrayPtr {
                                slice_ty: sir,
                                array_ptr_ty: apir,
                            });
                            self.emit(InstructionV2::StoreLocal(s_slot));
                            true
                        }
                        _ => false,
                    }
                } else {
                    false
                };
                if !aliased {
                    self.emit_expr(base, &bty)?;
                    let bunder = self.emit_unwrap_to_underlying(&bty);
                    if let GoType::Array(_, arr_len) = bunder {
                        let arr_slot = self.new_local(&bunder, base.span.clone())?;
                        self.emit(InstructionV2::StoreLocal(arr_slot));
                        let sir = self.env.intern_ir(slice_ty);
                        let air = self.env.intern_ir(&bunder);
                        let i64_id = self.env.table.i64_id();
                        let sp = self.span(&expr.span);
                        self.emit(InstructionV2::ConstInt {
                            ty: i64_id,
                            bits: arr_len,
                        });
                        self.emit(InstructionV2::ConstInt {
                            ty: i64_id,
                            bits: arr_len,
                        });
                        self.emit(InstructionV2::SliceMakeAt {
                            slice_ty: sir,
                            has_cap: true,
                            source: sp.clone(),
                        });
                        self.emit(InstructionV2::StoreLocal(s_slot));
                        for idx in 0..arr_len {
                            self.emit(InstructionV2::LoadLocal(s_slot));
                            self.emit(InstructionV2::ConstInt {
                                ty: i64_id,
                                bits: idx,
                            });
                            self.emit(InstructionV2::LoadLocal(arr_slot));
                            self.emit(InstructionV2::ConstInt {
                                ty: i64_id,
                                bits: idx,
                            });
                            self.emit(InstructionV2::IndexArrayAt {
                                ty: air,
                                source: sp.clone(),
                            });
                            self.emit(InstructionV2::SliceSetAt {
                                slice_ty: sir,
                                source: sp.clone(),
                            });
                        }
                    } else {
                        self.emit(InstructionV2::StoreLocal(s_slot));
                    }
                }
                self.emit(InstructionV2::LoadLocal(s_slot));
                let i64_id = self.env.table.i64_id();
                if let Some(lo) = low {
                    let lty = lo.ty.clone().unwrap_or(GoType::Int);
                    self.emit_expr(lo, &lty)?;
                } else {
                    self.emit(InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 0,
                    });
                }
                if let Some(hi) = high {
                    let hty = hi.ty.clone().unwrap_or(GoType::Int);
                    self.emit_expr(hi, &hty)?;
                } else {
                    let sir = self.env.intern_ir(slice_ty);
                    self.emit(InstructionV2::LoadLocal(s_slot));
                    self.emit(InstructionV2::SliceLen(sir));
                }
                if let Some(mx) = max {
                    let mty = mx.ty.clone().unwrap_or(GoType::Int);
                    self.emit_expr(mx, &mty)?;
                }
                let sir = self.env.intern_ir(slice_ty);
                self.emit(InstructionV2::SliceSubAt {
                    slice_ty: sir,
                    has_max: max.is_some(),
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::StringSub { base, low, high } => {
                let bty = base.concrete_ty();
                self.emit_expr(base, &bty)?;
                self.emit_unwrap_to_underlying(&bty);
                let s_slot = self.new_local(&GoType::String, base.span.clone())?;
                self.emit(InstructionV2::StoreLocal(s_slot));
                self.emit(InstructionV2::LoadLocal(s_slot));
                let i64_id = self.env.table.i64_id();
                if let Some(lo) = low {
                    let lty = lo.ty.clone().unwrap_or(GoType::Int);
                    self.emit_expr(lo, &lty)?;
                } else {
                    self.emit(InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 0,
                    });
                }
                if let Some(hi) = high {
                    let hty = hi.ty.clone().unwrap_or(GoType::Int);
                    self.emit_expr(hi, &hty)?;
                } else {
                    self.emit(InstructionV2::LoadLocal(s_slot));
                    self.emit(InstructionV2::StringLen);
                }
                self.emit(InstructionV2::StringSliceAt {
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::MapIndex { base, key, map_ty } => {
                let bty = base.concrete_ty();
                let GoType::Map(kty, _) = self.env.underlying(map_ty).clone() else {
                    unreachable!()
                };
                self.emit_expr(base, &bty)?;
                self.emit_unwrap_to_underlying(&bty);
                self.emit_expr(key, &kty)?;
                let mir = self.env.intern_ir(map_ty);
                self.emit(InstructionV2::MapGetAt {
                    map_ty: mir,
                    source: self.span(&expr.span),
                });
                self.emit(InstructionV2::Drop);
                Ok(())
            }
            ExprKind::Index {
                base,
                index,
                array_ty,
            } => {
                let base_ty = base.concrete_ty();
                self.emit_expr(base, &base_ty)?;
                self.emit_unwrap_to_underlying(&base_ty);
                let idx_ty = index.ty.clone().unwrap_or(GoType::Int);
                self.emit_expr(index, &idx_ty)?;
                self.emit_unwrap_to_underlying(&idx_ty);
                let arr_ir = self.env.intern_ir(array_ty);
                self.emit(InstructionV2::IndexArrayAt {
                    ty: arr_ir,
                    source: self.span(&index.span),
                });
                Ok(())
            }
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn emit_expr(&mut self, expr: &Expr, target_ty: &GoType) -> Go1Result<()> {
        if !self.emit_ir
            || self.current_block.is_none()
            || expr.is_poisoned()
            || target_ty.is_poisoned()
        {
            return Ok(());
        }
        // Directional channel narrowing: `chan T` -> `chan<- T` or `<-chan T`
        if let Some(ref actual_ty) = expr.ty {
            if actual_ty != target_ty {
                // Go Spec §Assignability: wrap/unwrap between named type and identical unnamed composite/function type
                let is_unnamed_type = |t: &GoType| {
                    matches!(
                        t,
                        GoType::Func { .. }
                            | GoType::Slice(_)
                            | GoType::Array(..)
                            | GoType::Map(..)
                            | GoType::Chan(..)
                            | GoType::Pointer(_)
                    )
                };
                if matches!(target_ty, GoType::Named(_))
                    && is_unnamed_type(actual_ty)
                    && self.env.underlying(target_ty) == actual_ty
                {
                    self.emit_expr(expr, actual_ty)?;
                    let from_ir = self.env.intern_ir(actual_ty);
                    let to_ir = self.env.intern_ir(target_ty);
                    self.emit(InstructionV2::WrapNamed {
                        from: from_ir,
                        to: to_ir,
                    });
                    return Ok(());
                }
                if matches!(actual_ty, GoType::Named(_))
                    && is_unnamed_type(target_ty)
                    && self.env.underlying(actual_ty) == target_ty
                {
                    self.emit_expr(expr, actual_ty)?;
                    self.emit_unwrap_to_underlying(actual_ty);
                    return Ok(());
                }
                if let (
                    GoType::Chan(e1, ChanDir::Both),
                    GoType::Chan(e2, ChanDir::SendOnly | ChanDir::RecvOnly),
                ) = (
                    self.env.underlying(actual_ty).clone(),
                    self.env.underlying(target_ty).clone(),
                ) {
                    if e1 == e2 {
                        self.emit_expr(expr, actual_ty)?;
                        let from_ir = self.env.intern_ir(actual_ty);
                        let to_ir = self.env.intern_ir(target_ty);
                        self.emit(InstructionV2::CastAt {
                            from: from_ir,
                            to: to_ir,
                            mode: CastMode::ChanToDir,
                            source: self.span(&expr.span),
                        });
                        return Ok(());
                    }
                }
            }
        }
        // Interface boxing / widening when target is an interface and expr is not `nil`
        if let GoType::Interface(dst_iid) = *self.env.underlying(target_ty) {
            if !matches!(expr.kind, ExprKind::Const(ConstValue::Nil)) {
                let actual_ty = expr.concrete_ty();
                if actual_ty != *target_ty {
                    let target_ir = self.env.intern_ir(target_ty);
                    let actual_ir = self.env.intern_ir(&actual_ty);
                    if matches!(self.env.underlying(&actual_ty), GoType::Interface(_)) {
                        self.emit_expr(expr, &actual_ty)?;
                        self.emit(InstructionV2::WidenInterface {
                            src_iface_ty: actual_ir,
                            dst_iface_ty: target_ir,
                        });
                    } else {
                        self.emit_expr(expr, &actual_ty)?;
                        let itable_idx = self.env.check_interface_impl(
                            dst_iid,
                            &actual_ty,
                            self.cursor.file,
                            expr.span.clone(),
                        )?;
                        self.emit(InstructionV2::MakeInterface {
                            iface_ty: target_ir,
                            concrete_ty: actual_ir,
                            itable_idx,
                        });
                    }
                    return Ok(());
                }
            }
        }
        match &expr.kind {
            ExprKind::Error { .. } => Ok(()),
            ExprKind::Const(val) => {
                let under = self.env.underlying(target_ty).clone();
                self.emit_const(val, &under, &expr.span)?;
                self.emit_wrap_from_underlying(target_ty);
                Ok(())
            }
            ExprKind::Load(slot) => {
                self.emit(InstructionV2::LoadLocal(*slot));
                Ok(())
            }
            ExprKind::LoadCell { slot, ty } => {
                let ptr_ty = GoType::Pointer(Box::new(ty.clone()));
                let ptr_ir = self.env.intern_ir(&ptr_ty);
                self.emit(InstructionV2::LoadLocal(*slot));
                self.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::AddrOf(inner) => match &inner.kind {
                ExprKind::LoadCell { slot, .. } => {
                    self.emit(InstructionV2::LoadLocal(*slot));
                    Ok(())
                }
                ExprKind::PtrField { base_ptr, path } => {
                    let bty = base_ptr.concrete_ty();
                    self.emit_expr(base_ptr, &bty)?;
                    let mut cur_ptr_ty = bty;
                    for &(sid, fidx) in path {
                        let cur_ir = self.env.intern_ir(&cur_ptr_ty);
                        let fty = self.env.structs[sid].fields[fidx].ty.clone();
                        let next_ptr_ty = GoType::Pointer(Box::new(fty));
                        let next_ir = self.env.intern_ir(&next_ptr_ty);
                        self.emit(InstructionV2::FieldPtr {
                            ptr_ty: cur_ir,
                            field_idx: fidx,
                            out_ptr_ty: next_ir,
                        });
                        cur_ptr_ty = next_ptr_ty;
                    }
                    Ok(())
                }
                _ => {
                    // Composite literal address `&Pair{...}` -> heap allocate & store
                    let ity = inner.concrete_ty();
                    let ptr_ty = GoType::Pointer(Box::new(ity.clone()));
                    let ptr_ir = self.env.intern_ir(&ptr_ty);
                    let ptr_slot = self.new_local(&ptr_ty, expr.span.clone())?;
                    self.emit(InstructionV2::HeapAllocAt {
                        ptr_ty: ptr_ir,
                        count_on_stack: false,
                        source: self.span(&expr.span),
                    });
                    self.emit(InstructionV2::StoreLocal(ptr_slot));
                    self.emit(InstructionV2::LoadLocal(ptr_slot));
                    self.emit_expr(inner, &ity)?;
                    self.emit(InstructionV2::StorePtrAt {
                        ptr_ty: ptr_ir,
                        volatile: false,
                        atomic: false,
                        source: self.span(&expr.span),
                    });
                    self.emit(InstructionV2::LoadLocal(ptr_slot));
                    Ok(())
                }
            },
            ExprKind::Deref(inner) => {
                let pty = inner.concrete_ty();
                self.emit_expr(inner, &pty)?;
                let ptr_ir = self.env.intern_ir(&pty);
                self.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::PtrField { base_ptr, path } => {
                let bty = base_ptr.concrete_ty();
                self.emit_expr(base_ptr, &bty)?;
                let mut cur_ptr_ty = bty;
                for &(sid, fidx) in path {
                    let cur_ir = self.env.intern_ir(&cur_ptr_ty);
                    let fty = self.env.structs[sid].fields[fidx].ty.clone();
                    let next_ptr_ty = GoType::Pointer(Box::new(fty));
                    let next_ir = self.env.intern_ir(&next_ptr_ty);
                    self.emit(InstructionV2::FieldPtr {
                        ptr_ty: cur_ir,
                        field_idx: fidx,
                        out_ptr_ty: next_ir,
                    });
                    cur_ptr_ty = next_ptr_ty;
                }
                let final_ir = self.env.intern_ir(&cur_ptr_ty);
                self.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: final_ir,
                    volatile: false,
                    atomic: false,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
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
            ExprKind::SliceLit { slice_ty, elems } => {
                let GoType::Slice(elem_ty) = slice_ty else {
                    unreachable!()
                };
                let sir = self.env.intern_ir(slice_ty);
                let i64_id = self.env.table.i64_id();
                self.emit(InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: elems.len() as u64,
                });
                self.emit(InstructionV2::SliceMakeAt {
                    slice_ty: sir,
                    has_cap: false,
                    source: self.span(&expr.span),
                });
                let s_slot = self.new_local(slice_ty, expr.span.clone())?;
                self.emit(InstructionV2::StoreLocal(s_slot));
                for (i, e) in elems.iter().enumerate() {
                    self.emit(InstructionV2::LoadLocal(s_slot));
                    self.emit(InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: i as u64,
                    });
                    self.emit_expr(e, elem_ty)?;
                    self.emit(InstructionV2::SliceSetAt {
                        slice_ty: sir,
                        source: self.span(&e.span),
                    });
                }
                self.emit(InstructionV2::LoadLocal(s_slot));
                Ok(())
            }
            ExprKind::BuiltinNew(ty) => {
                let ptr_ty = GoType::Pointer(Box::new(ty.clone()));
                let ptr_ir = self.env.intern_ir(&ptr_ty);
                self.emit(InstructionV2::HeapAllocAt {
                    ptr_ty: ptr_ir,
                    count_on_stack: false,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::BuiltinNewExpr { elem_ty, init } => {
                let ptr_ty = GoType::Pointer(Box::new(elem_ty.clone()));
                let ptr_ir = self.env.intern_ir(&ptr_ty);
                let pslot = self.new_local(&ptr_ty, expr.span.clone())?;
                let sp = self.span(&expr.span);
                self.emit(InstructionV2::HeapAllocAt {
                    ptr_ty: ptr_ir,
                    count_on_stack: false,
                    source: sp.clone(),
                });
                self.emit(InstructionV2::StoreLocal(pslot));
                self.emit(InstructionV2::LoadLocal(pslot));
                self.emit_expr(init, elem_ty)?;
                self.emit(InstructionV2::StorePtrAt {
                    ptr_ty: ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: sp,
                });
                self.emit(InstructionV2::LoadLocal(pslot));
                Ok(())
            }
            ExprKind::BuiltinRecover => {
                let any_ir = self.env.intern_ir(&GoType::Interface(0));
                self.emit(InstructionV2::Recover { any_ty: any_ir });
                Ok(())
            }
            ExprKind::GenericFuncRef(name) => Err(go1_error(
                self.cursor.file,
                expr.span.clone(),
                "E-TYPE-GENERIC-INFER",
                "type_check",
                format!("cannot use generic function {name:?} without instantiation"),
            )),
            ExprKind::BuiltinMakeSlice { slice_ty, len, cap } => {
                let lty = len.ty.clone().unwrap_or(GoType::Int);
                self.emit_expr(len, &lty)?;
                if let Some(c) = cap {
                    let cty = c.ty.clone().unwrap_or(GoType::Int);
                    self.emit_expr(c, &cty)?;
                }
                let sir = self.env.intern_ir(slice_ty);
                self.emit(InstructionV2::SliceMakeAt {
                    slice_ty: sir,
                    has_cap: cap.is_some(),
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::BuiltinLen(arg) => {
                let aty = arg.concrete_ty();
                self.emit_expr(arg, &aty)?;
                let u = self.emit_unwrap_to_underlying(&aty);
                match u {
                    GoType::String => self.emit(InstructionV2::StringLen),
                    GoType::Slice(_) => {
                        let sir = self.env.intern_ir(&u);
                        self.emit(InstructionV2::SliceLen(sir));
                    }
                    GoType::Map(_, _) => {
                        let mir = self.env.intern_ir(&u);
                        self.emit(InstructionV2::MapLen(mir));
                    }
                    GoType::Chan(_, _) => {
                        let cir = self.env.intern_ir(&u);
                        self.emit(InstructionV2::ChanLen(cir));
                    }
                    _ => unreachable!(),
                }
                Ok(())
            }
            ExprKind::BuiltinCap(arg) => {
                let aty = arg.concrete_ty();
                self.emit_expr(arg, &aty)?;
                let u = self.emit_unwrap_to_underlying(&aty);
                match u {
                    GoType::Slice(_) => {
                        let sir = self.env.intern_ir(&u);
                        self.emit(InstructionV2::SliceCap(sir));
                    }
                    GoType::Chan(_, _) => {
                        let cir = self.env.intern_ir(&u);
                        self.emit(InstructionV2::ChanCap(cir));
                    }
                    _ => unreachable!(),
                }
                Ok(())
            }
            ExprKind::BuiltinMinMax { is_min, args } => {
                let best_slot = self.new_local(target_ty, expr.span.clone())?;
                let cand_slot = self.new_local(target_ty, expr.span.clone())?;
                self.emit_expr(&args[0], target_ty)?;
                self.emit(InstructionV2::StoreLocal(best_slot));
                let ir_ty = self.env.intern_ir(target_ty);
                let cmp_op = if *is_min {
                    CompareOpV2::Lt
                } else {
                    CompareOpV2::Gt
                };
                for arg in &args[1..] {
                    self.emit_expr(arg, target_ty)?;
                    self.emit(InstructionV2::StoreLocal(cand_slot));
                    self.emit(InstructionV2::LoadLocal(cand_slot));
                    self.emit(InstructionV2::LoadLocal(best_slot));
                    self.emit(InstructionV2::CompareAt {
                        ty: ir_ty,
                        op: cmp_op,
                        source: self.span(&expr.span),
                    });
                    let take_blk = self.new_block();
                    let next_blk = self.new_block();
                    self.end_block(TerminatorV2::Branch {
                        if_true: take_blk,
                        if_false: next_blk,
                    });
                    self.current_block = Some(take_blk);
                    self.emit(InstructionV2::LoadLocal(cand_slot));
                    self.emit(InstructionV2::StoreLocal(best_slot));
                    self.end_block(TerminatorV2::Jump { target: next_blk });
                    self.current_block = Some(next_blk);
                }
                self.emit(InstructionV2::LoadLocal(best_slot));
                Ok(())
            }
            ExprKind::BuiltinAppend {
                slice,
                elems,
                slice_ty,
                spread,
            } => {
                let GoType::Slice(elem_ty) = self.env.underlying(slice_ty).clone() else {
                    unreachable!()
                };
                self.emit_expr(slice, slice_ty)?;
                let sir = self.env.intern_ir(slice_ty);
                if *spread {
                    if let Some(src_expr) = elems.first() {
                        let sp = self.span(&src_expr.span);
                        let i64_id = self.env.table.i64_id();
                        let dst_slot = self.new_local(slice_ty, slice.span.clone())?;
                        self.emit(InstructionV2::StoreLocal(dst_slot));
                        let src_ty = src_expr.concrete_ty();
                        let is_str = *self.env.underlying(&src_ty) == GoType::String;
                        let src_slot = self.new_local(&src_ty, src_expr.span.clone())?;
                        self.emit_expr(src_expr, &src_ty)?;
                        self.emit(InstructionV2::StoreLocal(src_slot));
                        let len_slot = self.new_local(&GoType::Int, src_expr.span.clone())?;
                        self.emit(InstructionV2::LoadLocal(src_slot));
                        if is_str {
                            self.emit(InstructionV2::StringLen);
                        } else {
                            self.emit(InstructionV2::SliceLen(sir));
                        }
                        self.emit(InstructionV2::StoreLocal(len_slot));
                        let idx_slot = self.new_local(&GoType::Int, src_expr.span.clone())?;
                        self.emit(InstructionV2::ConstInt {
                            ty: i64_id,
                            bits: 0,
                        });
                        self.emit(InstructionV2::StoreLocal(idx_slot));
                        let head = self.current_block.map(|_| self.new_block());
                        let body_b = self.current_block.map(|_| self.new_block());
                        let done_b = self.current_block.map(|_| self.new_block());
                        self.jump_to(head);
                        self.current_block = head;
                        self.emit(InstructionV2::LoadLocal(idx_slot));
                        self.emit(InstructionV2::LoadLocal(len_slot));
                        self.emit(InstructionV2::CompareAt {
                            ty: i64_id,
                            op: CompareOpV2::Lt,
                            source: sp.clone(),
                        });
                        if let (Some(b), Some(d)) = (body_b, done_b) {
                            self.end_block(TerminatorV2::Branch {
                                if_true: b,
                                if_false: d,
                            });
                        }
                        self.current_block = body_b;
                        self.emit(InstructionV2::LoadLocal(dst_slot));
                        self.emit(InstructionV2::LoadLocal(src_slot));
                        self.emit(InstructionV2::LoadLocal(idx_slot));
                        if is_str {
                            self.emit(InstructionV2::StringIndexAt { source: sp.clone() });
                        } else {
                            self.emit(InstructionV2::SliceGetAt {
                                slice_ty: sir,
                                source: sp.clone(),
                            });
                        }
                        self.emit(InstructionV2::SliceAppendAt {
                            slice_ty: sir,
                            source: sp.clone(),
                        });
                        self.emit(InstructionV2::StoreLocal(dst_slot));
                        self.emit(InstructionV2::LoadLocal(idx_slot));
                        self.emit(InstructionV2::ConstInt {
                            ty: i64_id,
                            bits: 1,
                        });
                        self.emit(InstructionV2::IntOpAt {
                            ty: i64_id,
                            op: IntOp::Add,
                            overflow: OverflowMode::Wrapping,
                            source: sp,
                        });
                        self.emit(InstructionV2::StoreLocal(idx_slot));
                        self.jump_to(head);
                        self.current_block = done_b;
                        self.emit(InstructionV2::LoadLocal(dst_slot));
                    }
                    return Ok(());
                }
                for e in elems {
                    self.emit_expr(e, &elem_ty)?;
                    self.emit(InstructionV2::SliceAppendAt {
                        slice_ty: sir,
                        source: self.span(&e.span),
                    });
                }
                Ok(())
            }
            ExprKind::BuiltinCopy { dst, src, slice_ty } => {
                self.emit_expr(dst, slice_ty)?;
                self.emit_expr(src, slice_ty)?;
                let sir = self.env.intern_ir(slice_ty);
                self.emit(InstructionV2::SliceCopyAt {
                    slice_ty: sir,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::MapMake { map_ty } => {
                let mir = self.env.intern_ir(map_ty);
                self.emit(InstructionV2::MapMake { map_ty: mir });
                Ok(())
            }
            ExprKind::MapLit { map_ty, entries } => {
                let GoType::Map(kty, vty) = self.env.underlying(map_ty).clone() else {
                    unreachable!()
                };
                let mir = self.env.intern_ir(map_ty);
                self.emit(InstructionV2::MapMake { map_ty: mir });
                let mslot = self.new_local(map_ty, expr.span.clone())?;
                self.emit(InstructionV2::StoreLocal(mslot));
                for (k, v) in entries {
                    self.emit(InstructionV2::LoadLocal(mslot));
                    self.emit_expr(k, &kty)?;
                    self.emit_expr(v, &vty)?;
                    self.emit(InstructionV2::MapSetAt {
                        map_ty: mir,
                        source: self.span(&k.span),
                    });
                }
                self.emit(InstructionV2::LoadLocal(mslot));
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
            ExprKind::FuncValue { func_ty, function } => {
                let fir = self.env.intern_ir(func_ty);
                self.emit(InstructionV2::MakeClosure {
                    func_ty: fir,
                    function: *function,
                    env_ptr_ty: None,
                });
                Ok(())
            }
            ExprKind::ClosureLit {
                func_ty,
                function,
                env_struct,
            } => {
                let fir = self.env.intern_ir(func_ty);
                if let Some((sid, ptr_ty, cap_slots)) = env_struct {
                    let struct_ir = self.env.structs[*sid].ir_id;
                    let ptr_ir = self.env.intern_ir(ptr_ty);
                    let env_slot = self.new_local(ptr_ty, expr.span.clone())?;
                    self.emit(InstructionV2::HeapAllocAt {
                        ptr_ty: ptr_ir,
                        count_on_stack: false,
                        source: self.span(&expr.span),
                    });
                    self.emit(InstructionV2::StoreLocal(env_slot));
                    self.emit(InstructionV2::LoadLocal(env_slot));
                    for &(outer_slot, _) in cap_slots {
                        self.emit(InstructionV2::LoadLocal(outer_slot));
                    }
                    self.emit(InstructionV2::MakeStruct { ty: struct_ir });
                    self.emit(InstructionV2::StorePtrAt {
                        ptr_ty: ptr_ir,
                        volatile: false,
                        atomic: false,
                        source: self.span(&expr.span),
                    });
                    self.emit(InstructionV2::LoadLocal(env_slot));
                    self.emit(InstructionV2::MakeClosure {
                        func_ty: fir,
                        function: *function,
                        env_ptr_ty: Some(ptr_ir),
                    });
                } else {
                    self.emit(InstructionV2::MakeClosure {
                        func_ty: fir,
                        function: *function,
                        env_ptr_ty: None,
                    });
                }
                Ok(())
            }
            ExprKind::CallIndirect {
                callee,
                func_ty,
                args,
            } => {
                let under = self.env.underlying(func_ty).clone();
                let GoType::Func { ref params, .. } = under else {
                    unreachable!()
                };
                self.emit_expr(callee, func_ty)?;
                self.emit_unwrap_to_underlying(func_ty);
                let fn_slot = self.new_local(&under, callee.span.clone())?;
                self.emit(InstructionV2::StoreLocal(fn_slot));
                let mut arg_slots = Vec::with_capacity(args.len());
                for (arg, pty) in args.iter().zip(params) {
                    self.emit_expr(arg, pty)?;
                    let s = self.new_local(pty, arg.span.clone())?;
                    self.emit(InstructionV2::StoreLocal(s));
                    arg_slots.push(s);
                }
                self.emit(InstructionV2::LoadLocal(fn_slot));
                for s in arg_slots {
                    self.emit(InstructionV2::LoadLocal(s));
                }
                let fir = self.env.intern_ir(&under);
                self.emit(InstructionV2::CallIndirectAt {
                    func_ty: fir,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::CallMethod {
                receiver,
                auto_addr,
                auto_deref,
                embed_path,
                function,
                param_tys,
                args,
            } => {
                let rty = receiver.concrete_ty();
                if *auto_addr {
                    match &receiver.kind {
                        ExprKind::LoadCell { slot, .. } => {
                            self.emit(InstructionV2::LoadLocal(*slot));
                        }
                        _ => {
                            let ptr_ty = GoType::Pointer(Box::new(rty.clone()));
                            let ptr_ir = self.env.intern_ir(&ptr_ty);
                            let pslot = self.new_local(&ptr_ty, receiver.span.clone())?;
                            self.emit(InstructionV2::HeapAllocAt {
                                ptr_ty: ptr_ir,
                                count_on_stack: false,
                                source: self.span(&receiver.span),
                            });
                            self.emit(InstructionV2::StoreLocal(pslot));
                            self.emit(InstructionV2::LoadLocal(pslot));
                            self.emit_expr(receiver, &rty)?;
                            self.emit(InstructionV2::StorePtrAt {
                                ptr_ty: ptr_ir,
                                volatile: false,
                                atomic: false,
                                source: self.span(&receiver.span),
                            });
                            self.emit(InstructionV2::LoadLocal(pslot));
                        }
                    }
                    let mut cur_ptr_ty = GoType::Pointer(Box::new(rty));
                    for &(sid, fidx) in embed_path {
                        let cur_ir = self.env.intern_ir(&cur_ptr_ty);
                        let fty = self.env.structs[sid].fields[fidx].ty.clone();
                        let next_ptr_ty = GoType::Pointer(Box::new(fty));
                        let next_ir = self.env.intern_ir(&next_ptr_ty);
                        self.emit(InstructionV2::FieldPtr {
                            ptr_ty: cur_ir,
                            field_idx: fidx,
                            out_ptr_ty: next_ir,
                        });
                        cur_ptr_ty = next_ptr_ty;
                    }
                } else {
                    self.emit_expr(receiver, &rty)?;
                    if *auto_deref {
                        let ptr_ir = self.env.intern_ir(&rty);
                        self.emit(InstructionV2::LoadPtrAt {
                            ptr_ty: ptr_ir,
                            volatile: false,
                            atomic: false,
                            source: self.span(&receiver.span),
                        });
                    }
                    for &(sid, fidx) in embed_path {
                        let sir = self.env.structs[sid].ir_id;
                        self.emit(InstructionV2::ProjectField {
                            ty: sir,
                            field_idx: fidx,
                        });
                    }
                }
                for (arg, pty) in args.iter().zip(param_tys) {
                    self.emit_expr(arg, pty)?;
                }
                self.emit(InstructionV2::CallDirect {
                    function: *function,
                });
                Ok(())
            }
            ExprKind::CallInterface {
                receiver,
                iface_ty,
                method_idx,
                param_tys,
                args,
            } => {
                self.emit_expr(receiver, iface_ty)?;
                let rslot = self.new_local(iface_ty, receiver.span.clone())?;
                self.emit(InstructionV2::StoreLocal(rslot));
                let mut arg_slots = Vec::with_capacity(args.len());
                for (arg, pty) in args.iter().zip(param_tys) {
                    self.emit_expr(arg, pty)?;
                    let s = self.new_local(pty, arg.span.clone())?;
                    self.emit(InstructionV2::StoreLocal(s));
                    arg_slots.push(s);
                }
                self.emit(InstructionV2::LoadLocal(rslot));
                for s in arg_slots {
                    self.emit(InstructionV2::LoadLocal(s));
                }
                let iface_ir = self.env.intern_ir(iface_ty);
                self.emit(InstructionV2::CallInterfaceAt {
                    iface_ty: iface_ir,
                    method_idx: *method_idx,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::TypeAssert {
                base,
                src_iface_ty,
                target_ty,
                checked,
            } => {
                self.emit_expr(base, src_iface_ty)?;
                let src_ir = self.env.intern_ir(src_iface_ty);
                let tgt_ir = self.env.intern_ir(target_ty);
                self.emit(InstructionV2::TypeAssertAt {
                    src_iface_ty: src_ir,
                    target_ty: tgt_ir,
                    checked: *checked,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::ChanMake { chan_ty, cap } => {
                let i64_id = self.env.table.i64_id();
                if let Some(c) = cap {
                    let cty = c.ty.clone().unwrap_or(GoType::Int);
                    self.emit_expr(c, &cty)?;
                } else {
                    self.emit(InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 0,
                    });
                }
                let cir = self.env.intern_ir(chan_ty);
                self.emit(InstructionV2::ChanMakeAt {
                    chan_ty: cir,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::ChanRecv {
                chan,
                chan_ty,
                checked,
            } => {
                self.emit_expr(chan, chan_ty)?;
                let u = self.emit_unwrap_to_underlying(chan_ty);
                let cir = self.env.intern_ir(&u);
                self.emit(InstructionV2::ChanRecvAt {
                    chan_ty: cir,
                    checked: *checked,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::CallDirectTyped {
                function,
                param_tys,
                args,
            } => {
                for (arg, pty) in args.iter().zip(param_tys) {
                    self.emit_expr(arg, pty)?;
                }
                self.emit(InstructionV2::CallDirect {
                    function: *function,
                });
                Ok(())
            }
            ExprKind::StdlibIntrinsic {
                op,
                param_tys,
                args,
            } => {
                for (arg, pty) in args.iter().zip(param_tys) {
                    self.emit_expr(arg, pty)?;
                }
                self.emit(InstructionV2::BuiltinAt {
                    op: *op,
                    aux_ty: None,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::Field { base, path } => {
                let base_ty = base.concrete_ty();
                self.emit_expr(base, &base_ty)?;
                self.emit_unwrap_to_underlying(&base_ty);
                for &(sid, fidx) in path {
                    let ir_ty = self.env.structs[sid].ir_id;
                    self.emit(InstructionV2::ProjectField {
                        ty: ir_ty,
                        field_idx: fidx,
                    });
                }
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
            ExprKind::ArrayLit { array_ty, elems } => {
                let GoType::Array(elem_ty, len) = array_ty else {
                    unreachable!()
                };
                let arr_ir = self.env.intern_ir(array_ty);
                let elem_ir = self.env.intern_ir(elem_ty);
                for e in elems {
                    self.emit_expr(e, elem_ty)?;
                }
                for _ in (elems.len() as u64)..*len {
                    self.emit(InstructionV2::ZeroInit(elem_ir));
                }
                self.emit(InstructionV2::MakeArray {
                    ty: arr_ir,
                    len: *len,
                });
                Ok(())
            }
            ExprKind::StructLit { struct_ty, fields } => {
                let GoType::Struct(sid) = *self.env.underlying(struct_ty) else {
                    unreachable!()
                };
                let sdef = self.env.structs[sid].clone();
                for (fdef, opt_e) in sdef.fields.iter().zip(fields) {
                    if let Some(e) = opt_e {
                        self.emit_expr(e, &fdef.ty)?;
                    } else {
                        let fir = self.env.intern_ir(&fdef.ty);
                        self.emit(InstructionV2::ZeroInit(fir));
                    }
                }
                self.emit(InstructionV2::MakeStruct { ty: sdef.ir_id });
                self.emit_wrap_from_underlying(struct_ty);
                Ok(())
            }
            ExprKind::Call { function, args } => self.emit_call(*function, args),
            ExprKind::BuiltinComplex(r, i) => {
                let comp = self
                    .env
                    .underlying(target_ty)
                    .complex_component()
                    .expect("complex");
                self.emit_expr(r, &comp)?;
                self.emit_expr(i, &comp)?;
                let ir_ty = self.env.intern_ir(target_ty);
                self.emit(InstructionV2::ComplexOpAt {
                    ty: ir_ty,
                    op: ComplexOp::Make,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::BuiltinReal(arg) => {
                let cty = arg.concrete_ty();
                self.emit_expr(arg, &cty)?;
                let u = self.emit_unwrap_to_underlying(&cty);
                let ir_ty = self.env.intern_ir(&u);
                self.emit(InstructionV2::ComplexOpAt {
                    ty: ir_ty,
                    op: ComplexOp::Real,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::BuiltinImag(arg) => {
                let cty = arg.concrete_ty();
                self.emit_expr(arg, &cty)?;
                let u = self.emit_unwrap_to_underlying(&cty);
                let ir_ty = self.env.intern_ir(&u);
                self.emit(InstructionV2::ComplexOpAt {
                    ty: ir_ty,
                    op: ComplexOp::Imag,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::Convert { target, inner } => {
                let src_ty = inner.concrete_ty();
                self.emit_expr(inner, &src_ty)?;
                let src_u = self.emit_unwrap_to_underlying(&src_ty);
                let tgt_u = self.env.underlying(target).clone();
                let from_ir = self.env.intern_ir(&src_u);
                let to_ir = self.env.intern_ir(&tgt_u);
                if from_ir != to_ir {
                    let is_bytes =
                        |t: &GoType| matches!(t, GoType::Slice(e) if **e == GoType::Uint8);
                    let is_runes =
                        |t: &GoType| matches!(t, GoType::Slice(e) if **e == GoType::Int32);
                    let mode = if src_u == GoType::String && is_bytes(&tgt_u) {
                        CastMode::StringToBytes
                    } else if is_bytes(&src_u) && tgt_u == GoType::String {
                        CastMode::BytesToString
                    } else if src_u == GoType::String && is_runes(&tgt_u) {
                        CastMode::StringToRunes
                    } else if is_runes(&src_u) && tgt_u == GoType::String {
                        CastMode::RunesToString
                    } else if src_u.is_integer() && tgt_u == GoType::String {
                        CastMode::RuneToString
                    } else if src_u.is_integer() && tgt_u.is_integer() {
                        CastMode::IntToInt
                    } else if src_u.is_integer() && tgt_u.is_float() {
                        CastMode::IntToFloat
                    } else if src_u.is_float() && tgt_u.is_integer() {
                        CastMode::FloatToIntGo
                    } else if src_u.is_float() && tgt_u.is_float() {
                        CastMode::FloatToFloat
                    } else {
                        CastMode::ComplexToComplex
                    };
                    self.emit(InstructionV2::CastAt {
                        from: from_ir,
                        to: to_ir,
                        mode,
                        source: self.span(&expr.span),
                    });
                }
                self.emit_wrap_from_underlying(target);
                Ok(())
            }
            ExprKind::Unary {
                op,
                op_span,
                operand,
            } => {
                self.emit_expr(operand, target_ty)?;
                let u = self.emit_unwrap_to_underlying(target_ty);
                let ir_ty = self.env.intern_ir(&u);
                match op {
                    UnaryOp::Plus => {}
                    UnaryOp::Not => self.emit(InstructionV2::Not),
                    UnaryOp::BitNot => self.emit(InstructionV2::IntOpAt {
                        ty: ir_ty,
                        op: IntOp::BitNot,
                        overflow: OverflowMode::Wrapping,
                        source: self.span(op_span),
                    }),
                    UnaryOp::Neg => {
                        if u.is_complex() {
                            self.emit(InstructionV2::ComplexOpAt {
                                ty: ir_ty,
                                op: ComplexOp::Neg,
                                source: self.span(op_span),
                            });
                        } else if u.is_float() {
                            self.emit(InstructionV2::FloatOpAt {
                                ty: ir_ty,
                                op: FloatOp::Neg,
                                source: self.span(op_span),
                            });
                        } else {
                            self.emit(InstructionV2::IntOpAt {
                                ty: ir_ty,
                                op: IntOp::Neg,
                                overflow: OverflowMode::Wrapping,
                                source: self.span(op_span),
                            });
                        }
                    }
                }
                self.emit_wrap_from_underlying(target_ty);
                Ok(())
            }
            ExprKind::Binary {
                op: BinOp::And,
                left,
                right,
                ..
            } => self.emit_logical(left, right, false),
            ExprKind::Binary {
                op: BinOp::Or,
                left,
                right,
                ..
            } => self.emit_logical(left, right, true),
            ExprKind::Binary {
                op,
                op_span,
                left,
                right,
            } => {
                let (lty, rty) = if matches!(op, BinOp::Shl | BinOp::Shr) {
                    (
                        left.ty.clone().unwrap_or(GoType::Int),
                        right.ty.clone().unwrap_or(GoType::Uint),
                    )
                } else {
                    let common = left
                        .ty
                        .clone()
                        .or_else(|| right.ty.clone())
                        .unwrap_or_else(|| left.concrete_ty());
                    (common.clone(), common)
                };
                let src = self.span(op_span);
                let is_cmp = matches!(
                    op,
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
                );

                self.emit_expr(left, &lty)?;
                if right.can_branch() {
                    let lslot = self.new_local(&lty, left.span.clone())?;
                    self.emit(InstructionV2::StoreLocal(lslot));
                    self.emit_expr(right, &rty)?;
                    let rslot = self.new_local(&rty, right.span.clone())?;
                    self.emit(InstructionV2::StoreLocal(rslot));
                    self.emit(InstructionV2::LoadLocal(lslot));
                    if !is_cmp {
                        self.emit_unwrap_to_underlying(&lty);
                    }
                    self.emit(InstructionV2::LoadLocal(rslot));
                    if !is_cmp {
                        self.emit_unwrap_to_underlying(&rty);
                    }
                } else {
                    if !is_cmp {
                        self.emit_unwrap_to_underlying(&lty);
                    }
                    self.emit_expr(right, &rty)?;
                    if !is_cmp {
                        self.emit_unwrap_to_underlying(&rty);
                    }
                }

                if is_cmp {
                    let cmp = match op {
                        BinOp::Eq => CompareOpV2::Eq,
                        BinOp::Ne => CompareOpV2::Ne,
                        BinOp::Lt => CompareOpV2::Lt,
                        BinOp::Le => CompareOpV2::Le,
                        BinOp::Gt => CompareOpV2::Gt,
                        BinOp::Ge => CompareOpV2::Ge,
                        _ => unreachable!(),
                    };
                    let ir_ty = self.env.intern_ir(&lty);
                    self.emit(InstructionV2::CompareAt {
                        ty: ir_ty,
                        op: cmp,
                        source: src,
                    });
                    return Ok(());
                }

                let under_l = self.env.underlying(&lty).clone();
                let ir_ty = self.env.intern_ir(&under_l);
                if under_l == GoType::String && *op == BinOp::Add {
                    self.emit(InstructionV2::StringConcatAt { source: src });
                    self.emit_wrap_from_underlying(&lty);
                    return Ok(());
                }
                match op {
                    BinOp::BitClear => {
                        self.emit(InstructionV2::IntOpAt {
                            ty: ir_ty,
                            op: IntOp::BitNot,
                            overflow: OverflowMode::Wrapping,
                            source: src.clone(),
                        });
                        self.emit(InstructionV2::IntOpAt {
                            ty: ir_ty,
                            op: IntOp::BitAnd,
                            overflow: OverflowMode::Wrapping,
                            source: src,
                        });
                    }
                    _ if under_l.is_complex() => {
                        let cop = match op {
                            BinOp::Add => ComplexOp::Add,
                            BinOp::Sub => ComplexOp::Sub,
                            BinOp::Mul => ComplexOp::Mul,
                            BinOp::Div => ComplexOp::Div,
                            _ => unreachable!(),
                        };
                        self.emit(InstructionV2::ComplexOpAt {
                            ty: ir_ty,
                            op: cop,
                            source: src,
                        });
                    }
                    _ if under_l.is_float() => {
                        let fop = match op {
                            BinOp::Add => FloatOp::Add,
                            BinOp::Sub => FloatOp::Sub,
                            BinOp::Mul => FloatOp::Mul,
                            BinOp::Div => FloatOp::Div,
                            _ => unreachable!(),
                        };
                        self.emit(InstructionV2::FloatOpAt {
                            ty: ir_ty,
                            op: fop,
                            source: src,
                        });
                    }
                    _ => {
                        let iop = match op {
                            BinOp::Add => IntOp::Add,
                            BinOp::Sub => IntOp::Sub,
                            BinOp::Mul => IntOp::Mul,
                            BinOp::Div => IntOp::Div,
                            BinOp::Rem => IntOp::Rem,
                            BinOp::BitAnd => IntOp::BitAnd,
                            BinOp::BitOr => IntOp::BitOr,
                            BinOp::BitXor => IntOp::BitXor,
                            BinOp::Shl => IntOp::Shl,
                            BinOp::Shr => IntOp::Shr,
                            _ => unreachable!(),
                        };
                        self.emit(InstructionV2::IntOpAt {
                            ty: ir_ty,
                            op: iop,
                            overflow: OverflowMode::Wrapping,
                            source: src,
                        });
                    }
                }
                self.emit_wrap_from_underlying(&lty);
                Ok(())
            }
        }
    }
}

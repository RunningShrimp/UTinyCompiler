use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn emit_builtin_expr(&mut self, expr: &Expr, target_ty: &GoType) -> Go1Result<()> {
        match &expr.kind {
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
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

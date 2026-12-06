use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn emit_call_expr(&mut self, expr: &Expr, _target_ty: &GoType) -> Go1Result<()> {
        match &expr.kind {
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
            ExprKind::Call { function, args } => self.emit_call(*function, args),
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

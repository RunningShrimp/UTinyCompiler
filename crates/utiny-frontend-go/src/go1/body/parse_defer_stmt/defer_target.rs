use super::*;

/// How a deferred call is dispatched once the thunk runs.
pub(super) enum DeferTarget {
    Direct {
        function: usize,
        result_count: usize,
    },
    Indirect {
        callee_ty: GoType,
        result_count: usize,
    },
    Interface {
        iface_ty: GoType,
        method_idx: usize,
        result_count: usize,
    },
}

impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Evaluate the deferred callee and its arguments at the defer site into
    /// local slots, and classify how the thunk dispatches the call.
    pub(super) fn defer_target(
        &mut self,
        call: &Expr,
        span: &Range<usize>,
    ) -> Go1Result<(DeferTarget, Vec<(usize, GoType)>)> {
        let mut eval_slots: Vec<(usize, GoType)> = Vec::new();
        let target = match &call.kind {
            ExprKind::Call { function, args } => {
                let callee_name = self
                    .indices
                    .iter()
                    .find_map(|(name, &i)| (i == *function).then_some(name.as_str()))
                    .expect("callee");
                let fdecl = &self.definitions[callee_name];
                let param_tys: Vec<GoType> = fdecl.params.iter().map(|p| p.ty.clone()).collect();
                let res_cnt = fdecl.results.len();
                for (arg, pty) in args.iter().zip(&param_tys) {
                    let s = self.new_local(pty, arg.span.clone())?;
                    self.emit_expr(arg, pty)?;
                    self.emit(InstructionV2::StoreLocal(s));
                    eval_slots.push((s, pty.clone()));
                }
                DeferTarget::Direct {
                    function: *function,
                    result_count: res_cnt,
                }
            }
            ExprKind::CallDirectTyped {
                function,
                param_tys,
                args,
            } => {
                let res_cnt = if !call.multi.is_empty() {
                    call.multi.len()
                } else if call.ty.as_ref().is_some_and(|t| *t != GoType::Unit) {
                    1
                } else {
                    0
                };
                for (arg, pty) in args.iter().zip(param_tys) {
                    let s = self.new_local(pty, arg.span.clone())?;
                    self.emit_expr(arg, pty)?;
                    self.emit(InstructionV2::StoreLocal(s));
                    eval_slots.push((s, pty.clone()));
                }
                DeferTarget::Direct {
                    function: *function,
                    result_count: res_cnt,
                }
            }
            ExprKind::CallIndirect {
                callee,
                func_ty,
                args,
            } => {
                let GoType::Func { params, results } = self.env.underlying(func_ty).clone() else {
                    unreachable!()
                };
                let cs = self.new_local(func_ty, callee.span.clone())?;
                self.emit_expr(callee, func_ty)?;
                self.emit(InstructionV2::StoreLocal(cs));
                eval_slots.push((cs, func_ty.clone()));
                for (arg, pty) in args.iter().zip(&params) {
                    let s = self.new_local(pty, arg.span.clone())?;
                    self.emit_expr(arg, pty)?;
                    self.emit(InstructionV2::StoreLocal(s));
                    eval_slots.push((s, pty.clone()));
                }
                DeferTarget::Indirect {
                    callee_ty: func_ty.clone(),
                    result_count: results.len(),
                }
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
                // Evaluate receiver + args eagerly
                let rty = receiver.concrete_ty();
                let mut cur_ty = rty.clone();
                if *auto_addr {
                    let addr_expr = Expr {
                        span: receiver.span.clone(),
                        ty: Some(GoType::Pointer(Box::new(rty.clone()))),
                        multi: Vec::new(),
                        kind: ExprKind::AddrOf(receiver.clone()),
                    };
                    cur_ty = GoType::Pointer(Box::new(rty));
                    let rs = self.new_local(&cur_ty, receiver.span.clone())?;
                    self.emit_expr(&addr_expr, &cur_ty)?;
                    self.emit(InstructionV2::StoreLocal(rs));
                    eval_slots.push((rs, cur_ty));
                } else if *auto_deref {
                    let GoType::Pointer(inner) = rty else {
                        unreachable!()
                    };
                    let deref_expr = Expr {
                        span: receiver.span.clone(),
                        ty: Some((*inner).clone()),
                        multi: Vec::new(),
                        kind: ExprKind::Deref(receiver.clone()),
                    };
                    cur_ty = *inner;
                    let rs = self.new_local(&cur_ty, receiver.span.clone())?;
                    self.emit_expr(&deref_expr, &cur_ty)?;
                    self.emit(InstructionV2::StoreLocal(rs));
                    eval_slots.push((rs, cur_ty));
                } else {
                    let _ = embed_path;
                    let rs = self.new_local(&cur_ty, receiver.span.clone())?;
                    self.emit_expr(receiver, &cur_ty)?;
                    self.emit(InstructionV2::StoreLocal(rs));
                    eval_slots.push((rs, cur_ty));
                }
                for (arg, pty) in args.iter().zip(param_tys) {
                    let s = self.new_local(pty, arg.span.clone())?;
                    self.emit_expr(arg, pty)?;
                    self.emit(InstructionV2::StoreLocal(s));
                    eval_slots.push((s, pty.clone()));
                }
                let res_cnt = if !call.multi.is_empty() {
                    call.multi.len()
                } else if call.ty.as_ref().is_some_and(|t| *t != GoType::Unit) {
                    1
                } else {
                    0
                };
                DeferTarget::Direct {
                    function: *function,
                    result_count: res_cnt,
                }
            }
            ExprKind::CallInterface {
                receiver,
                iface_ty,
                method_idx,
                param_tys,
                args,
            } => {
                let rs = self.new_local(iface_ty, receiver.span.clone())?;
                self.emit_expr(receiver, iface_ty)?;
                self.emit(InstructionV2::StoreLocal(rs));
                eval_slots.push((rs, iface_ty.clone()));
                for (arg, pty) in args.iter().zip(param_tys) {
                    let s = self.new_local(pty, arg.span.clone())?;
                    self.emit_expr(arg, pty)?;
                    self.emit(InstructionV2::StoreLocal(s));
                    eval_slots.push((s, pty.clone()));
                }
                let res_cnt = if !call.multi.is_empty() {
                    call.multi.len()
                } else if call.ty.as_ref().is_some_and(|t| *t != GoType::Unit) {
                    1
                } else {
                    0
                };
                DeferTarget::Interface {
                    iface_ty: iface_ty.clone(),
                    method_idx: *method_idx,
                    result_count: res_cnt,
                }
            }
            _ => {
                return Err(go1_error(
                    self.cursor.file,
                    span.clone(),
                    "E-GO1-SYNTAX",
                    "type_check",
                    "defer statement requires a function or method call",
                ));
            }
        };
        Ok((target, eval_slots))
    }
}

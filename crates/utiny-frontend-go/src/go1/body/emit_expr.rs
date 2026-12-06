use super::*;

mod append;
mod binary;
mod builtin;
mod call;
mod chan;
mod literal;
mod place;
mod slice;
mod unary;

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
            ExprKind::Error { .. }
            | ExprKind::Const(_)
            | ExprKind::Load(_)
            | ExprKind::LoadCell { .. }
            | ExprKind::AddrOf(_)
            | ExprKind::Deref(_)
            | ExprKind::PtrField { .. }
            | ExprKind::Field { .. } => self.emit_place_expr(expr, target_ty),
            ExprKind::Index { .. }
            | ExprKind::SliceIndex { .. }
            | ExprKind::StringIndex { .. }
            | ExprKind::SliceSub { .. }
            | ExprKind::StringSub { .. }
            | ExprKind::MapIndex { .. } => self.emit_slice_expr(expr, target_ty),
            ExprKind::ArrayLit { .. }
            | ExprKind::SliceLit { .. }
            | ExprKind::StructLit { .. }
            | ExprKind::MapMake { .. }
            | ExprKind::MapLit { .. }
            | ExprKind::FuncValue { .. }
            | ExprKind::ClosureLit { .. } => self.emit_literal_expr(expr, target_ty),
            ExprKind::BuiltinNew(_)
            | ExprKind::BuiltinNewExpr { .. }
            | ExprKind::BuiltinRecover
            | ExprKind::GenericFuncRef(_)
            | ExprKind::BuiltinMakeSlice { .. }
            | ExprKind::BuiltinLen(_)
            | ExprKind::BuiltinCap(_)
            | ExprKind::BuiltinMinMax { .. }
            | ExprKind::StdlibIntrinsic { .. } => self.emit_builtin_expr(expr, target_ty),
            ExprKind::BuiltinAppend { .. } | ExprKind::BuiltinCopy { .. } => {
                self.emit_append_expr(expr, target_ty)
            }
            ExprKind::Call { .. }
            | ExprKind::CallIndirect { .. }
            | ExprKind::CallMethod { .. }
            | ExprKind::CallInterface { .. }
            | ExprKind::TypeAssert { .. }
            | ExprKind::CallDirectTyped { .. } => self.emit_call_expr(expr, target_ty),
            ExprKind::ChanMake { .. } | ExprKind::ChanRecv { .. } => {
                self.emit_chan_expr(expr, target_ty)
            }
            ExprKind::BuiltinComplex(..)
            | ExprKind::BuiltinReal(_)
            | ExprKind::BuiltinImag(_)
            | ExprKind::Convert { .. }
            | ExprKind::Unary { .. } => self.emit_unary_expr(expr, target_ty),
            ExprKind::Binary { .. } => self.emit_binary_expr(expr, target_ty),
        }
    }
}

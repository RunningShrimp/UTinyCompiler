use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn emit_literal_expr(&mut self, expr: &Expr, _target_ty: &GoType) -> Go1Result<()> {
        match &expr.kind {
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
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

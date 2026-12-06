use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Lower `ptr->bitfield = value` / `ptr->bitfield op= value`; returns
    /// `None` when the left-hand side is not a bit-field arrow access.
    pub(super) fn lower_bitfield_arrow_assignment(
        &mut self,
        lhs: &Expr,
        compound: Option<BinOp>,
        rhs: &Expr,
        span: &Range<usize>,
    ) -> C11Result<Option<C11Type>> {
        let Expr::Arrow(base, fname, aspan) = lhs else {
            return Ok(None);
        };
        let bf_info = match self.infer_generic_ctrl_type(base) {
            Ok(C11Type::Pointer { target, .. }) => match *target {
                C11Type::Struct(sid) => {
                    self.env
                        .resolve_member_path(false, sid, fname)
                        .and_then(|path| {
                            if path.len() == 1 {
                                let (u, aid, fi, ref fty) = path[0];
                                if !u && self.env.structs[aid].fields[fi].bitfield.is_some() {
                                    return Some((aid, fi, fty.clone()));
                                }
                            }
                            None
                        })
                }
                _ => None,
            },
            _ => None,
        };
        let Some((sid, fidx, fty)) = bf_info else {
            return Ok(None);
        };
        self.check_null_pointer_deref(base, aspan)?;
        let pty = self.lower_expr_decayed(base)?;
        let C11Type::Pointer { quals, .. } = pty else {
            unreachable!()
        };
        if quals.is_const {
            return Err(c11_error(
                self.file,
                lhs.span(),
                "E-TYPE-CONST-WRITE",
                "type_check",
                "cannot assign to const-qualified bit-field",
            ));
        }
        let ptr_ir = self.env.intern_ir(&pty);
        let ptr_slot = self.alloc_slot(&pty, base.span())?;
        self.emit(InstructionV2::StoreLocal(ptr_slot));
        let struct_ir = self.env.structs[sid].ir_id;
        let val_slot = self.alloc_slot(&fty, span.clone())?;
        if let Some(op) = compound {
            let old_ty = fty.clone();
            let old_slot = self.alloc_slot(&old_ty, span.clone())?;
            self.emit(InstructionV2::LoadLocal(ptr_slot));
            self.emit(InstructionV2::LoadPtrAt {
                ptr_ty: ptr_ir,
                volatile: quals.is_volatile,
                atomic: quals.is_atomic,
                source: self.span(aspan),
            });
            self.emit(InstructionV2::ProjectField {
                ty: struct_ir,
                field_idx: fidx,
            });
            self.emit(InstructionV2::StoreLocal(old_slot));
            let rty = self.lower_expr_decayed(rhs)?;
            let rslot = self.alloc_slot(&rty, rhs.span())?;
            self.emit(InstructionV2::StoreLocal(rslot));
            let common = C11Type::usual_arith_conv(&old_ty, &rty, self.env);
            self.emit(InstructionV2::LoadLocal(old_slot));
            self.emit_implicit_convert(&old_ty, &common, span)?;
            self.emit(InstructionV2::LoadLocal(rslot));
            self.emit_implicit_convert(&rty, &common, &rhs.span())?;
            let iop = match op {
                BinOp::Add => IntOp::Add,
                BinOp::Sub => IntOp::Sub,
                BinOp::Mul => IntOp::Mul,
                BinOp::Div => IntOp::Div,
                BinOp::Rem => IntOp::Rem,
                BinOp::Shl => IntOp::Shl,
                BinOp::Shr => IntOp::Shr,
                BinOp::BitAnd => IntOp::BitAnd,
                BinOp::BitXor => IntOp::BitXor,
                BinOp::BitOr => IntOp::BitOr,
                _ => unreachable!(),
            };
            let cir = self.env.intern_ir(&common);
            let ovf = self.int_overflow(&common);
            self.emit(InstructionV2::IntOpAt {
                ty: cir,
                op: iop,
                overflow: ovf,
                source: self.span(span),
            });
            self.emit_implicit_convert(&common, &fty, span)?;
        } else {
            self.lower_expr_converted(rhs, &fty)?;
        }
        self.emit(InstructionV2::StoreLocal(val_slot));
        self.emit(InstructionV2::LoadLocal(ptr_slot));
        self.emit(InstructionV2::LoadLocal(ptr_slot));
        self.emit(InstructionV2::LoadPtrAt {
            ptr_ty: ptr_ir,
            volatile: quals.is_volatile,
            atomic: quals.is_atomic,
            source: self.span(aspan),
        });
        self.emit(InstructionV2::LoadLocal(val_slot));
        self.emit(InstructionV2::SetField {
            ty: struct_ir,
            field_idx: fidx,
        });
        self.emit(InstructionV2::StorePtrAt {
            ptr_ty: ptr_ir,
            volatile: quals.is_volatile,
            atomic: quals.is_atomic,
            source: self.span(span),
        });
        self.emit(InstructionV2::LoadLocal(val_slot));
        Ok(Some(fty))
    }
}

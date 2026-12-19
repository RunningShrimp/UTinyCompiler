use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Lower a store into a bit-field reached through a pointer —
    /// `ptr->bitfield`, `base->mid.bitfield`, `(*p).mid.bitfield`,
    /// `arr[i].bits.p` — as a read-modify-write of the aggregate that
    /// holds it; returns `None` when the left-hand side is not such a
    /// store.
    pub(super) fn lower_bitfield_arrow_assignment(
        &mut self,
        lhs: &Expr,
        compound: Option<BinOp>,
        rhs: &Expr,
        span: &Range<usize>,
    ) -> C11Result<Option<C11Type>> {
        // The aggregate that directly holds the bit-field leaf. `ptr->leaf`
        // yields the pointer value of `ptr`; when the leaf sits behind a `.`
        // on a memory-rooted container (`dev->kobj.uevent_suppress = val`,
        // `gate->bits.p = 1`, `arr[i].bits.p ^= 1`, W9L-C1) it is the address
        // of that container. A container on the value path (a plain local)
        // keeps the value lowering of lower_assignment.
        let (base, fname, leaf_span, via_addr) = match lhs {
            Expr::Arrow(base, fname, aspan) => (base, fname, aspan, false),
            Expr::Field(base, fname, fspan) if self.lvalue_root_uses_memory(base) => {
                (base, fname, fspan, true)
            }
            _ => return Ok(None),
        };
        let bf_info = match self.infer_generic_ctrl_type(base) {
            Ok(C11Type::Pointer { target, .. }) => {
                direct_bitfield_member(&target, fname, &*self.env)
            }
            Ok(ty @ C11Type::Struct(_)) if via_addr => {
                direct_bitfield_member(&ty, fname, &*self.env)
            }
            _ => None,
        };
        let Some((sid, fidx, fty)) = bf_info else {
            return Ok(None);
        };
        let pty = if via_addr {
            self.lower_addr_of(base, leaf_span)?
        } else {
            self.check_null_pointer_deref(base, leaf_span)?;
            self.lower_expr_decayed(base)?
        };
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
                source: self.span(leaf_span),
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
            source: self.span(leaf_span),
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

/// `(struct id, field index, field type)` when `name` is a direct
/// bit-field member of the struct type `ty`.
fn direct_bitfield_member(
    ty: &C11Type,
    name: &str,
    env: &C11TypeEnv,
) -> Option<(usize, usize, C11Type)> {
    let C11Type::Struct(sid) = ty else {
        return None;
    };
    let path = env.resolve_member_path(false, *sid, name)?;
    if path.len() != 1 {
        return None;
    }
    let (is_union, agg_id, fidx, fty) = &path[0];
    if *is_union || env.structs[*agg_id].fields[*fidx].bitfield.is_none() {
        return None;
    }
    Some((*agg_id, *fidx, fty.clone()))
}

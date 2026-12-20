use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Lower a store into a bit-field reached through a pointer —
    /// `ptr->bitfield`, `base->mid.bitfield`, `(*p).mid.bitfield`,
    /// `arr[i].bits.p`, and anonymous struct/union paths
    /// (`struct_group(priv_flags_fast, unsigned long priv_flags:32; ...)`) —
    /// as a read-modify-write of the aggregate that holds it.
    pub(super) fn lower_bitfield_arrow_assignment(
        &mut self,
        lhs: &Expr,
        compound: Option<BinOp>,
        rhs: &Expr,
        span: &Range<usize>,
    ) -> C11Result<Option<C11Type>> {
        let (base, fname, leaf_span, via_addr) = match lhs {
            Expr::Arrow(base, fname, aspan) => (base, fname, aspan, false),
            Expr::Field(base, fname, fspan) if self.lvalue_root_uses_memory(base) => {
                (base, fname, fspan, true)
            }
            _ => return Ok(None),
        };
        let bf_path = match self.infer_generic_ctrl_type(base) {
            Ok(C11Type::Pointer { target, .. }) => bitfield_member_path(&target, fname, &*self.env),
            Ok(ty) if via_addr && matches!(ty, C11Type::Struct(_) | C11Type::Union(_)) => {
                bitfield_member_path(&ty, fname, &*self.env)
            }
            _ => None,
        };
        let Some((root_ty, path)) = bf_path else {
            return Ok(None);
        };
        let Some((leaf_union, leaf_agg_id, _leaf_fidx, fty)) = path.last().cloned() else {
            return Ok(None);
        };
        if leaf_union {
            return Ok(None);
        }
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
        let struct_ir = self.env.structs[leaf_agg_id].ir_id;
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
            for (step_union, step_agg, step_fidx, _) in path.iter() {
                let agg_ir = if *step_union {
                    self.env.unions[*step_agg].ir_id
                } else {
                    self.env.structs[*step_agg].ir_id
                };
                if *step_union {
                    self.emit(InstructionV2::ReadUnionFieldAt {
                        ty: agg_ir,
                        field_idx: *step_fidx,
                        source: self.span(leaf_span),
                    });
                } else {
                    self.emit(InstructionV2::ProjectField {
                        ty: agg_ir,
                        field_idx: *step_fidx,
                    });
                }
            }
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
        // Disassemble the outer aggregate along the member path into
        // container slots, then rebuild it upward with the new bit-field.
        self.emit(InstructionV2::LoadLocal(ptr_slot));
        self.emit(InstructionV2::LoadPtrAt {
            ptr_ty: ptr_ir,
            volatile: quals.is_volatile,
            atomic: quals.is_atomic,
            source: self.span(leaf_span),
        });
        let mut owner_ty = root_ty;
        let mut levels: Vec<(usize, bool, usize, C11Type)> = Vec::with_capacity(path.len());
        for (i, (step_union, step_agg, step_fidx, step_fty)) in path.iter().enumerate() {
            let slot = self.alloc_slot(&owner_ty, span.clone())?;
            self.emit(InstructionV2::StoreLocal(slot));
            levels.push((slot, *step_union, *step_fidx, owner_ty.clone()));
            if i + 1 < path.len() {
                let agg_ir = if *step_union {
                    self.env.unions[*step_agg].ir_id
                } else {
                    self.env.structs[*step_agg].ir_id
                };
                self.emit(InstructionV2::LoadLocal(slot));
                if *step_union {
                    self.emit(InstructionV2::ReadUnionFieldAt {
                        ty: agg_ir,
                        field_idx: *step_fidx,
                        source: self.span(leaf_span),
                    });
                } else {
                    self.emit(InstructionV2::ProjectField {
                        ty: agg_ir,
                        field_idx: *step_fidx,
                    });
                }
                owner_ty = step_fty.clone();
            }
        }
        let Some((holder_slot, _holder_union, holder_fidx, holder_ty)) = levels.pop() else {
            return Ok(None);
        };
        let holder_ir = if let C11Type::Struct(hsid) = holder_ty {
            self.env.structs[hsid].ir_id
        } else {
            struct_ir
        };
        self.emit(InstructionV2::LoadLocal(holder_slot));
        self.emit(InstructionV2::LoadLocal(val_slot));
        self.emit(InstructionV2::SetField {
            ty: holder_ir,
            field_idx: holder_fidx,
        });
        let updated_holder = self.alloc_slot(&holder_ty, span.clone())?;
        self.emit(InstructionV2::StoreLocal(updated_holder));
        let mut child_slot = updated_holder;
        while let Some((parent_slot, step_union, step_fidx, parent_ty)) = levels.pop() {
            let parent_ir = self.env.intern_ir(&parent_ty);
            self.emit(InstructionV2::LoadLocal(parent_slot));
            self.emit(InstructionV2::LoadLocal(child_slot));
            if step_union {
                self.emit(InstructionV2::WriteUnionFieldAt {
                    ty: parent_ir,
                    field_idx: step_fidx,
                    source: self.span(leaf_span),
                });
            } else {
                self.emit(InstructionV2::SetField {
                    ty: parent_ir,
                    field_idx: step_fidx,
                });
            }
            let updated_parent = self.alloc_slot(&parent_ty, span.clone())?;
            self.emit(InstructionV2::StoreLocal(updated_parent));
            child_slot = updated_parent;
        }
        self.emit(InstructionV2::LoadLocal(ptr_slot));
        self.emit(InstructionV2::LoadLocal(child_slot));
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

/// Owner type and member path from `ty` to a bit-field leaf.
type BitfieldPath = (C11Type, Vec<(bool, usize, usize, C11Type)>);

/// Member path from `ty` to a bit-field leaf (may cross anonymous
/// struct/union members; the last step must be a struct bit-field).
fn bitfield_member_path(ty: &C11Type, name: &str, env: &C11TypeEnv) -> Option<BitfieldPath> {
    let (is_union, root_id) = match ty {
        C11Type::Struct(sid) => (false, *sid),
        C11Type::Union(uid) => (true, *uid),
        _ => return None,
    };
    let path = env.resolve_member_path(is_union, root_id, name)?;
    let (is_union, agg_id, fidx, _) = path.last()?;
    if *is_union || env.structs[*agg_id].fields[*fidx].bitfield.is_none() {
        return None;
    }
    Some((ty.clone(), path))
}

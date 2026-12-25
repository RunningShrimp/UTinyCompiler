use super::support::TypedReg;

use super::*;

impl Lowerer<'_> {
    pub(super) fn lower_inst_make(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::MakeArray { ty, len } => {
                let (elem, _) = self.array_parts(*ty)?;
                let mut elems = Vec::with_capacity(*len as usize);
                for _ in 0..(*len as usize) {
                    elems.push(self.pop(stack, "MakeArray")?);
                }
                elems.reverse();
                let base = self.alloca_value(*ty)?;
                let esize = self.size_of(elem)?;
                for (i, e) in elems.iter().enumerate() {
                    let addr = self.gep_const(base, (i as u64) * esize);
                    self.store_value(elem, addr, e.reg)?;
                }
                stack.push(TypedReg { reg: base, ty: *ty });
            }
            InstructionV2::MakeStruct { ty } => {
                let fields = self.struct_field_specs(*ty)?;
                let mut vals = Vec::with_capacity(fields.len());
                for _ in 0..fields.len() {
                    vals.push(self.pop(stack, "MakeStruct")?);
                }
                vals.reverse();
                let base = self.alloca_value(*ty)?;
                if fields.iter().any(|(_, _, bf)| bf.is_some()) {
                    let size = self.size_of(*ty)?;
                    self.memset_zero(base, size);
                }
                for ((fty, off, bf), v) in fields.iter().zip(vals.iter()) {
                    match bf {
                        Some(bf) => self.store_bitfield(base, v.reg, *bf, *fty)?,
                        None => {
                            let addr = self.gep_const(base, *off);
                            self.store_value(*fty, addr, v.reg)?;
                        }
                    }
                }
                stack.push(TypedReg { reg: base, ty: *ty });
            }
            InstructionV2::MakeUnion { ty, field_idx } => {
                let (fty, off) = self.union_field(*ty, *field_idx)?;
                let v = self.pop(stack, "MakeUnion")?;
                let base = self.alloca_value(*ty)?;
                let addr = self.gep_const(base, off);
                self.store_value(fty, addr, v.reg)?;
                stack.push(TypedReg { reg: base, ty: *ty });
            }
            _ => unreachable!("lower_inst_make handles only aggregate constructors"),
        }
        Ok(())
    }

    pub(super) fn lower_inst_array(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::IndexArrayAt { ty, .. } => {
                let (elem, len) = self.array_parts(*ty)?;
                let idx = self.pop(stack, "IndexArrayAt index")?;
                let base = self.pop(stack, "IndexArrayAt array")?;
                self.guard_index(idx, len)?;
                let esize = self.size_of(elem)?;
                let addr = self.gep_scaled(base.reg, idx.reg, esize);
                let v = self.load_value(elem, addr)?;
                stack.push(TypedReg { reg: v, ty: elem });
            }
            InstructionV2::SetArrayElemAt { ty, .. } => {
                let (elem, len) = self.array_parts(*ty)?;
                let val = self.pop(stack, "SetArrayElemAt value")?;
                let idx = self.pop(stack, "SetArrayElemAt index")?;
                let base = self.pop(stack, "SetArrayElemAt array")?;
                self.guard_index(idx, len)?;
                let esize = self.size_of(elem)?;
                let addr = self.gep_scaled(base.reg, idx.reg, esize);
                self.store_value(elem, addr, val.reg)?;
                stack.push(TypedReg {
                    reg: base.reg,
                    ty: *ty,
                });
            }
            _ => unreachable!("lower_inst_array handles only array element access"),
        }
        Ok(())
    }

    pub(super) fn lower_inst_field(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::ProjectField { ty, field_idx } => {
                let (fty, off, bf) = self.struct_field_spec(*ty, *field_idx)?;
                let base = self.pop(stack, "ProjectField")?;
                let v = match bf {
                    Some(bf) => self.load_bitfield(base.reg, bf, fty)?,
                    None => {
                        let addr = self.gep_const(base.reg, off);
                        self.load_value(fty, addr)?
                    }
                };
                stack.push(TypedReg { reg: v, ty: fty });
            }
            InstructionV2::SetField { ty, field_idx } => {
                let (fty, off, bf) = self.struct_field_spec(*ty, *field_idx)?;
                let val = self.pop(stack, "SetField value")?;
                let base = self.pop(stack, "SetField struct")?;
                match bf {
                    Some(bf) => self.store_bitfield(base.reg, val.reg, bf, fty)?,
                    None => {
                        let addr = self.gep_const(base.reg, off);
                        self.store_value(fty, addr, val.reg)?;
                    }
                }
                stack.push(TypedReg {
                    reg: base.reg,
                    ty: *ty,
                });
            }
            InstructionV2::FieldPtr {
                ptr_ty,
                field_idx,
                out_ptr_ty,
            } => {
                let target = self.pointee(*ptr_ty)?;
                let is_struct = matches!(self.kind(target)?, TypeKind::Struct { .. });
                let (_, off) = if is_struct {
                    let (_, off, bf) = self.struct_field_spec(target, *field_idx)?;
                    if bf.is_some() {
                        return Err(super::support::unsupported_type(
                            "the address of a bit-field cannot be projected to LIR",
                        ));
                    }
                    (None, off)
                } else {
                    let (fty, off) = self.union_field(target, *field_idx)?;
                    (Some(fty), off)
                };
                let base = self.pop(stack, "FieldPtr")?;
                let addr = self.gep_const(base.reg, off);
                stack.push(TypedReg {
                    reg: addr,
                    ty: *out_ptr_ty,
                });
            }
            _ => unreachable!("lower_inst_field handles only field projection"),
        }
        Ok(())
    }

    pub(super) fn lower_inst_union(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::ReadUnionFieldAt { ty, field_idx, .. } => {
                let (fty, off) = self.union_field(*ty, *field_idx)?;
                let base = self.pop(stack, "ReadUnionFieldAt")?;
                let addr = self.gep_const(base.reg, off);
                let v = self.load_value(fty, addr)?;
                stack.push(TypedReg { reg: v, ty: fty });
            }
            InstructionV2::WriteUnionFieldAt { ty, field_idx, .. } => {
                let (fty, off) = self.union_field(*ty, *field_idx)?;
                let val = self.pop(stack, "WriteUnionFieldAt value")?;
                let base = self.pop(stack, "WriteUnionFieldAt union")?;
                let addr = self.gep_const(base.reg, off);
                self.store_value(fty, addr, val.reg)?;
                stack.push(TypedReg {
                    reg: base.reg,
                    ty: *ty,
                });
            }
            _ => unreachable!("lower_inst_union handles only union field access"),
        }
        Ok(())
    }
}

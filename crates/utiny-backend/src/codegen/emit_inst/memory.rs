use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    pub(super) fn emit_memory_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::LoadLocal(slot) => {
                let (ty, ptr) =
                    self.locals
                        .get(*slot)
                        .and_then(|l| l.clone())
                        .ok_or_else(|| {
                            native_codegen_error("E-IR-LOCAL", "local slot not declared", "")
                        })?;
                let llvm_ty = self.llvm_ty(ty)?;
                let align = self.ctx.align_of(ty);
                let v = self.v();
                self.line(format!("{v} = load {llvm_ty}, ptr {ptr}, align {align}"));
                // Propagate any recorded fn index from the local slot to the new SSA value.
                if let Some(&fidx) = self.fn_slot_to_idx.get(slot) {
                    self.fn_val_to_idx.insert(v.clone(), fidx);
                }
                self.push(ty, v);
            }
            InstructionV2::StoreLocal(slot) => {
                let (ty, val) = self.pop()?;
                let (lty, ptr) =
                    self.locals
                        .get(*slot)
                        .and_then(|l| l.clone())
                        .ok_or_else(|| {
                            native_codegen_error("E-IR-LOCAL", "local slot not declared", "")
                        })?;
                debug_assert_eq!(
                    ty, lty,
                    "StoreLocal slot {slot} type mismatch in fn `{}`",
                    self.ir.functions[self.fn_idx].name
                );
                // Record any fn index carried by the stored value onto the slot.
                if let Some(&fidx) = self.fn_val_to_idx.get(&val) {
                    self.fn_slot_to_idx.insert(*slot, fidx);
                } else {
                    self.fn_slot_to_idx.remove(slot);
                }
                let llvm_ty = self.llvm_ty(lty)?;
                let align = self.ctx.align_of(lty);
                self.line(format!("store {llvm_ty} {val}, ptr {ptr}, align {align}"));
            }
            InstructionV2::Drop => {
                let _ = self.pop()?;
            }
            InstructionV2::MakeArray { ty, len } => {
                let llvm_ty = self.llvm_ty(*ty)?;
                let mut elems = Vec::with_capacity(*len as usize);
                for _ in 0..*len {
                    elems.push(self.pop()?);
                }
                elems.reverse();
                let mut cur = "undef".to_owned();
                for (i, (ety, ev)) in elems.iter().enumerate() {
                    let elt = self.llvm_ty(*ety)?;
                    let n = self.v();
                    self.line(format!(
                        "{n} = insertvalue {llvm_ty} {cur}, {elt} {ev}, {i}"
                    ));
                    cur = n;
                }
                self.push(*ty, cur);
            }
            InstructionV2::MakeStruct { ty } => {
                let llvm_ty = self.llvm_ty(*ty)?;
                let fields = match self.ctx.kind(*ty)? {
                    TypeKind::Struct { fields, .. } => fields.clone(),
                    _ => unreachable!(),
                };
                let has_bf = fields.iter().any(|f| f.bitfield.is_some());
                if has_bf {
                    // Byte-array representation: spill field values at byte offsets.
                    let size = self.ctx.size_of(*ty);
                    let slot = self.v();
                    self.line(format!("{slot} = alloca [{size} x i8], align 8"));
                    self.line(format!(
                        "store [{size} x i8] zeroinitializer, ptr {slot}, align 8"
                    ));
                    let mut vals = Vec::with_capacity(fields.len());
                    for _ in &fields {
                        vals.push(self.pop()?);
                    }
                    vals.reverse();
                    for (f, (vty, vv)) in fields.iter().zip(vals) {
                        self.store_struct_field_bytes(*ty, &slot, f, vty, &vv)?;
                    }
                    let r = self.v();
                    self.line(format!("{r} = load [{size} x i8], ptr {slot}, align 8"));
                    self.push(*ty, r);
                } else {
                    let mut vals = Vec::with_capacity(fields.len());
                    for _ in &fields {
                        vals.push(self.pop()?);
                    }
                    vals.reverse();
                    let mut cur = "undef".to_owned();
                    for (i, (vty, vv)) in vals.iter().enumerate() {
                        let vt = self.llvm_ty(*vty)?;
                        let n = self.v();
                        self.line(format!("{n} = insertvalue {llvm_ty} {cur}, {vt} {vv}, {i}"));
                        cur = n;
                    }
                    self.push(*ty, cur);
                }
            }
            InstructionV2::MakeUnion { ty, field_idx } => {
                let llvm_ty = self.llvm_ty(*ty)?;
                let (vty, vv) = self.pop()?;
                let _size = self.ctx.size_of(*ty);
                let slot = self.v();
                self.line(format!("{slot} = alloca {llvm_ty}, align 8"));
                self.line(format!(
                    "store {llvm_ty} zeroinitializer, ptr {slot}, align 8"
                ));
                let vt = self.llvm_ty(vty)?;
                let align = self.ctx.align_of(vty);
                self.line(format!("store {vt} {vv}, ptr {slot}, align {align}"));
                let _ = field_idx;
                let r = self.v();
                self.line(format!("{r} = load {llvm_ty}, ptr {slot}, align 8"));
                self.push(*ty, r);
            }
            InstructionV2::IndexArrayAt { ty, source: _ } => {
                let (idx_ty, idx) = self.pop()?;
                let (_, arr) = self.pop()?;
                let (elem, len) = match self.ctx.kind(*ty)? {
                    TypeKind::Array { elem, len } => (*elem, *len),
                    _ => unreachable!(),
                };
                let elem_llvm = self.llvm_ty(elem)?;
                let idx64 = self.widen_i64(idx_ty, &idx)?;
                if self.em.opts.safety_checks {
                    let c = self.v();
                    self.line(format!("{c} = icmp ult i64 {idx64}, {len}"));
                    self.guard(c, "utiny_rt_trap_bounds");
                }
                let arr_llvm = self.llvm_ty(*ty)?;
                let slot = self.spill(*ty, &arr)?;
                let g = self.v();
                self.line(format!(
                    "{g} = getelementptr {arr_llvm}, ptr {slot}, i64 0, i64 {idx64}"
                ));
                let r = self.v();
                let align = self.ctx.align_of(elem);
                self.line(format!("{r} = load {elem_llvm}, ptr {g}, align {align}"));
                self.push(elem, r);
            }
            InstructionV2::SetArrayElemAt { ty, source: _ } => {
                let (vty, val) = self.pop()?;
                let (idx_ty, idx) = self.pop()?;
                let (_, arr) = self.pop()?;
                let (elem, len) = match self.ctx.kind(*ty)? {
                    TypeKind::Array { elem, len } => (*elem, *len),
                    _ => unreachable!(),
                };
                debug_assert_eq!(vty, elem);
                let idx64 = self.widen_i64(idx_ty, &idx)?;
                if self.em.opts.safety_checks {
                    let c = self.v();
                    self.line(format!("{c} = icmp ult i64 {idx64}, {len}"));
                    self.guard(c, "utiny_rt_trap_bounds");
                }
                let arr_llvm = self.llvm_ty(*ty)?;
                let slot = self.spill(*ty, &arr)?;
                let elem_llvm = self.llvm_ty(elem)?;
                let g = self.v();
                self.line(format!(
                    "{g} = getelementptr {arr_llvm}, ptr {slot}, i64 0, i64 {idx64}"
                ));
                let align = self.ctx.align_of(elem);
                self.line(format!("store {elem_llvm} {val}, ptr {g}, align {align}"));
                let r = self.v();
                self.line(format!("{r} = load {arr_llvm}, ptr {slot}, align 8"));
                self.push(*ty, r);
            }
            InstructionV2::ProjectField { ty, field_idx } => {
                let (_, st) = self.pop()?;
                let fields = match self.ctx.kind(*ty)? {
                    TypeKind::Struct { fields, .. } => fields.clone(),
                    _ => unreachable!(),
                };
                let f = &fields[*field_idx];
                if fields.iter().any(|x| x.bitfield.is_some()) {
                    let slot = self.spill(*ty, &st)?;
                    let v = self.load_struct_field_bytes(*ty, &slot, f)?;
                    self.push(f.ty, v);
                } else {
                    let st_llvm = self.llvm_ty(*ty)?;
                    let r = self.v();
                    self.line(format!("{r} = extractvalue {st_llvm} {st}, {field_idx}"));
                    self.push(f.ty, r);
                }
            }
            InstructionV2::SetField { ty, field_idx } => {
                let (vty, val) = self.pop()?;
                let (_, st) = self.pop()?;
                let fields = match self.ctx.kind(*ty)? {
                    TypeKind::Struct { fields, .. } => fields.clone(),
                    _ => unreachable!(),
                };
                let f = &fields[*field_idx];
                debug_assert_eq!(vty, f.ty);
                if fields.iter().any(|x| x.bitfield.is_some()) {
                    let slot = self.spill(*ty, &st)?;
                    self.store_struct_field_bytes(*ty, &slot, f, vty, &val)?;
                    let size = self.ctx.size_of(*ty);
                    let r = self.v();
                    self.line(format!("{r} = load [{size} x i8], ptr {slot}, align 8"));
                    self.push(*ty, r);
                } else {
                    let st_llvm = self.llvm_ty(*ty)?;
                    let vt = self.llvm_ty(vty)?;
                    let r = self.v();
                    self.line(format!(
                        "{r} = insertvalue {st_llvm} {st}, {vt} {val}, {field_idx}"
                    ));
                    self.push(*ty, r);
                }
            }
            InstructionV2::ReadUnionFieldAt { ty, field_idx, .. } => {
                let (_, u) = self.pop()?;
                let fields = match self.ctx.kind(*ty)? {
                    TypeKind::Union { fields, .. } => fields.clone(),
                    _ => unreachable!(),
                };
                let f = &fields[*field_idx];
                let slot = self.spill(*ty, &u)?;
                let ft = self.llvm_ty(f.ty)?;
                let align = self.ctx.align_of(f.ty);
                let r = self.v();
                self.line(format!("{r} = load {ft}, ptr {slot}, align {align}"));
                self.push(f.ty, r);
            }
            InstructionV2::WriteUnionFieldAt { ty, field_idx, .. } => {
                let (vty, val) = self.pop()?;
                let (_, u) = self.pop()?;
                let slot = self.spill(*ty, &u)?;
                let vt = self.llvm_ty(vty)?;
                let align = self.ctx.align_of(vty);
                self.line(format!("store {vt} {val}, ptr {slot}, align {align}"));
                let u_llvm = self.llvm_ty(*ty)?;
                let r = self.v();
                self.line(format!("{r} = load {u_llvm}, ptr {slot}, align 8"));
                let _ = field_idx;
                self.push(*ty, r);
            }
            InstructionV2::WrapNamed { to, .. } => {
                let (vty, v) = self.pop()?;
                self.push(*to, v);
                let _ = vty;
            }
            InstructionV2::UnwrapNamed { to, .. } => {
                let (vty, v) = self.pop()?;
                self.push(*to, v);
                let _ = vty;
            }
            _ => unreachable!("instruction is not part of the memory family"),
        }
        Ok(())
    }
}

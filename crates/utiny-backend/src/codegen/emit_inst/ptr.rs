use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    pub(super) fn emit_ptr_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::StackAllocAt {
                ptr_ty,
                count_on_stack,
                ..
            } => {
                let target = match self.ctx.kind(*ptr_ty)? {
                    TypeKind::Pointer { target, .. } => *target,
                    _ => unreachable!(),
                };
                let elem_llvm = self.llvm_ty(target)?;
                let align = self.ctx.align_of(target);
                let esize = self.ctx.size_of(target);
                let slot = self.v();
                let total_bytes = if *count_on_stack {
                    let (cty, cv) = self.pop()?;
                    let c64 = self.widen_i64(cty, &cv)?;
                    if self.em.opts.safety_checks {
                        let ok = self.v();
                        self.line(format!("{ok} = icmp sgt i64 {c64}, 0"));
                        self.guard(ok, "utiny_rt_trap_bounds");
                    }
                    self.line(format!(
                        "{slot} = alloca {elem_llvm}, i64 {c64}, align {align}"
                    ));
                    let m = self.v();
                    self.line(format!("{m} = mul i64 {c64}, {esize}"));
                    m
                } else {
                    self.line(format!("{slot} = alloca {elem_llvm}, align {align}"));
                    format!("{esize}")
                };
                // VM contract: all allocations are zero-initialized
                self.em.decl("declare ptr @memset(ptr, i32, i64)");
                self.line(format!(
                    "call ptr @memset(ptr {slot}, i32 0, i64 {total_bytes})"
                ));
                self.push(*ptr_ty, slot);
            }
            InstructionV2::GlobalCell { name, ptr_ty, .. } => {
                // R2-01 rework: a file-scope mutable global lowers to one
                // module-level zero-initialized cell per name. Every function
                // references the same symbol, so cross-function writes are
                // observable (matching the VM's shared globals map).
                let target = match self.ctx.kind(*ptr_ty)? {
                    TypeKind::Pointer { target, .. } => *target,
                    _ => unreachable!(),
                };
                let elem_llvm = self.llvm_ty(target)?;
                let align = self.ctx.align_of(target);
                let symbol = self.em.intern_global_cell(name, &elem_llvm, align);
                self.push(*ptr_ty, symbol);
            }
            InstructionV2::HeapAllocAt {
                ptr_ty,
                count_on_stack,
                ..
            } => {
                let target = match self.ctx.kind(*ptr_ty)? {
                    TypeKind::Pointer { target, .. } => *target,
                    _ => unreachable!(),
                };
                let esize = self.ctx.size_of(target);
                let total = if *count_on_stack {
                    let (cty, cv) = self.pop()?;
                    let c64 = self.widen_i64(cty, &cv)?;
                    let m = self.v();
                    self.line(format!("{m} = mul i64 {c64}, {esize}"));
                    m
                } else {
                    format!("{esize}")
                };
                self.em.decl_malloc();
                let sz = self.v();
                self.line(format!(
                    "{sz} = call i64 @llvm.umax.i64(i64 {total}, i64 1)"
                ));
                self.em.decl("declare i64 @llvm.umax.i64(i64, i64)");
                let p = self.v();
                self.line(format!("{p} = call ptr @malloc(i64 {sz})"));
                // VM contract: all allocations are zero-initialized
                self.em.decl("declare ptr @memset(ptr, i32, i64)");
                self.line(format!("call ptr @memset(ptr {p}, i32 0, i64 {sz})"));
                self.push(*ptr_ty, p);
            }
            InstructionV2::HeapFreeAt { .. } => {
                let (_, p) = self.pop()?;
                self.em.decl("declare void @free(ptr)");
                self.line(format!("call void @free(ptr {p})"));
            }
            InstructionV2::MarkReadonly { .. } => {
                // Pops the pointer from the operand stack (matches VM semantics);
                // read-only tracking is a VM-memory-model concern, a native no-op.
                let _ = self.pop()?;
            }
            InstructionV2::LoadPtrAt {
                ptr_ty,
                volatile,
                atomic,
                source: _,
            } => {
                let (_, p) = self.pop()?;
                let target = match self.ctx.kind(*ptr_ty)? {
                    TypeKind::Pointer { target, .. } => *target,
                    _ => unreachable!(),
                };
                if self.em.opts.safety_checks {
                    self.null_guard(&p);
                }
                let t_llvm = self.llvm_ty(target)?;
                let align = self.ctx.align_of(target);
                let r = self.v();
                if *atomic {
                    self.line(format!(
                        "{r} = load atomic {t_llvm}, ptr {p} monotonic, align {align}"
                    ));
                } else if *volatile {
                    self.line(format!(
                        "{r} = load volatile {t_llvm}, ptr {p}, align {align}"
                    ));
                } else {
                    self.line(format!("{r} = load {t_llvm}, ptr {p}, align {align}"));
                }
                self.push(target, r);
            }
            InstructionV2::StorePtrAt {
                ptr_ty,
                volatile,
                atomic,
                source: _,
            } => {
                let (vty, val) = self.pop()?;
                let (_, p) = self.pop()?;
                if self.em.opts.safety_checks {
                    self.null_guard(&p);
                }
                let vt = self.llvm_ty(vty)?;
                let align = self.ctx.align_of(vty);
                if *atomic {
                    self.line(format!(
                        "store atomic {vt} {val}, ptr {p} monotonic, align {align}"
                    ));
                } else if *volatile {
                    self.line(format!("store volatile {vt} {val}, ptr {p}, align {align}"));
                } else {
                    self.line(format!("store {vt} {val}, ptr {p}, align {align}"));
                }
                let _ = ptr_ty;
            }
            InstructionV2::PtrAddAt { ptr_ty, .. } => {
                let (ity, iv) = self.pop()?;
                let (_, p) = self.pop()?;
                let target = match self.ctx.kind(*ptr_ty)? {
                    TypeKind::Pointer { target, .. } => *target,
                    _ => unreachable!(),
                };
                let t_llvm = self.llvm_ty(target)?;
                let i64v = self.widen_i64(ity, &iv)?;
                let r = self.v();
                self.line(format!("{r} = getelementptr {t_llvm}, ptr {p}, i64 {i64v}"));
                self.push(*ptr_ty, r);
            }
            InstructionV2::PtrDiffAt { ptr_ty, .. } => {
                let (_, b) = self.pop()?;
                let (_, a) = self.pop()?;
                let target = match self.ctx.kind(*ptr_ty)? {
                    TypeKind::Pointer { target, .. } => *target,
                    _ => unreachable!(),
                };
                let esize = self.ctx.size_of(target).max(1);
                let ia = self.v();
                self.line(format!("{ia} = ptrtoint ptr {a} to i64"));
                let ib = self.v();
                self.line(format!("{ib} = ptrtoint ptr {b} to i64"));
                let d = self.v();
                self.line(format!("{d} = sub i64 {ia}, {ib}"));
                let q = self.v();
                self.line(format!("{q} = sdiv exact i64 {d}, {esize}"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, q);
            }
            InstructionV2::FieldPtr {
                ptr_ty,
                field_idx,
                out_ptr_ty,
            } => {
                let (_, p) = self.pop()?;
                let pointee = match self.ctx.kind(*ptr_ty)? {
                    TypeKind::Pointer { target, .. } => *target,
                    _ => unreachable!(),
                };
                let byte_offset = match self.ctx.kind(pointee)? {
                    TypeKind::Struct { fields, .. } => fields[*field_idx].byte_offset,
                    TypeKind::Union { .. } => 0,
                    _ => unreachable!(),
                };
                let g = self.gep_byte_offset(&p, byte_offset);
                self.push(*out_ptr_ty, g);
            }
            _ => unreachable!("instruction is not part of the pointer family"),
        }
        Ok(())
    }
}

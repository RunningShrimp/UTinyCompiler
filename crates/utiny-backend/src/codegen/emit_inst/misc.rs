use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    pub(super) fn emit_misc_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            // Scope bookkeeping matters only when the function registers
            // cleanups (cpp RAII / rust drop): CleanupPush scopes pair with
            // ScopeExit's LIFO run in the rt. A cleanup-free function's
            // scope pair is a pure depth counter in the VM and a no-op
            // here — without this guard every braced-block C program
            // dragged rt_go (whose ctx_switch has no wasm32 port) into
            // its wasm32 build (platform-cross-matrix evidence 2026-12-11).
            InstructionV2::ScopeEnter if self.needs_cleanup_frame => {
                self.rt_str_fn("utiny_scope_enter", "void", &[]);
                self.line("call void @utiny_scope_enter()");
            }
            InstructionV2::ScopeExit if self.needs_cleanup_frame => {
                self.rt_str_fn("utiny_scope_exit", "void", &[]);
                self.line("call void @utiny_scope_exit()");
            }
            InstructionV2::ScopeEnter | InstructionV2::ScopeExit => {}
            InstructionV2::MakeTaggedEnum { ty, variant_idx } => {
                let (variants, size) = match self.ctx.kind(*ty)? {
                    TypeKind::TaggedEnum { variants, .. } => {
                        (variants.clone(), self.ctx.size_of(*ty))
                    }
                    _ => unreachable!(),
                };
                let variant = &variants[*variant_idx];
                let llvm_ty = self.llvm_ty(*ty)?;
                // build: alloca + zero + tag + payload fields packed from offset 4
                let slot = self.v();
                self.line(format!("{slot} = alloca {llvm_ty}, align 8"));
                self.line(format!(
                    "store {llvm_ty} zeroinitializer, ptr {slot}, align 8"
                ));
                let tagp = self.v();
                self.line(format!("{tagp} = getelementptr i8, ptr {slot}, i64 0"));
                self.line(format!("store i32 {}, ptr {tagp}, align 4", variant.tag));
                let mut vals = Vec::with_capacity(variant.payload.len());
                for _ in &variant.payload {
                    vals.push(self.pop()?);
                }
                vals.reverse();
                let mut off = 4_u64;
                for ((pty, pv), fty) in vals.iter().zip(&variant.payload) {
                    debug_assert_eq!(pty, fty);
                    let f_llvm = self.llvm_ty(*fty)?;
                    let gp = self.v();
                    self.line(format!("{gp} = getelementptr i8, ptr {slot}, i64 {off}"));
                    let align = self.ctx.align_of(*fty);
                    self.line(format!("store {f_llvm} {pv}, ptr {gp}, align {align}"));
                    off += self.ctx.size_of(*fty).max(1);
                }
                let r = self.v();
                self.line(format!("{r} = load {llvm_ty}, ptr {slot}, align 8"));
                self.push(*ty, r);
                let _ = size;
            }
            InstructionV2::TaggedEnumTag { ty } => {
                let (_, e) = self.pop()?;
                let slot = self.spill(*ty, &e)?;
                let tagp = self.v();
                self.line(format!("{tagp} = getelementptr i8, ptr {slot}, i64 0"));
                let r = self.v();
                self.line(format!("{r} = load i32, ptr {tagp}, align 4"));
                let u32_ty = self.find_int_ty(IntWidth::I32, false)?;
                self.push(u32_ty, r);
            }
            InstructionV2::TaggedEnumPayloadAt {
                ty,
                variant_idx,
                field_idx,
                ..
            } => {
                let (_, e) = self.pop()?;
                let variants = match self.ctx.kind(*ty)? {
                    TypeKind::TaggedEnum { variants, .. } => variants.clone(),
                    _ => unreachable!(),
                };
                let variant = &variants[*variant_idx];
                let fty = variant.payload[*field_idx];
                let slot = self.spill(*ty, &e)?;
                // runtime tag check (E-VM-ENUM-TAG on mismatch)
                let tagp = self.v();
                self.line(format!("{tagp} = getelementptr i8, ptr {slot}, i64 0"));
                let tag = self.v();
                self.line(format!("{tag} = load i32, ptr {tagp}, align 4"));
                let okc = self.v();
                self.line(format!("{okc} = icmp eq i32 {tag}, {}", variant.tag));
                self.guard(okc, "utiny_rt_trap_enum_tag");
                let off = 4_u64
                    + variant
                        .payload
                        .iter()
                        .take(*field_idx)
                        .map(|&p| self.ctx.size_of(p).max(1))
                        .sum::<u64>();
                let gp = self.v();
                self.line(format!("{gp} = getelementptr i8, ptr {slot}, i64 {off}"));
                let f_llvm = self.llvm_ty(fty)?;
                let align = self.ctx.align_of(fty);
                let r = self.v();
                self.line(format!("{r} = load {f_llvm}, ptr {gp}, align {align}"));
                self.push(fty, r);
            }
            _ => unreachable!("instruction is not part of the misc family"),
        }
        Ok(())
    }
}

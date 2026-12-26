use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    pub(super) fn emit_slice_ops_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::SliceSetAt {
                slice_ty,
                source: _,
            } => {
                let (vty, val) = self.pop()?;
                let (ity, iv) = self.pop()?;
                let (_, s) = self.pop()?;
                let elem = match self.ctx.kind(*slice_ty)? {
                    TypeKind::Slice { elem } => *elem,
                    _ => unreachable!(),
                };
                debug_assert_eq!(vty, elem);
                let idx = self.widen_i64(ity, &iv)?;
                let sp = self.v();
                self.line(format!("{sp} = extractvalue {{ptr, i64, i64}} {s}, 0"));
                let sl = self.v();
                self.line(format!("{sl} = extractvalue {{ptr, i64, i64}} {s}, 1"));
                if self.em.opts.safety_checks {
                    let c1 = self.v();
                    self.line(format!("{c1} = icmp sge i64 {idx}, 0"));
                    let c2 = self.v();
                    self.line(format!("{c2} = icmp slt i64 {idx}, {sl}"));
                    let c3 = self.v();
                    self.line(format!("{c3} = and i1 {c1}, {c2}"));
                    self.guard(c3, "utiny_rt_trap_slice");
                }
                let elem_llvm = self.llvm_ty(elem)?;
                let g = self.v();
                self.line(format!(
                    "{g} = getelementptr {elem_llvm}, ptr {sp}, i64 {idx}"
                ));
                let align = self.ctx.align_of(elem);
                self.line(format!("store {elem_llvm} {val}, ptr {g}, align {align}"));
            }
            InstructionV2::SliceAppendAt {
                slice_ty,
                source: _,
            } => {
                let (vty, val) = self.pop()?;
                let (_, s) = self.pop()?;
                let elem = match self.ctx.kind(*slice_ty)? {
                    TypeKind::Slice { elem } => *elem,
                    _ => unreachable!(),
                };
                debug_assert_eq!(vty, elem);
                let esize = self.ctx.size_of(elem).max(1);
                let elem_llvm = self.llvm_ty(elem)?;
                let align = self.ctx.align_of(elem);
                let sp = self.v();
                self.line(format!("{sp} = extractvalue {{ptr, i64, i64}} {s}, 0"));
                let sl = self.v();
                self.line(format!("{sl} = extractvalue {{ptr, i64, i64}} {s}, 1"));
                let sc = self.v();
                self.line(format!("{sc} = extractvalue {{ptr, i64, i64}} {s}, 2"));
                let need = self.v();
                // Grow only when the length reached the capacity (or the slice
                // is nil), mirroring the VM oracle: len >= cap || data == null.
                self.line(format!("{need} = icmp sge i64 {sl}, {sc}"));
                let isnull = self.v();
                self.line(format!("{isnull} = icmp eq ptr {sp}, null"));
                let grow = self.v();
                self.line(format!("{grow} = or i1 {isnull}, {need}"));
                let n = self.trap_counter;
                self.trap_counter += 1;
                self.line(format!("br i1 {grow}, label %grow{n}, label %keep{n}"));
                let _ = writeln!(self.out, "grow{n}:");
                let nc = self.v();
                self.line(format!("{nc} = mul i64 {sc}, 2"));
                let nc2 = self.v();
                self.line(format!("{nc2} = call i64 @llvm.umax.i64(i64 {nc}, i64 1)"));
                self.em.decl("declare i64 @llvm.umax.i64(i64, i64)");
                let nbytes = self.v();
                self.line(format!("{nbytes} = mul i64 {nc2}, {esize}"));
                // Go copy-on-grow: allocate a FRESH backing array. realloc
                // would move (and free) the shared backing while other slice
                // headers still reference it (stale-pointer SIGABRT or silent
                // clobber), so copy the live elements over instead.
                let npp = self.v();
                self.em.decl("declare ptr @malloc(i64)");
                self.line(format!("{npp} = call ptr @malloc(i64 {nbytes})"));
                let ncopy = self.v();
                self.line(format!("{ncopy} = mul i64 {sl}, {esize}"));
                self.em.decl("declare ptr @memcpy(ptr, ptr, i64)");
                // Guard against memcpy(npp, NULL, 0) on nil-slice append (C11 7.24.1p2 / UBSan).
                let has_copy = self.v();
                self.line(format!("{has_copy} = icmp sgt i64 {ncopy}, 0"));
                self.line(format!(
                    "br i1 {has_copy}, label %gcopy{n}, label %gdone{n}"
                ));
                let _ = writeln!(self.out, "gcopy{n}:");
                self.line(format!(
                    "call ptr @memcpy(ptr {npp}, ptr {sp}, i64 {ncopy})"
                ));
                self.line(format!("br label %gdone{n}"));
                let _ = writeln!(self.out, "gdone{n}:");
                self.line(format!("br label %merge{n}"));
                let _ = writeln!(self.out, "keep{n}:");
                self.line(format!("br label %merge{n}"));
                let _ = writeln!(self.out, "merge{n}:");
                let fp = self.v();
                self.line(format!(
                    "{fp} = phi ptr [ {npp}, %gdone{n} ], [ {sp}, %keep{n} ]"
                ));
                let fc = self.v();
                self.line(format!(
                    "{fc} = phi i64 [ {nc2}, %gdone{n} ], [ {sc}, %keep{n} ]"
                ));
                let g = self.v();
                self.line(format!(
                    "{g} = getelementptr {elem_llvm}, ptr {fp}, i64 {sl}"
                ));
                self.line(format!("store {elem_llvm} {val}, ptr {g}, align {align}"));
                let nl = self.v();
                self.line(format!("{nl} = add i64 {sl}, 1"));
                let a = self.v();
                self.line(format!(
                    "{a} = insertvalue {{ptr, i64, i64}} undef, ptr {fp}, 0"
                ));
                let b = self.v();
                self.line(format!(
                    "{b} = insertvalue {{ptr, i64, i64}} {a}, i64 {nl}, 1"
                ));
                let c = self.v();
                self.line(format!(
                    "{c} = insertvalue {{ptr, i64, i64}} {b}, i64 {fc}, 2"
                ));
                self.push(*slice_ty, c);
            }
            InstructionV2::SliceCopyAt {
                slice_ty,
                source: _,
            } => {
                let (_, src) = self.pop()?;
                let (_, dst) = self.pop()?;
                let elem = match self.ctx.kind(*slice_ty)? {
                    TypeKind::Slice { elem } => *elem,
                    _ => unreachable!(),
                };
                let esize = self.ctx.size_of(elem).max(1);
                let sp = self.v();
                self.line(format!("{sp} = extractvalue {{ptr, i64, i64}} {src}, 0"));
                let sl = self.v();
                self.line(format!("{sl} = extractvalue {{ptr, i64, i64}} {src}, 1"));
                let dp = self.v();
                self.line(format!("{dp} = extractvalue {{ptr, i64, i64}} {dst}, 0"));
                let dl = self.v();
                self.line(format!("{dl} = extractvalue {{ptr, i64, i64}} {dst}, 1"));
                let mn = self.v();
                self.line(format!(
                    "{mn} = call i64 @llvm.umin.i64(i64 {dl}, i64 {sl})"
                ));
                self.em.decl("declare i64 @llvm.umin.i64(i64, i64)");
                let nb = self.v();
                self.line(format!("{nb} = mul i64 {mn}, {esize}"));
                self.em.decl("declare ptr @memcpy(ptr, ptr, i64)");
                self.line(format!("call ptr @memcpy(ptr {dp}, ptr {sp}, i64 {nb})"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, mn);
            }
            InstructionV2::SliceFromArrayPtr {
                slice_ty,
                array_ptr_ty,
            } => {
                let (_, p) = self.pop()?;
                let target = self.ctx.resolved(*array_ptr_ty);
                let len = match self.ctx.kind(target)? {
                    TypeKind::Pointer { target, .. } => {
                        let t = self.ctx.resolved(*target);
                        match self.ctx.kind(t)? {
                            TypeKind::Array { len, .. } => *len,
                            _ => unreachable!(),
                        }
                    }
                    _ => unreachable!(),
                };
                let a = self.v();
                self.line(format!(
                    "{a} = insertvalue {{ptr, i64, i64}} undef, ptr {p}, 0"
                ));
                let b = self.v();
                self.line(format!(
                    "{b} = insertvalue {{ptr, i64, i64}} {a}, i64 {len}, 1"
                ));
                let c = self.v();
                self.line(format!(
                    "{c} = insertvalue {{ptr, i64, i64}} {b}, i64 {len}, 2"
                ));
                self.push(*slice_ty, c);
            }
            _ => unreachable!("instruction is not part of the slice-ops family"),
        }
        Ok(())
    }
}

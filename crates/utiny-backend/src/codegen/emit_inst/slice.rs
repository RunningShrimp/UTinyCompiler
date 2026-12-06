use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    pub(super) fn emit_slice_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::SliceMakeAt {
                slice_ty,
                has_cap,
                source: _,
            } => {
                let elem = match self.ctx.kind(*slice_ty)? {
                    TypeKind::Slice { elem } => *elem,
                    _ => unreachable!(),
                };
                let cap_v = if *has_cap {
                    let (cty, cv) = self.pop()?;
                    Some(self.widen_i64(cty, &cv)?)
                } else {
                    None
                };
                let (lty, lv) = self.pop()?;
                let len64 = self.widen_i64(lty, &lv)?;
                let cap64 = cap_v.unwrap_or_else(|| len64.clone());
                if self.em.opts.safety_checks {
                    let c1 = self.v();
                    self.line(format!("{c1} = icmp sge i64 {len64}, 0"));
                    let c2 = self.v();
                    self.line(format!("{c2} = icmp sge i64 {cap64}, {len64}"));
                    let c3 = self.v();
                    self.line(format!("{c3} = and i1 {c1}, {c2}"));
                    self.guard(c3, "utiny_rt_trap_slice");
                }
                let esize = self.ctx.size_of(elem).max(1);
                self.em.decl_malloc();
                let bytes = self.v();
                self.line(format!("{bytes} = mul i64 {cap64}, {esize}"));
                let sz = self.v();
                self.line(format!(
                    "{sz} = call i64 @llvm.umax.i64(i64 {bytes}, i64 1)"
                ));
                self.em.decl("declare i64 @llvm.umax.i64(i64, i64)");
                let p = self.v();
                self.line(format!("{p} = call ptr @malloc(i64 {sz})"));
                self.em.decl("declare ptr @memset(ptr, i32, i64)");
                self.line(format!("call ptr @memset(ptr {p}, i32 0, i64 {sz})"));
                let a = self.v();
                self.line(format!(
                    "{a} = insertvalue {{ptr, i64, i64}} undef, ptr {p}, 0"
                ));
                let b = self.v();
                self.line(format!(
                    "{b} = insertvalue {{ptr, i64, i64}} {a}, i64 {len64}, 1"
                ));
                let c = self.v();
                self.line(format!(
                    "{c} = insertvalue {{ptr, i64, i64}} {b}, i64 {cap64}, 2"
                ));
                self.push(*slice_ty, c);
            }
            InstructionV2::SliceSubAt {
                slice_ty,
                has_max,
                source: _,
            } => {
                let elem = match self.ctx.kind(*slice_ty)? {
                    TypeKind::Slice { elem } => *elem,
                    _ => unreachable!(),
                };
                let max_v = if *has_max {
                    let (mty, mv) = self.pop()?;
                    Some(self.widen_i64(mty, &mv)?)
                } else {
                    None
                };
                let (hty, hv) = self.pop()?;
                let high = self.widen_i64(hty, &hv)?;
                let (lty, lv) = self.pop()?;
                let low = self.widen_i64(lty, &lv)?;
                let (_, s) = self.pop()?;
                let sp = self.v();
                self.line(format!("{sp} = extractvalue {{ptr, i64, i64}} {s}, 0"));
                let scap = self.v();
                self.line(format!("{scap} = extractvalue {{ptr, i64, i64}} {s}, 2"));
                let max = max_v.unwrap_or_else(|| scap.clone());
                if self.em.opts.safety_checks {
                    let c1 = self.v();
                    self.line(format!("{c1} = icmp sge i64 {low}, 0"));
                    let c2 = self.v();
                    self.line(format!("{c2} = icmp sge i64 {high}, {low}"));
                    let c3 = self.v();
                    self.line(format!("{c3} = icmp sge i64 {max}, {high}"));
                    let c4 = self.v();
                    self.line(format!("{c4} = icmp sge i64 {scap}, {max}"));
                    let a1 = self.v();
                    self.line(format!("{a1} = and i1 {c1}, {c2}"));
                    let a2 = self.v();
                    self.line(format!("{a2} = and i1 {c3}, {c4}"));
                    let a3 = self.v();
                    self.line(format!("{a3} = and i1 {a1}, {a2}"));
                    self.guard(a3, "utiny_rt_trap_slice");
                }
                let esize = self.ctx.size_of(elem).max(1);
                let off = self.v();
                self.line(format!("{off} = mul i64 {low}, {esize}"));
                let np = self.v();
                self.line(format!("{np} = getelementptr i8, ptr {sp}, i64 {off}"));
                let nl = self.v();
                self.line(format!("{nl} = sub i64 {high}, {low}"));
                let nc = self.v();
                self.line(format!("{nc} = sub i64 {max}, {low}"));
                let a = self.v();
                self.line(format!(
                    "{a} = insertvalue {{ptr, i64, i64}} undef, ptr {np}, 0"
                ));
                let b = self.v();
                self.line(format!(
                    "{b} = insertvalue {{ptr, i64, i64}} {a}, i64 {nl}, 1"
                ));
                let c = self.v();
                self.line(format!(
                    "{c} = insertvalue {{ptr, i64, i64}} {b}, i64 {nc}, 2"
                ));
                self.push(*slice_ty, c);
            }
            InstructionV2::SliceLen(ty) => {
                let (_, s) = self.pop()?;
                let r = self.v();
                self.line(format!("{r} = extractvalue {{ptr, i64, i64}} {s}, 1"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, r);
                let _ = ty;
            }
            InstructionV2::SliceCap(ty) => {
                let (_, s) = self.pop()?;
                let r = self.v();
                self.line(format!("{r} = extractvalue {{ptr, i64, i64}} {s}, 2"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, r);
                let _ = ty;
            }
            InstructionV2::SliceGetAt {
                slice_ty,
                source: _,
            } => {
                let (ity, iv) = self.pop()?;
                let (_, s) = self.pop()?;
                let elem = match self.ctx.kind(*slice_ty)? {
                    TypeKind::Slice { elem } => *elem,
                    _ => unreachable!(),
                };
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
                    self.guard(c3, "utiny_rt_trap_bounds");
                }
                let elem_llvm = self.llvm_ty(elem)?;
                let g = self.v();
                self.line(format!(
                    "{g} = getelementptr {elem_llvm}, ptr {sp}, i64 {idx}"
                ));
                let align = self.ctx.align_of(elem);
                let r = self.v();
                self.line(format!("{r} = load {elem_llvm}, ptr {g}, align {align}"));
                self.push(elem, r);
            }
            _ => unreachable!("instruction is not part of the slice family"),
        }
        Ok(())
    }
}

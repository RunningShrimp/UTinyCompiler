use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    pub(super) fn emit_chan_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::ChanMakeAt { chan_ty, .. } => {
                let (cty, cv) = self.pop()?;
                let elem = match self.ctx.kind(*chan_ty)? {
                    TypeKind::Chan { elem, .. } => *elem,
                    _ => unreachable!(),
                };
                let cap = self.widen_i64(cty, &cv)?;
                let esize = self.ctx.size_of(elem).max(1);
                self.rt_str_fn("utiny_chan_make", "ptr", &["i64", "i64"]);
                let ch = self.v();
                self.line(format!(
                    "{ch} = call ptr @utiny_chan_make(i64 {cap}, i64 {esize})"
                ));
                self.push(*chan_ty, ch);
            }
            InstructionV2::ChanSendAt { chan_ty, .. } => {
                let (vty, val) = self.pop()?;
                let (_, ch) = self.pop()?;
                let elem = match self.ctx.kind(*chan_ty)? {
                    TypeKind::Chan { elem, .. } => *elem,
                    _ => unreachable!(),
                };
                debug_assert_eq!(vty, elem);
                let vptr = self.spill(vty, &val)?;
                self.rt_str_fn("utiny_chan_send", "void", &["ptr", "ptr"]);
                self.line(format!("call void @utiny_chan_send(ptr {ch}, ptr {vptr})"));
            }
            InstructionV2::ChanRecvAt {
                chan_ty, checked, ..
            } => {
                let (_, ch) = self.pop()?;
                let elem = match self.ctx.kind(*chan_ty)? {
                    TypeKind::Chan { elem, .. } => *elem,
                    _ => unreachable!(),
                };
                let elem_llvm = self.llvm_ty(elem)?;
                let align = self.ctx.align_of(elem);
                let outp = self.v();
                self.line(format!("{outp} = alloca {elem_llvm}, align {align}"));
                let okp = self.v();
                self.line(format!("{okp} = alloca i8, align 1"));
                self.rt_str_fn("utiny_chan_recv", "void", &["ptr", "ptr", "ptr"]);
                self.line(format!(
                    "call void @utiny_chan_recv(ptr {ch}, ptr {outp}, ptr {okp})"
                ));
                let r = self.v();
                self.line(format!("{r} = load {elem_llvm}, ptr {outp}, align {align}"));
                self.push(elem, r);
                if *checked {
                    let ok8 = self.v();
                    self.line(format!("{ok8} = load i8, ptr {okp}, align 1"));
                    let ok1 = self.v();
                    self.line(format!("{ok1} = icmp ne i8 {ok8}, 0"));
                    self.push(TypeId(1), ok1);
                }
            }
            InstructionV2::ChanCloseAt { .. } => {
                let (_, ch) = self.pop()?;
                let c = self.v();
                self.line(format!("{c} = icmp ne ptr {ch}, null"));
                self.guard(c, "utiny_rt_trap_null");
                self.rt_str_fn("utiny_chan_close", "void", &["ptr"]);
                self.line(format!("call void @utiny_chan_close(ptr {ch})"));
            }
            InstructionV2::ChanLen(_) => {
                let (_, ch) = self.pop()?;
                self.rt_str_fn("utiny_chan_len", "i64", &["ptr"]);
                let r = self.v();
                self.line(format!("{r} = call i64 @utiny_chan_len(ptr {ch})"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, r);
            }
            InstructionV2::ChanCap(_) => {
                let (_, ch) = self.pop()?;
                self.rt_str_fn("utiny_chan_cap", "i64", &["ptr"]);
                let r = self.v();
                self.line(format!("{r} = call i64 @utiny_chan_cap(ptr {ch})"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, r);
            }
            _ => unreachable!("instruction is not part of the channel family"),
        }
        Ok(())
    }
}

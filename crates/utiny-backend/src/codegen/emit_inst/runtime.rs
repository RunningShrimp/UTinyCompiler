use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    pub(super) fn emit_runtime_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::StringLen => {
                let (_, s) = self.pop()?;
                let r = self.v();
                self.line(format!("{r} = extractvalue {{ptr, i64}} {s}, 1"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, r);
            }
            InstructionV2::StringIndexAt { source: _ } => {
                let (ity, iv) = self.pop()?;
                let (_, s) = self.pop()?;
                let idx = self.widen_i64(ity, &iv)?;
                let sp = self.v();
                self.line(format!("{sp} = extractvalue {{ptr, i64}} {s}, 0"));
                let sl = self.v();
                self.line(format!("{sl} = extractvalue {{ptr, i64}} {s}, 1"));
                if self.em.opts.safety_checks {
                    let c1 = self.v();
                    self.line(format!("{c1} = icmp sge i64 {idx}, 0"));
                    let c2 = self.v();
                    self.line(format!("{c2} = icmp slt i64 {idx}, {sl}"));
                    let c3 = self.v();
                    self.line(format!("{c3} = and i1 {c1}, {c2}"));
                    self.guard(c3, "utiny_rt_trap_bounds");
                }
                let g = self.v();
                self.line(format!("{g} = getelementptr i8, ptr {sp}, i64 {idx}"));
                let r = self.v();
                self.line(format!("{r} = load i8, ptr {g}, align 1"));
                let u8_ty = self.find_int_ty(IntWidth::I8, false)?;
                self.push(u8_ty, r);
            }
            InstructionV2::StringSliceAt { source: _ } => {
                let (hty, hv) = self.pop()?;
                let high = self.widen_i64(hty, &hv)?;
                let (lty, lv) = self.pop()?;
                let low = self.widen_i64(lty, &lv)?;
                let (sty, s) = self.pop()?;
                self.rt_str_fn(
                    "utiny_str_slice",
                    "{ptr, i64}",
                    &["{ptr, i64}", "i64", "i64"],
                );
                let r = self.v();
                self.line(format!(
                    "{r} = call {{ptr, i64}} @utiny_str_slice({{ptr, i64}} {s}, i64 {low}, i64 {high})"
                ));
                self.push(sty, r);
            }
            InstructionV2::StringConcatAt { source: _ } => {
                let (_, b) = self.pop()?;
                let (sty, a) = self.pop()?;
                self.rt_str_fn(
                    "utiny_str_concat",
                    "{ptr, i64}",
                    &["{ptr, i64}", "{ptr, i64}"],
                );
                let r = self.v();
                self.line(format!(
                    "{r} = call {{ptr, i64}} @utiny_str_concat({{ptr, i64}} {a}, {{ptr, i64}} {b})"
                ));
                self.push(sty, r);
            }
            InstructionV2::SelectAt {
                cases,
                has_default,
                site_id,
                ..
            } => {
                self.emit_select(cases, *has_default, *site_id)?;
            }
            InstructionV2::DynBox { from_ty } => {
                self.emit_dyn_box(*from_ty)?;
            }
            InstructionV2::DynUnboxAt { to_ty, source } => {
                self.emit_dyn_unbox(*to_ty, source)?;
            }
            InstructionV2::DynConst { lit } => {
                self.emit_dyn_const(lit)?;
            }
            _ => unreachable!("instruction is not part of the runtime family"),
        }
        Ok(())
    }
}

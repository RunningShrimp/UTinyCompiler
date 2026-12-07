use super::support::TypedReg;

use super::*;

impl Lowerer<'_> {
    /// Lower `SelectAt` onto one LIR select over opaque channel handles.
    ///
    /// A receive case stores its value and `ok` flag into frame locals in the
    /// IR. LIR allows one definition per instruction, so the case carries the
    /// addresses of those locals and the runtime stores through them instead.
    /// The chosen index is pushed as an `I64`; the frontend compares it with
    /// each case index, and the default case equals `cases.len()`.
    pub(super) fn lower_inst_select(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        let InstructionV2::SelectAt {
            cases,
            has_default,
            site_id,
            ..
        } = inst
        else {
            unreachable!("lower_inst_select handles only SelectAt");
        };
        let mut lowered = Vec::with_capacity(cases.len());
        for case in cases.iter().rev() {
            match case {
                SelectCaseOp::Send { chan_ty } => {
                    let (_, elem) = self.chan_parts(*chan_ty)?;
                    let value = self.pop(stack, "select send value")?;
                    let chan = self.pop(stack, "select send channel")?;
                    lowered.push(LirSelectCase::Send {
                        chan: chan.reg,
                        value: value.reg,
                        value_ty: elem,
                    });
                }
                SelectCaseOp::Recv {
                    chan_ty,
                    dst_slot,
                    ok_slot,
                } => {
                    let (_, elem) = self.chan_parts(*chan_ty)?;
                    let chan = self.pop(stack, "select receive channel")?;
                    let dst = dst_slot.map(|s| self.slot(s)).transpose()?.map(|s| s.addr);
                    let ok = ok_slot.map(|s| self.slot(s)).transpose()?.map(|s| s.addr);
                    lowered.push(LirSelectCase::Recv {
                        chan: chan.reg,
                        value_ty: elem,
                        dst,
                        ok,
                    });
                }
            }
        }
        lowered.reverse();
        let dst = self.fresh();
        self.emit(LirInst::Select {
            dst,
            cases: lowered,
            has_default: *has_default,
            site_id: *site_id,
        });
        stack.push(TypedReg {
            reg: dst,
            ty: self.table.i64_id(),
        });
        Ok(())
    }
}

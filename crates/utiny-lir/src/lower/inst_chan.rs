use super::support::{TypedReg, invalid};

use super::*;

impl Lowerer<'_> {
    /// The element `TypeId` and its LIR type of a channel type.
    pub(super) fn chan_parts(&self, ty: TypeId) -> DiagnosticResult<(TypeId, LirType)> {
        match self.kind(ty)? {
            TypeKind::Chan { elem, .. } => Ok((*elem, self.lir_ty(*elem)?)),
            other => Err(invalid(
                "E-IR-TYPE",
                format!("expected a channel type, got {other:?}"),
            )),
        }
    }

    /// Lower the IR v2 channel family onto an opaque LIR channel handle.
    ///
    /// `ChanRecvAt` with `checked` pushes the value and then an `ok` bool; LIR
    /// has one definition per instruction, so two instructions read the same
    /// unchanged channel: `RecvOk` (a non-consuming peek) produces the bool and
    /// `Recv` produces the value. The peek comes first on purpose: receiving
    /// before the peek would drain a buffered value out of a closed channel and
    /// report `ok == false` for a receive that actually yielded a value.
    pub(super) fn lower_inst_chan(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::ChanMakeAt { chan_ty, .. } => {
                let (_, elem) = self.chan_parts(*chan_ty)?;
                let cap = self.pop(stack, "channel capacity")?;
                let dst = self.fresh();
                self.emit(LirInst::Chan {
                    dst: Some(dst),
                    op: LirChanOp::Make { elem },
                    args: vec![cap.reg],
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: *chan_ty,
                });
            }
            InstructionV2::ChanSendAt { chan_ty, .. } => {
                let (_, elem) = self.chan_parts(*chan_ty)?;
                let value = self.pop(stack, "channel send value")?;
                let chan = self.pop(stack, "channel send target")?;
                self.emit(LirInst::Chan {
                    dst: None,
                    op: LirChanOp::Send { elem },
                    args: vec![chan.reg, value.reg],
                });
            }
            InstructionV2::ChanRecvAt {
                chan_ty, checked, ..
            } => {
                let (elem_ty, elem) = self.chan_parts(*chan_ty)?;
                let chan = self.pop(stack, "channel receive source")?;
                if *checked {
                    let ok = self.fresh();
                    self.emit(LirInst::Chan {
                        dst: Some(ok),
                        op: LirChanOp::RecvOk { elem },
                        args: vec![chan.reg],
                    });
                    let value = self.fresh();
                    self.emit(LirInst::Chan {
                        dst: Some(value),
                        op: LirChanOp::Recv { elem },
                        args: vec![chan.reg],
                    });
                    stack.push(TypedReg {
                        reg: value,
                        ty: elem_ty,
                    });
                    stack.push(TypedReg {
                        reg: ok,
                        ty: self.table.bool_id(),
                    });
                } else {
                    let value = self.fresh();
                    self.emit(LirInst::Chan {
                        dst: Some(value),
                        op: LirChanOp::Recv { elem },
                        args: vec![chan.reg],
                    });
                    stack.push(TypedReg {
                        reg: value,
                        ty: elem_ty,
                    });
                }
            }
            InstructionV2::ChanCloseAt { chan_ty, .. } => {
                self.chan_parts(*chan_ty)?;
                let chan = self.pop(stack, "channel close target")?;
                self.emit(LirInst::Chan {
                    dst: None,
                    op: LirChanOp::Close,
                    args: vec![chan.reg],
                });
            }
            InstructionV2::ChanLen(chan_ty) | InstructionV2::ChanCap(chan_ty) => {
                self.chan_parts(*chan_ty)?;
                let op = if matches!(inst, InstructionV2::ChanLen(_)) {
                    LirChanOp::Len
                } else {
                    LirChanOp::Cap
                };
                let chan = self.pop(stack, "channel length source")?;
                let dst = self.fresh();
                self.emit(LirInst::Chan {
                    dst: Some(dst),
                    op,
                    args: vec![chan.reg],
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: self.table.i64_id(),
                });
            }
            _ => unreachable!("lower_inst_chan handles only channel instructions"),
        }
        Ok(())
    }
}

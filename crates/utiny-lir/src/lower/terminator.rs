use super::support::TypedReg;

use super::*;

impl Lowerer<'_> {
    pub(super) fn lower_terminator(
        &mut self,
        term: &TerminatorV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<LirTerminator> {
        Ok(match term {
            TerminatorV2::Return { count } => {
                if let Some(sret_ty) = self.sret {
                    if *count != 1 {
                        return Err(super::support::unsupported_inst(format!(
                            "aggregate-returning function has a return of {count} values"
                        )));
                    }
                    let value = self.pop(stack, "Return")?;
                    let size = self.size_of(sret_ty)?;
                    self.memcpy(Reg(0), value.reg, size);
                    return Ok(LirTerminator::Return(Vec::new()));
                }
                let mut regs = Vec::with_capacity(*count);
                for _ in 0..*count {
                    regs.push(self.pop(stack, "Return")?.reg);
                }
                regs.reverse();
                LirTerminator::Return(regs)
            }
            TerminatorV2::Jump { target } => LirTerminator::Jump(*target),
            TerminatorV2::Branch { if_true, if_false } => {
                let c = self.pop(stack, "Branch")?;
                let cond = self.ensure_bool(c)?;
                LirTerminator::Branch {
                    cond,
                    if_true: *if_true,
                    if_false: *if_false,
                }
            }
            TerminatorV2::AsmGoto { .. } => {
                return Err(Diagnostic::ir_invalid(
                    "E-C11-ASM-GOTO",
                    "lower",
                    "`asm goto` control flow reached the native lowering: the frontend accepts it, this channel does not lower labeled inline assembly yet",
                    "the labeled asm instruction in this block is refused the same way",
                ));
            }
        })
    }
}

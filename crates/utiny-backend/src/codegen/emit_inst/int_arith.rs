use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    pub(super) fn emit_int_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::IntOpAt {
                ty,
                op,
                overflow,
                source,
            } => {
                self.emit_int_op(*ty, *op, *overflow, source)?;
            }
            _ => unreachable!("instruction is not part of the int family"),
        }
        Ok(())
    }
}

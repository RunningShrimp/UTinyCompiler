use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    pub(super) fn emit_cast_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::CastAt {
                from,
                to,
                mode,
                source,
            } => {
                self.emit_cast(*from, *to, *mode, source)?;
            }
            _ => unreachable!("instruction is not part of the cast family"),
        }
        Ok(())
    }
}

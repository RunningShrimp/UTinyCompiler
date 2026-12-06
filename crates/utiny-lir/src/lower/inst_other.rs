use super::support::{TypedReg, inst_name, unsupported_inst};

use super::*;

impl Lowerer<'_> {
    pub(super) fn lower_inst_wrapper(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::WrapNamed { to, .. } | InstructionV2::UnwrapNamed { to, .. } => {
                // Named and enum wrappers share the underlying representation.
                let v = self.pop(stack, "named wrapper")?;
                stack.push(TypedReg {
                    reg: v.reg,
                    ty: *to,
                });
            }
            _ => unreachable!("lower_inst_wrapper handles only named wrappers"),
        }
        Ok(())
    }

    pub(super) fn lower_inst_unsupported(&self, inst: &InstructionV2) -> DiagnosticResult<()> {
        Err(unsupported_inst(format!(
            "instruction {} is not yet lowerable to LIR",
            inst_name(inst)
        )))
    }
}

use super::support::{TypedReg, invalid};

use super::*;

impl Lowerer<'_> {
    /// Lower `DeferPush`/`DeferRun` onto the LIR defer instructions: the push
    /// records the thunk handle, and the run is an effect that the runtime
    /// re-executes after every pending thunk returns.
    ///
    /// The thunk is whatever the frontend extracted, so a non-function type is
    /// rejected here; the handle itself must be a `Ptr` (a closure or function
    /// value), which `check_call_operands` also enforces.
    pub(super) fn lower_inst_defer(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::DeferPush {
                func_ty,
                recover_block,
            } => {
                match self.kind(*func_ty)? {
                    TypeKind::Func {
                        params, results, ..
                    } if params.is_empty() && results.is_empty() => {}
                    other => {
                        return Err(invalid(
                            "E-IR-TYPE",
                            format!(
                                "expected a zero-argument, zero-result thunk for a defer push, got {other:?}"
                            ),
                        ));
                    }
                }
                let thunk = self.pop(stack, "defer thunk")?;
                if self.lir_ty(thunk.ty)? != LirType::Ptr {
                    return Err(invalid(
                        "E-IR-TYPE",
                        format!(
                            "a defer thunk must be a function handle, got {:?}",
                            thunk.ty
                        ),
                    ));
                }
                self.emit(LirInst::DeferPush {
                    thunk: thunk.reg,
                    recover_block: recover_block.map(|block| block as u32),
                });
            }
            InstructionV2::DeferRun { .. } => self.emit(LirInst::DeferRun),
            _ => unreachable!("lower_inst_defer handles only defer instructions"),
        }
        Ok(())
    }
}

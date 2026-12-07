use super::support::{TypedReg, invalid};

use super::*;

impl Lowerer<'_> {
    /// Lower `SpawnGoroutineDirect`/`SpawnGoroutineIndirect` onto one
    /// [`LirInst::Spawn`]: the spawn is an effect, it defines no register.
    ///
    /// The frontend pushes the callee (indirect only) before the arguments, so
    /// the arguments pop first and are reversed back into source order.
    pub(super) fn lower_inst_spawn(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::SpawnGoroutineDirect { function, .. } => {
                let callee = self.functions.get(*function).cloned().ok_or_else(|| {
                    invalid(
                        "E-IR-CALL",
                        format!("goroutine spawn refers to missing function {function}"),
                    )
                })?;
                let mut args = Vec::with_capacity(callee.params.len());
                for _ in 0..callee.params.len() {
                    args.push(self.pop(stack, "goroutine argument")?.reg);
                }
                args.reverse();
                self.emit(LirInst::Spawn {
                    target: LirSpawnTarget::Direct {
                        callee: callee.name.clone(),
                    },
                    args,
                });
            }
            InstructionV2::SpawnGoroutineIndirect { func_ty, .. } => {
                let (params, is_closure) = match self.kind(*func_ty)? {
                    TypeKind::Func {
                        params, is_closure, ..
                    } => (params.clone(), *is_closure),
                    other => {
                        return Err(invalid(
                            "E-IR-TYPE",
                            format!(
                                "expected a function type for an indirect goroutine spawn, got {other:?}"
                            ),
                        ));
                    }
                };
                let mut args = Vec::with_capacity(params.len());
                for _ in 0..params.len() {
                    args.push(self.pop(stack, "goroutine argument")?.reg);
                }
                args.reverse();
                let callee = self.pop(stack, "goroutine target")?.reg;
                self.emit(LirInst::Spawn {
                    target: LirSpawnTarget::Indirect { callee, is_closure },
                    args,
                });
            }
            _ => unreachable!("lower_inst_spawn handles only goroutine spawns"),
        }
        Ok(())
    }
}

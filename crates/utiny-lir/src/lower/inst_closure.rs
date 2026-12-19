use super::support::{TypedReg, invalid, unsupported_inst, unsupported_type};

use super::*;

impl Lowerer<'_> {
    pub(super) fn lower_inst_closure(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::MakeClosure {
                func_ty,
                function,
                env_ptr_ty,
            } => {
                let env = match env_ptr_ty {
                    Some(_) => Some(self.pop(stack, "closure environment")?.reg),
                    None => None,
                };
                let dst = self.fresh();
                self.emit(LirInst::MakeClosure {
                    dst,
                    function: *function,
                    env,
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: *func_ty,
                });
            }
            cur @ (InstructionV2::CallIndirectAt { func_ty, .. }
            | InstructionV2::CallIndirectVariadic { func_ty, .. }) => {
                let tail = match cur {
                    InstructionV2::CallIndirectVariadic { tail, .. } => *tail as usize,
                    _ => 0,
                };
                let (params, results, is_closure) = match self.kind(*func_ty)? {
                    TypeKind::Func {
                        params,
                        results,
                        is_closure,
                    } => (params.clone(), results.clone(), *is_closure),
                    other => {
                        return Err(invalid(
                            "E-IR-TYPE",
                            format!("expected a function type for an indirect call, got {other:?}"),
                        ));
                    }
                };
                if results.len() > 1 {
                    return Err(unsupported_inst(format!(
                        "indirect call returns {} values; multi-result calls are not yet lowerable",
                        results.len()
                    )));
                }
                // The callee was pushed before its arguments, so the arguments
                // pop first.
                let mut args = Vec::with_capacity(params.len() + tail);
                for _ in 0..params.len() + tail {
                    args.push(self.pop(stack, "call argument")?.reg);
                }
                args.reverse();
                let callee = self.pop(stack, "call target")?.reg;
                match results.first() {
                    Some(&rty) => {
                        if self.is_aggregate(rty) {
                            return Err(unsupported_type(
                                "an indirect call returns an aggregate value",
                            ));
                        }
                        let lty = self.lir_ty(rty)?;
                        let dst = self.fresh();
                        self.emit(LirInst::CallIndirect {
                            dst: Some(dst),
                            ty: Some(lty),
                            callee,
                            args,
                            is_closure,
                        });
                        stack.push(TypedReg { reg: dst, ty: rty });
                    }
                    None => self.emit(LirInst::CallIndirect {
                        dst: None,
                        ty: None,
                        callee,
                        args,
                        is_closure,
                    }),
                }
            }
            _ => unreachable!("lower_inst_closure handles only closures"),
        }
        Ok(())
    }
}

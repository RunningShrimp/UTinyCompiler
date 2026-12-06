use super::support::{TypedReg, invalid, unsupported_inst, unsupported_type};

use super::*;

impl Lowerer<'_> {
    pub(super) fn lower_inst_call(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::CallDirect { function } => {
                let callee = self.functions.get(*function).cloned().ok_or_else(|| {
                    invalid(
                        "E-IR-CALL",
                        format!("call refers to missing function {function}"),
                    )
                })?;
                self.lower_call(&callee.name, &callee.params, &callee.results, stack)?;
            }
            InstructionV2::CallExtern { import_idx } => {
                let imp = self.imports.get(*import_idx).cloned().ok_or_else(|| {
                    invalid(
                        "E-IR-CALL",
                        format!("extern import {import_idx} is out of bounds"),
                    )
                })?;
                self.lower_call(&imp.symbol, &imp.params, &imp.results, stack)?;
            }
            _ => unreachable!("lower_inst_call handles only calls"),
        }
        Ok(())
    }

    pub(super) fn lower_call(
        &mut self,
        name: &str,
        params: &[TypeId],
        results: &[TypeId],
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        if results.len() > 1 {
            return Err(unsupported_inst(format!(
                "call to {name} returns {} values; multi-result calls are not yet lowerable",
                results.len()
            )));
        }
        let mut args = Vec::with_capacity(params.len());
        for _ in 0..params.len() {
            args.push(self.pop(stack, "call argument")?.reg);
        }
        args.reverse();
        match results.first() {
            Some(&rty) => {
                if self.is_aggregate(rty) {
                    return Err(unsupported_type(format!(
                        "call to {name} returns an aggregate value"
                    )));
                }
                let lty = self.lir_ty(rty)?;
                let dst = self.fresh();
                self.emit(LirInst::Call {
                    dst: Some(dst),
                    ty: Some(lty),
                    callee: name.to_owned(),
                    args,
                });
                stack.push(TypedReg { reg: dst, ty: rty });
            }
            None => self.emit(LirInst::Call {
                dst: None,
                ty: None,
                callee: name.to_owned(),
                args,
            }),
        }
        Ok(())
    }
}

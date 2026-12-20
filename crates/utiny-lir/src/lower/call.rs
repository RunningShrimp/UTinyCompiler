use super::support::{TypedReg, invalid, unsupported_inst};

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
            // W12-A (ABI-CC-07): the variadic tail pops first — it sits on
            // top of the fixed parameters — and becomes the trailing
            // arguments of the same LIR call.
            InstructionV2::CallDirectVariadic { function, tail } => {
                let callee = self.functions.get(*function).cloned().ok_or_else(|| {
                    invalid(
                        "E-IR-CALL",
                        format!("call refers to missing function {function}"),
                    )
                })?;
                self.lower_variadic_call(
                    &callee.name,
                    &callee.params,
                    &callee.results,
                    *tail,
                    stack,
                )?;
            }
            InstructionV2::CallExternVariadic { import_idx, tail } => {
                let imp = self.imports.get(*import_idx).cloned().ok_or_else(|| {
                    invalid(
                        "E-IR-CALL",
                        format!("extern import {import_idx} is out of bounds"),
                    )
                })?;
                self.lower_variadic_call(&imp.symbol, &imp.params, &imp.results, *tail, stack)?;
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
        let mut args = Vec::with_capacity(params.len());
        for _ in 0..params.len() {
            args.push(self.pop(stack, "call argument")?.reg);
        }
        args.reverse();
        self.emit_lir_call(name, results, args, 0, stack)
    }

    /// A variadic call: the `tail` promoted operands precede the fixed
    /// parameters on the stack (last argument on top) and follow them in the
    /// argument list.
    pub(super) fn lower_variadic_call(
        &mut self,
        name: &str,
        params: &[TypeId],
        results: &[TypeId],
        tail: u32,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        let mut tail_args = Vec::with_capacity(tail as usize);
        for _ in 0..tail {
            tail_args.push(self.pop(stack, "call argument")?.reg);
        }
        tail_args.reverse();
        let mut args = Vec::with_capacity(params.len() + tail as usize);
        for _ in 0..params.len() {
            args.push(self.pop(stack, "call argument")?.reg);
        }
        args.reverse();
        args.extend(tail_args);
        self.emit_lir_call(name, results, args, tail, stack)
    }

    fn emit_lir_call(
        &mut self,
        name: &str,
        results: &[TypeId],
        args: Vec<Reg>,
        variadic_tail: u32,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        if results.len() > 1 {
            return Err(unsupported_inst(format!(
                "call to {name} returns {} values; multi-result calls are not yet lowerable",
                results.len()
            )));
        }
        match results.first() {
            Some(&rty) if self.is_aggregate(rty) => {
                let tmp = self.alloca_value(rty)?;
                let mut call_args = Vec::with_capacity(args.len() + 1);
                call_args.push(tmp);
                call_args.extend(args);
                self.emit(LirInst::Call {
                    dst: None,
                    ty: None,
                    callee: name.to_owned(),
                    args: call_args,
                    variadic_tail,
                });
                stack.push(TypedReg { reg: tmp, ty: rty });
            }
            Some(&rty) => {
                let lty = self.lir_ty(rty)?;
                let dst = self.fresh();
                self.emit(LirInst::Call {
                    dst: Some(dst),
                    ty: Some(lty),
                    callee: name.to_owned(),
                    args,
                    variadic_tail,
                });
                stack.push(TypedReg { reg: dst, ty: rty });
            }
            None => self.emit(LirInst::Call {
                dst: None,
                ty: None,
                callee: name.to_owned(),
                args,
                variadic_tail,
            }),
        }
        Ok(())
    }
}

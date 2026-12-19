use super::support::TypedReg;

use super::*;

impl Lowerer<'_> {
    /// Lower a builtin with more than one result. The SSA rule allows one
    /// definition per instruction, so each result gets its own register: the
    /// callee writes both results into a stack slot whose address it receives
    /// as the first argument, and the caller loads them back.
    pub(super) fn lower_multi_result_builtin(
        &mut self,
        op: StdlibBuiltinOp,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match op {
            StdlibBuiltinOp::ParseI64 | StdlibBuiltinOp::ParseF64 => {
                let s = self.pop(stack, "parse builtin argument")?;
                let (value_ty, callee) = if matches!(op, StdlibBuiltinOp::ParseI64) {
                    (self.table.i64_id(), "utiny_parse_i64_slot")
                } else {
                    (self.table.f64_id(), "utiny_parse_f64_slot")
                };
                let value_lir = self.lir_ty(value_ty)?;
                let regs =
                    self.emit_slot_call(callee, vec![s.reg], &[(0, value_lir), (8, LirType::Bool)]);
                stack.push(TypedReg {
                    reg: regs[0],
                    ty: value_ty,
                });
                stack.push(TypedReg {
                    reg: regs[1],
                    ty: self.table.bool_id(),
                });
            }
            StdlibBuiltinOp::Utf8DecodeChar => {
                let offset = self.pop(stack, "Utf8DecodeChar offset")?;
                let s = self.pop(stack, "Utf8DecodeChar string")?;
                let offset = self.widen_i64(offset)?;
                let regs = self.emit_slot_call(
                    "utiny_utf8_decode_slot",
                    vec![s.reg, offset],
                    &[(0, LirType::U32), (8, LirType::I64)],
                );
                stack.push(TypedReg {
                    reg: regs[0],
                    ty: self.table.u32_id(),
                });
                stack.push(TypedReg {
                    reg: regs[1],
                    ty: self.table.i64_id(),
                });
            }
            _ => unreachable!("lower_multi_result_builtin handles only multi-result builtins"),
        }
        Ok(())
    }

    /// Emit one slot-writing call and load every result back at its byte
    /// offset. The IR vm computes these builtins inline; the LIR names a
    /// runtime entry point (`utiny_<builtin>_slot`) that a native backend has to
    /// supply when it starts lowering them.
    fn emit_slot_call(
        &mut self,
        callee: &str,
        args: Vec<Reg>,
        results: &[(u64, LirType)],
    ) -> Vec<Reg> {
        let one = self.const_i64(1);
        let slot = self.alloca(16, one);
        let mut call_args = Vec::with_capacity(args.len() + 1);
        call_args.push(slot);
        call_args.extend(args);
        self.emit(LirInst::Call {
            dst: None,
            ty: None,
            callee: callee.to_owned(),
            args: call_args,

            variadic_tail: 0,
        });
        let mut regs = Vec::with_capacity(results.len());
        for (offset, ty) in results {
            let addr = self.gep_const(slot, *offset);
            let dst = self.fresh();
            self.emit(LirInst::Load { dst, ty: *ty, addr });
            regs.push(dst);
        }
        regs
    }
}

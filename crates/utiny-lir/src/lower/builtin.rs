use super::support::TypedReg;

use super::*;

impl Lowerer<'_> {
    pub(super) fn lower_inst_builtin(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::BuiltinAt { op, aux_ty, .. } => {
                self.lower_builtin(*op, *aux_ty, stack)?;
            }
            _ => unreachable!("lower_inst_builtin handles only builtins"),
        }
        Ok(())
    }

    pub(super) fn lower_builtin(
        &mut self,
        op: StdlibBuiltinOp,
        aux_ty: Option<TypeId>,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        // Pointer-typed builtins without an explicit aux type fall back to the
        // canonical void-pointer slot, matching the native backend.
        let ptr_ty = aux_ty.unwrap_or(TypeId(13));
        match op {
            StdlibBuiltinOp::WriteStdoutByte => {
                let v = self.pop(stack, "WriteStdoutByte")?;
                let dst = self.fresh();
                self.emit(LirInst::Call {
                    dst: Some(dst),
                    ty: Some(LirType::I32),
                    callee: "putchar".to_owned(),
                    args: vec![v.reg],

                    variadic_tail: 0,
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: self.table.i32_id(),
                });
            }
            StdlibBuiltinOp::AllocBytes => {
                let n = self.pop(stack, "AllocBytes")?;
                let n64 = self.widen_i64(n)?;
                let dst = self.fresh();
                self.emit(LirInst::Call {
                    dst: Some(dst),
                    ty: Some(LirType::Ptr),
                    callee: "malloc".to_owned(),
                    args: vec![n64],

                    variadic_tail: 0,
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: ptr_ty,
                });
            }
            StdlibBuiltinOp::ReallocBytes => {
                let n = self.pop(stack, "ReallocBytes size")?;
                let p = self.pop(stack, "ReallocBytes pointer")?;
                let n64 = self.widen_i64(n)?;
                let dst = self.fresh();
                self.emit(LirInst::Call {
                    dst: Some(dst),
                    ty: Some(LirType::Ptr),
                    callee: "realloc".to_owned(),
                    args: vec![p.reg, n64],

                    variadic_tail: 0,
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: ptr_ty,
                });
            }
            StdlibBuiltinOp::FreeBytes => {
                let p = self.pop(stack, "FreeBytes")?;
                self.emit(LirInst::Call {
                    dst: None,
                    ty: None,
                    callee: "free".to_owned(),
                    args: vec![p.reg],

                    variadic_tail: 0,
                });
            }
            StdlibBuiltinOp::MemCopy => {
                let n = self.pop(stack, "MemCopy length")?;
                let src = self.pop(stack, "MemCopy source")?;
                let dst_ptr = self.pop(stack, "MemCopy destination")?;
                let n64 = self.widen_i64(n)?;
                let dst = self.fresh();
                self.emit(LirInst::Call {
                    dst: Some(dst),
                    ty: Some(LirType::Ptr),
                    callee: "memcpy".to_owned(),
                    args: vec![dst_ptr.reg, src.reg, n64],

                    variadic_tail: 0,
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: ptr_ty,
                });
            }
            // String-valued builtins stay symbolic calls into the native
            // runtime: LIR models a string as an opaque `Dyn` handle, so the
            // dynamic-string calling convention is not executable by c11-emit
            // yet. The call names match resources/rt_core.c.
            StdlibBuiltinOp::WriteStdoutStr | StdlibBuiltinOp::WriteStderrStr => {
                let v = self.pop(stack, "WriteStdoutStr")?;
                let callee = match op {
                    StdlibBuiltinOp::WriteStderrStr => "utiny_write_stderr_str",
                    _ => "utiny_write_stdout_str",
                };
                let dst = self.fresh();
                self.emit(LirInst::Call {
                    dst: Some(dst),
                    ty: Some(LirType::I64),
                    callee: callee.to_owned(),
                    args: vec![v.reg],

                    variadic_tail: 0,
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: self.table.i64_id(),
                });
            }
            StdlibBuiltinOp::FormatI64
            | StdlibBuiltinOp::FormatU64
            | StdlibBuiltinOp::FormatF64 => {
                let v = self.pop(stack, "format builtin argument")?;
                let callee = match op {
                    StdlibBuiltinOp::FormatI64 => "utiny_format_i64",
                    StdlibBuiltinOp::FormatU64 => "utiny_format_u64",
                    _ => "utiny_format_f64",
                };
                self.emit_string_call(callee, vec![v.reg], stack);
            }
            StdlibBuiltinOp::FormatF64Prec => {
                let precision = self.pop(stack, "FormatF64Prec precision")?;
                let value = self.pop(stack, "FormatF64Prec value")?;
                self.emit_string_call(
                    "utiny_format_f64_prec",
                    vec![value.reg, precision.reg],
                    stack,
                );
            }
            StdlibBuiltinOp::Utf8CharLen => {
                let v = self.pop(stack, "Utf8CharLen")?;
                let dst = self.fresh();
                self.emit(LirInst::Call {
                    dst: Some(dst),
                    ty: Some(LirType::I64),
                    callee: "utiny_utf8_len".to_owned(),
                    args: vec![v.reg],

                    variadic_tail: 0,
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: self.table.i64_id(),
                });
            }
            StdlibBuiltinOp::Utf8EncodeChar => {
                let v = self.pop(stack, "Utf8EncodeChar")?;
                self.emit_string_call("utiny_utf8_encode", vec![v.reg], stack);
            }
            StdlibBuiltinOp::ParseI64
            | StdlibBuiltinOp::ParseF64
            | StdlibBuiltinOp::Utf8DecodeChar => {
                self.lower_multi_result_builtin(op, stack)?;
            }
            StdlibBuiltinOp::MathSqrt
            | StdlibBuiltinOp::MathFloor
            | StdlibBuiltinOp::MathCeil
            | StdlibBuiltinOp::MathFabs
            | StdlibBuiltinOp::MathSin
            | StdlibBuiltinOp::MathCos
            | StdlibBuiltinOp::MathLog
            | StdlibBuiltinOp::MathExp
            | StdlibBuiltinOp::MathTan
            | StdlibBuiltinOp::MathRound
            | StdlibBuiltinOp::MathTrunc
            | StdlibBuiltinOp::MathPow
            | StdlibBuiltinOp::MathFmod
            | StdlibBuiltinOp::MathAtan2 => {
                let arity = if matches!(
                    op,
                    StdlibBuiltinOp::MathPow
                        | StdlibBuiltinOp::MathFmod
                        | StdlibBuiltinOp::MathAtan2
                ) {
                    2
                } else {
                    1
                };
                let mut args = Vec::with_capacity(arity);
                for _ in 0..arity {
                    args.push(self.pop(stack, "math builtin argument")?.reg);
                }
                args.reverse();
                let name = match op {
                    StdlibBuiltinOp::MathSqrt => "sqrt",
                    StdlibBuiltinOp::MathFloor => "floor",
                    StdlibBuiltinOp::MathCeil => "ceil",
                    StdlibBuiltinOp::MathFabs => "fabs",
                    StdlibBuiltinOp::MathSin => "sin",
                    StdlibBuiltinOp::MathCos => "cos",
                    StdlibBuiltinOp::MathLog => "log",
                    StdlibBuiltinOp::MathExp => "exp",
                    StdlibBuiltinOp::MathTan => "tan",
                    StdlibBuiltinOp::MathRound => "round",
                    StdlibBuiltinOp::MathTrunc => "trunc",
                    StdlibBuiltinOp::MathPow => "pow",
                    StdlibBuiltinOp::MathFmod => "fmod",
                    _ => "atan2",
                };
                let dst = self.fresh();
                self.emit(LirInst::Call {
                    dst: Some(dst),
                    ty: Some(LirType::F64),
                    callee: name.to_owned(),
                    args,

                    variadic_tail: 0,
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: self.table.f64_id(),
                });
            }
        }
        Ok(())
    }

    /// Emit a call whose single result is an opaque string handle and push it
    /// as the IR `String` type (LIR represents it as `Dyn`).
    fn emit_string_call(&mut self, callee: &str, args: Vec<Reg>, stack: &mut Vec<TypedReg>) {
        let dst = self.fresh();
        self.emit(LirInst::Call {
            dst: Some(dst),
            ty: Some(LirType::Dyn),
            callee: callee.to_owned(),
            args,

            variadic_tail: 0,
        });
        stack.push(TypedReg {
            reg: dst,
            ty: self.table.string_id(),
        });
    }
}

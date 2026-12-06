use super::support::{TypedReg, unsupported_type};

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
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: ptr_ty,
                });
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
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: self.table.f64_id(),
                });
            }
            other => {
                return Err(unsupported_type(format!(
                    "builtin {other:?} needs the String type, which is not yet lowerable to LIR"
                )));
            }
        }
        Ok(())
    }
}

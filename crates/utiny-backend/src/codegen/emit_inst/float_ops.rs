use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    pub(super) fn emit_float_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::FloatOpAt { ty, op, .. } => {
                let width = match self.ctx.kind(*ty)? {
                    TypeKind::Float { width } => *width,
                    _ => unreachable!(),
                };
                let ft = match width {
                    FloatWidth::F32 => "float",
                    FloatWidth::F64 => "double",
                };
                match op {
                    FloatOp::Neg => {
                        let (_, a) = self.pop()?;
                        let r = self.v();
                        self.line(format!("{r} = fneg {ft} {a}"));
                        self.push(*ty, r);
                    }
                    _ => {
                        let (_, b) = self.pop()?;
                        let (_, a) = self.pop()?;
                        let name = match op {
                            FloatOp::Add => "fadd",
                            FloatOp::Sub => "fsub",
                            FloatOp::Mul => "fmul",
                            FloatOp::Div => "fdiv",
                            FloatOp::Neg => unreachable!(),
                        };
                        let r = self.v();
                        self.line(format!("{r} = {name} {ft} {a}, {b}"));
                        let c = self.canon_nan(&r, width);
                        self.push(*ty, c);
                    }
                }
            }
            InstructionV2::ComplexOpAt { ty, op, .. } => {
                self.emit_complex_op(*ty, *op)?;
            }
            _ => unreachable!("instruction is not part of the float family"),
        }
        Ok(())
    }
}

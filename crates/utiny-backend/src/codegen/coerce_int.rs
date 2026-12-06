use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    /// Converts an integer/bool SSA value to the exact LLVM integer type of `to_ty`
    /// (sign/zero extension or truncation as required).
    pub(super) fn coerce_int(
        &mut self,
        from_ty: TypeId,
        val: &str,
        to_ty: TypeId,
    ) -> DiagnosticResult<String> {
        let from_r = self.ctx.resolved(from_ty);
        let to_r = self.ctx.resolved(to_ty);
        if from_r == to_r {
            return Ok(val.to_owned());
        }
        let (fbits, fsigned) = self.ctx.int_bits_signed(from_r)?;
        let (tbits, _) = self.ctx.int_bits_signed(to_r)?;
        let fit = self.llvm_ty(from_r)?;
        let tit = self.llvm_ty(to_r)?;
        if fit == tit {
            return Ok(val.to_owned());
        }
        let r = self.v();
        if tbits < fbits {
            self.line(format!("{r} = trunc {fit} {val} to {tit}"));
        } else if fsigned {
            self.line(format!("{r} = sext {fit} {val} to {tit}"));
        } else {
            self.line(format!("{r} = zext {fit} {val} to {tit}"));
        }
        Ok(r)
    }

    pub(super) fn widen_i64(&mut self, from_ty: TypeId, val: &str) -> DiagnosticResult<String> {
        let resolved = self.ctx.resolved(from_ty);
        match self.ctx.kind(resolved)? {
            TypeKind::Int { width: _, signed } => {
                let it = self.llvm_ty(resolved)?;
                if it == "i64" {
                    return Ok(val.to_owned());
                }
                let r = self.v();
                if *signed {
                    self.line(format!("{r} = sext {it} {val} to i64"));
                } else {
                    self.line(format!("{r} = zext {it} {val} to i64"));
                }
                Ok(r)
            }
            TypeKind::Bool => {
                let r = self.v();
                self.line(format!("{r} = zext i1 {val} to i64"));
                Ok(r)
            }
            _ => Ok(val.to_owned()),
        }
    }

    // ------------------------------------------------------------- int ops

    pub(super) fn emit_int_op(
        &mut self,
        ty: TypeId,
        op: IntOp,
        overflow: OverflowMode,
        _source: &utiny_core::diagnostic::SourceSpan,
    ) -> DiagnosticResult<()> {
        let (bits, signed) = self.ctx.int_bits_signed(ty)?;
        let it = self.llvm_ty(ty)?;
        let safety = self.em.opts.safety_checks;
        match op {
            IntOp::Neg => {
                let (_, a) = self.pop()?;
                if safety && signed && matches!(overflow, OverflowMode::Checked) {
                    let min_val = sign_bit_value(bits);
                    let c = self.v();
                    self.line(format!("{c} = icmp ne {it} {a}, {min_val}"));
                    self.guard(c, "utiny_rt_trap_overflow");
                }
                let r = self.v();
                self.line(format!("{r} = sub {it} 0, {a}"));
                self.push(ty, r);
            }
            IntOp::BitNot => {
                let (_, a) = self.pop()?;
                let r = self.v();
                self.line(format!("{r} = xor {it} {a}, -1"));
                self.push(ty, r);
            }
            IntOp::Shl | IntOp::Shr => {
                let (bty, b0) = self.pop()?;
                let (_, a) = self.pop()?;
                // LLVM requires both shift operands to share the same integer type.
                let b = self.coerce_int(bty, &b0, ty)?;
                if safety {
                    let c = self.v();
                    self.line(format!("{c} = icmp ult {it} {b}, {bits}"));
                    self.guard(c, "utiny_rt_trap_shift");
                }
                let r = self.v();
                let name = match (op, signed) {
                    (IntOp::Shl, _) => "shl",
                    (IntOp::Shr, true) => "ashr",
                    (IntOp::Shr, false) => "lshr",
                    _ => unreachable!(),
                };
                self.line(format!("{r} = {name} {it} {a}, {b}"));
                self.push(ty, r);
            }
            IntOp::Div | IntOp::Rem => {
                let (_, b) = self.pop()?;
                let (_, a) = self.pop()?;
                if safety {
                    let c = self.v();
                    self.line(format!("{c} = icmp ne {it} {b}, 0"));
                    self.guard(c, "utiny_rt_trap_div0");
                    if signed {
                        let min_val = sign_bit_value(bits);
                        let c1 = self.v();
                        self.line(format!("{c1} = icmp ne {it} {a}, {min_val}"));
                        let c2 = self.v();
                        self.line(format!("{c2} = icmp ne {it} {b}, -1"));
                        let c3 = self.v();
                        self.line(format!("{c3} = or i1 {c1}, {c2}"));
                        self.guard(c3, "utiny_rt_trap_overflow");
                    }
                }
                let r = self.v();
                let name = match (op, signed) {
                    (IntOp::Div, true) => "sdiv",
                    (IntOp::Rem, true) => "srem",
                    (IntOp::Div, false) => "udiv",
                    (IntOp::Rem, false) => "urem",
                    _ => unreachable!(),
                };
                self.line(format!("{r} = {name} {it} {a}, {b}"));
                self.push(ty, r);
            }
            IntOp::Add | IntOp::Sub | IntOp::Mul => {
                let (_, b) = self.pop()?;
                let (_, a) = self.pop()?;
                let base = match op {
                    IntOp::Add => "add",
                    IntOp::Sub => "sub",
                    IntOp::Mul => "mul",
                    _ => unreachable!(),
                };
                if safety && signed && matches!(overflow, OverflowMode::Checked) {
                    let p = if signed { "s" } else { "u" };
                    self.em.decl(format!(
                        "declare {{{it}, i1}} @llvm.{p}{base}.with.overflow.i{bits}({it}, {it})"
                    ));
                    let r = self.v();
                    self.line(format!(
                        "{r} = call {{{it}, i1}} @llvm.{p}{base}.with.overflow.i{bits}({it} {a}, {it} {b})"
                    ));
                    let ov = self.v();
                    self.line(format!("{ov} = extractvalue {{{it}, i1}} {r}, 1"));
                    let notov = self.v();
                    self.line(format!("{notov} = xor i1 {ov}, 1"));
                    self.guard(notov, "utiny_rt_trap_overflow");
                    let val = self.v();
                    self.line(format!("{val} = extractvalue {{{it}, i1}} {r}, 0"));
                    self.push(ty, val);
                } else {
                    let r = self.v();
                    self.line(format!("{r} = {base} {it} {a}, {b}"));
                    self.push(ty, r);
                }
            }
            IntOp::BitAnd | IntOp::BitOr | IntOp::BitXor => {
                let (_, b) = self.pop()?;
                let (_, a) = self.pop()?;
                let name = match op {
                    IntOp::BitAnd => "and",
                    IntOp::BitOr => "or",
                    IntOp::BitXor => "xor",
                    _ => unreachable!(),
                };
                let r = self.v();
                self.line(format!("{r} = {name} {it} {a}, {b}"));
                self.push(ty, r);
            }
        }
        Ok(())
    }
}

use super::*;

impl<'a, 'b> FnLowerer<'a, 'b> {
    pub(super) fn lower_int_lit(
        &mut self,
        v: u128,
        neg: bool,
        span: &Range<usize>,
        expected: Option<MiniType>,
    ) -> ExprResult {
        let ty = match expected {
            Some(MiniType::I64) => MiniType::I64,
            _ => MiniType::I32,
        };
        match ty {
            MiniType::I32 => {
                let max = if neg {
                    (i32::MAX as u128) + 1
                } else {
                    i32::MAX as u128
                };
                if v > max {
                    self.op_counter += 1;
                    let mut diag = Diagnostic::user_source_with_span(
                        "E-MINILANG-TYPE-OP",
                        "type_check",
                        format!(
                            "integer literal out of `i32` range: {}{v}",
                            if neg { "-" } else { "" }
                        ),
                        self.span(span),
                        "use `i64` for integers outside 32-bit signed bounds",
                    );
                    diag.anchor =
                        Some(format!("fn:{}/int_range:{}", self.fn_name, self.op_counter));
                    let fp = self.env.push_diag(*diag);
                    self.emit_ir = false;
                    return ExprResult::error(Some(fp), true);
                }
                let signed_val: i32 = if neg {
                    if v == (i32::MAX as u128) + 1 {
                        i32::MIN
                    } else {
                        -(v as i32)
                    }
                } else {
                    v as i32
                };
                let ir_ty = self.env.table.i32_id();
                self.push_inst(InstructionV2::ConstInt {
                    ty: ir_ty,
                    bits: u64::from(signed_val as u32),
                });
                ExprResult::ok(MiniType::I32)
            }
            MiniType::I64 => {
                let max = if neg {
                    (i64::MAX as u128) + 1
                } else {
                    i64::MAX as u128
                };
                if v > max {
                    self.op_counter += 1;
                    let mut diag = Diagnostic::user_source_with_span(
                        "E-MINILANG-TYPE-OP",
                        "type_check",
                        format!(
                            "integer literal out of `i64` range: {}{v}",
                            if neg { "-" } else { "" }
                        ),
                        self.span(span),
                        "use an integer within 64-bit signed bounds",
                    );
                    diag.anchor =
                        Some(format!("fn:{}/int_range:{}", self.fn_name, self.op_counter));
                    let fp = self.env.push_diag(*diag);
                    self.emit_ir = false;
                    return ExprResult::error(Some(fp), true);
                }
                let signed_val: i64 = if neg {
                    if v == (i64::MAX as u128) + 1 {
                        i64::MIN
                    } else {
                        -(v as i64)
                    }
                } else {
                    v as i64
                };
                let ir_ty = self.env.table.i64_id();
                self.push_inst(InstructionV2::ConstInt {
                    ty: ir_ty,
                    bits: signed_val as u64,
                });
                ExprResult::ok(MiniType::I64)
            }
            _ => unreachable!(),
        }
    }
}

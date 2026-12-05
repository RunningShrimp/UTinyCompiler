use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn parse_unary(&mut self, tok: &Token<'_>) -> Go1Result<Expr> {
        let operand = self.parse_operand()?;
        let span = tok.span.start..operand.span.end;
        let op = match tok.text {
            "+" => UnaryOp::Plus,
            "-" => UnaryOp::Neg,
            "!" => UnaryOp::Not,
            "^" => UnaryOp::BitNot,
            _ => unreachable!(),
        };
        if operand.is_poisoned() {
            let (root_fp, recorded) = operand.poison_info();
            if !recorded {
                self.record_suppressed(root_fp.as_deref());
            }
            return Ok(Expr::error_expr(span, root_fp, true));
        }
        if let ExprKind::Const(ref val) = operand.kind {
            let folded = fold_unary(op, val, self.cursor.file, &span)?;
            if let Some(ref ty) = operand.ty {
                validate_const_representable(
                    self.cursor.file,
                    &span,
                    &folded,
                    ty,
                    self.env,
                    "E-TYPE-ASSIGN",
                )?;
            }
            return Ok(Expr {
                span,
                ty: operand.ty,
                multi: Vec::new(),
                kind: ExprKind::Const(folded),
            });
        }
        let ty = operand.concrete_ty();
        let under = self.env.underlying(&ty);
        match op {
            UnaryOp::Not if *under != GoType::Bool => {
                return Err(type_mismatch(
                    self.cursor.file,
                    span,
                    "E-TYPE-OPERATOR",
                    &GoType::Bool,
                    &ty,
                    self.env,
                    "go1/0.2.operator.bool",
                    "type.operator.bool",
                ));
            }
            UnaryOp::BitNot if !under.is_integer() => {
                return Err(go1_error(
                    self.cursor.file,
                    span,
                    "E-TYPE-OPERATOR",
                    "type_check",
                    format!(
                        "bitwise NOT '^' requires integer operand, found {}",
                        self.env.display_name(&ty)
                    ),
                ));
            }
            UnaryOp::Plus | UnaryOp::Neg if !under.is_numeric() => {
                return Err(go1_error(
                    self.cursor.file,
                    span,
                    "E-TYPE-OPERATOR",
                    "type_check",
                    format!(
                        "unary {} requires numeric operand, found {}",
                        tok.text,
                        self.env.display_name(&ty)
                    ),
                ));
            }
            _ => {}
        }
        Ok(Expr {
            span,
            ty: Some(ty),
            multi: Vec::new(),
            kind: ExprKind::Unary {
                op,
                op_span: tok.span.clone(),
                operand: Box::new(operand),
            },
        })
    }

    pub(super) fn try_parse_stdlib_intrinsic(
        &mut self,
        name_tok: &Token<'a>,
    ) -> Go1Result<Option<Expr>> {
        let (op, param_tys, results): (StdlibBuiltinOp, Vec<GoType>, Vec<GoType>) =
            match name_tok.text {
                "__utiny_write_stdout" => (
                    StdlibBuiltinOp::WriteStdoutStr,
                    vec![GoType::String],
                    vec![GoType::Int],
                ),
                "__utiny_write_stderr" => (
                    StdlibBuiltinOp::WriteStderrStr,
                    vec![GoType::String],
                    vec![GoType::Int],
                ),
                "__utiny_math_sqrt" => (
                    StdlibBuiltinOp::MathSqrt,
                    vec![GoType::Float64],
                    vec![GoType::Float64],
                ),
                "__utiny_math_floor" => (
                    StdlibBuiltinOp::MathFloor,
                    vec![GoType::Float64],
                    vec![GoType::Float64],
                ),
                "__utiny_math_ceil" => (
                    StdlibBuiltinOp::MathCeil,
                    vec![GoType::Float64],
                    vec![GoType::Float64],
                ),
                "__utiny_math_fabs" => (
                    StdlibBuiltinOp::MathFabs,
                    vec![GoType::Float64],
                    vec![GoType::Float64],
                ),
                "__utiny_math_sin" => (
                    StdlibBuiltinOp::MathSin,
                    vec![GoType::Float64],
                    vec![GoType::Float64],
                ),
                "__utiny_math_cos" => (
                    StdlibBuiltinOp::MathCos,
                    vec![GoType::Float64],
                    vec![GoType::Float64],
                ),
                "__utiny_math_pow" => (
                    StdlibBuiltinOp::MathPow,
                    vec![GoType::Float64, GoType::Float64],
                    vec![GoType::Float64],
                ),
                "__utiny_math_mod" => (
                    StdlibBuiltinOp::MathFmod,
                    vec![GoType::Float64, GoType::Float64],
                    vec![GoType::Float64],
                ),
                "__utiny_fmt_i64" => (
                    StdlibBuiltinOp::FormatI64,
                    vec![GoType::Int],
                    vec![GoType::String],
                ),
                "__utiny_fmt_f64" => (
                    StdlibBuiltinOp::FormatF64,
                    vec![GoType::Float64],
                    vec![GoType::String],
                ),
                "__utiny_parse_i64" => (
                    StdlibBuiltinOp::ParseI64,
                    vec![GoType::String],
                    vec![GoType::Int, GoType::Bool],
                ),
                "__utiny_parse_f64" => (
                    StdlibBuiltinOp::ParseF64,
                    vec![GoType::String],
                    vec![GoType::Float64, GoType::Bool],
                ),
                _ => return Ok(None),
            };
        let (args, end) = self.parse_call_arg_list(&param_tys, &name_tok.span)?;
        let (ty, multi) = match results.as_slice() {
            [] => (Some(GoType::Unit), Vec::new()),
            [single] => (Some(single.clone()), Vec::new()),
            many => (None, many.to_vec()),
        };
        Ok(Some(Expr {
            span: name_tok.span.start..end,
            ty,
            multi,
            kind: ExprKind::StdlibIntrinsic {
                op,
                param_tys,
                args,
            },
        }))
    }
}

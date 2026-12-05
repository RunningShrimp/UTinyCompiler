use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn check_builtin_complex(
        &mut self,
        r: Expr,
        i: Expr,
        span: Range<usize>,
    ) -> Go1Result<Expr> {
        if let (ExprKind::Const(rv), ExprKind::Const(iv)) = (&r.kind, &i.kind) {
            if r.ty.is_none() && i.ty.is_none() {
                let rf = rv.as_exact_float().ok_or_else(|| {
                    go1_error(
                        self.cursor.file,
                        r.span.clone(),
                        "E-TYPE-ARGUMENT",
                        "type_check",
                        "complex real part must be numeric",
                    )
                })?;
                let imf = iv.as_exact_float().ok_or_else(|| {
                    go1_error(
                        self.cursor.file,
                        i.span.clone(),
                        "E-TYPE-ARGUMENT",
                        "type_check",
                        "complex imag part must be numeric",
                    )
                })?;
                return Ok(Expr {
                    span,
                    ty: None,
                    multi: Vec::new(),
                    kind: ExprKind::Const(ConstValue::Complex(rf, imf)),
                });
            }
        }
        let comp_ty = match (&r.ty, &i.ty) {
            (Some(t1), Some(t2)) if t1 == t2 && t1.is_float() => t1.clone(),
            (Some(t), None) | (None, Some(t)) if t.is_float() => t.clone(),
            (None, None) => GoType::Float64,
            _ => {
                return Err(go1_error(
                    self.cursor.file,
                    span,
                    "E-TYPE-ARGUMENT",
                    "type_check",
                    "complex() requires matching float32 or float64 arguments",
                ));
            }
        };
        self.check_assignable(&r, &comp_ty, None, "E-TYPE-ARGUMENT")?;
        self.check_assignable(&i, &comp_ty, None, "E-TYPE-ARGUMENT")?;
        let out_ty = if comp_ty == GoType::Float32 {
            GoType::Complex64
        } else {
            GoType::Complex128
        };
        Ok(Expr {
            span,
            ty: Some(out_ty),
            multi: Vec::new(),
            kind: ExprKind::BuiltinComplex(Box::new(r), Box::new(i)),
        })
    }

    pub(super) fn check_builtin_real_imag(
        &self,
        is_real: bool,
        arg: Expr,
        span: Range<usize>,
    ) -> Go1Result<Expr> {
        if let ExprKind::Const(ref v) = arg.kind {
            if arg.ty.is_none() {
                let (re, im) = v.as_exact_complex().ok_or_else(|| {
                    go1_error(
                        self.cursor.file,
                        arg.span.clone(),
                        "E-TYPE-ARGUMENT",
                        "type_check",
                        "real/imag requires complex argument",
                    )
                })?;
                return Ok(Expr {
                    span,
                    ty: None,
                    multi: Vec::new(),
                    kind: ExprKind::Const(ConstValue::Float(if is_real { re } else { im })),
                });
            }
        }
        let src_ty = arg.concrete_ty();
        let Some(out_ty) = self.env.underlying(&src_ty).complex_component() else {
            return Err(go1_error(
                self.cursor.file,
                arg.span,
                "E-TYPE-ARGUMENT",
                "type_check",
                format!(
                    "real/imag requires complex64 or complex128, found {}",
                    self.env.display_name(&src_ty)
                ),
            ));
        };
        Ok(Expr {
            span,
            ty: Some(out_ty),
            multi: Vec::new(),
            kind: if is_real {
                ExprKind::BuiltinReal(Box::new(arg))
            } else {
                ExprKind::BuiltinImag(Box::new(arg))
            },
        })
    }
}

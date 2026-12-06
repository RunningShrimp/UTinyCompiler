use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn primary_const_literal(
        &mut self,
        tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        match tok.text {
            "true" => Ok(Expr {
                span,
                ty: None,
                multi: Vec::new(),
                kind: ExprKind::Const(ConstValue::Bool(true)),
            }),
            "false" => Ok(Expr {
                span,
                ty: None,
                multi: Vec::new(),
                kind: ExprKind::Const(ConstValue::Bool(false)),
            }),
            "nil" => Ok(Expr {
                span,
                ty: None,
                multi: Vec::new(),
                kind: ExprKind::Const(ConstValue::Nil),
            }),
            "iota" => {
                let val = self.iota.ok_or_else(|| {
                    go1_error(
                        self.cursor.file,
                        span.clone(),
                        "E-GO1-BIND",
                        "bind",
                        "cannot use iota outside a const declaration",
                    )
                })?;
                Ok(Expr {
                    span,
                    ty: None,
                    multi: Vec::new(),
                    kind: ExprKind::Const(ConstValue::Int(BigInt::from_i64(val))),
                })
            }
            text if text.starts_with('"') || text.starts_with('`') => {
                let bytes = decode_go_string(text).ok_or_else(|| {
                    go1_error(
                        self.cursor.file,
                        span.clone(),
                        "E-GO1-SYNTAX",
                        "parse",
                        format!("invalid string literal {text}"),
                    )
                })?;
                Ok(Expr {
                    span,
                    ty: None,
                    multi: Vec::new(),
                    kind: ExprKind::Const(ConstValue::Str(bytes)),
                })
            }
            text if text.starts_with('\'') => {
                let ch = decode_go_rune(text).ok_or_else(|| {
                    go1_error(
                        self.cursor.file,
                        span.clone(),
                        "E-GO1-SYNTAX",
                        "parse",
                        format!("invalid rune literal {text}"),
                    )
                })?;
                Ok(Expr {
                    span,
                    ty: None,
                    multi: Vec::new(),
                    kind: ExprKind::Const(ConstValue::Rune(BigInt::from_i64(i64::from(ch as u32)))),
                })
            }
            text if text.as_bytes()[0].is_ascii_digit() || text.starts_with('.') => {
                let val = parse_go_number_literal(text, self.cursor.file, span.clone())?;
                Ok(Expr {
                    span,
                    ty: None,
                    multi: Vec::new(),
                    kind: ExprKind::Const(val),
                })
            }
            _ => Err(go1_error(
                self.cursor.file,
                span,
                "E-GO1-SYNTAX",
                "parse",
                "expected expression",
            )),
        }
    }
}

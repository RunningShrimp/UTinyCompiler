use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn parse_composite_element(&mut self, elem_ty: &GoType) -> Go1Result<Expr> {
        if self.cursor.peek().is_some_and(|t| t.text == "{") {
            let span = self.cursor.peek().unwrap().span.clone();
            self.cursor.expect("{")?;
            let under = self.env.underlying(elem_ty).clone();
            return match under {
                GoType::Struct(_) | GoType::Map(..) => {
                    self.parse_struct_literal(elem_ty.clone(), span)
                }
                GoType::Slice(inner_elem) => {
                    let mut elems = Vec::new();
                    while !self.cursor.consume("}") {
                        if self.cursor.consume(";") {
                            continue;
                        }
                        let e = self.parse_composite_element(&inner_elem)?;
                        self.check_assignable(&e, &inner_elem, None, "E-TYPE-ARRAY-INIT")?;
                        elems.push(e);
                        if self.cursor.consume("}") {
                            break;
                        }
                        self.cursor.expect(",")?;
                        let _ = self.cursor.consume(";");
                    }
                    Ok(Expr {
                        span,
                        ty: Some(elem_ty.clone()),
                        multi: Vec::new(),
                        kind: ExprKind::SliceLit {
                            slice_ty: elem_ty.clone(),
                            elems,
                        },
                    })
                }
                GoType::Array(inner_elem, len) => {
                    let mut elems = Vec::new();
                    while !self.cursor.consume("}") {
                        if self.cursor.consume(";") {
                            continue;
                        }
                        let e = self.parse_composite_element(&inner_elem)?;
                        self.check_assignable(&e, &inner_elem, None, "E-TYPE-ARRAY-INIT")?;
                        elems.push(e);
                        if self.cursor.consume("}") {
                            break;
                        }
                        self.cursor.expect(",")?;
                        let _ = self.cursor.consume(";");
                    }
                    if (elems.len() as u64) > len {
                        return Err(go1_error(
                            self.cursor.file,
                            span,
                            "E-TYPE-ARRAY-INIT",
                            "type_check",
                            format!(
                                "array literal has {} elements but length is {len}",
                                elems.len()
                            ),
                        ));
                    }
                    Ok(Expr {
                        span,
                        ty: Some(elem_ty.clone()),
                        multi: Vec::new(),
                        kind: ExprKind::ArrayLit {
                            array_ty: elem_ty.clone(),
                            elems,
                        },
                    })
                }
                _ => Err(go1_error(
                    self.cursor.file,
                    span,
                    "E-TYPE-STRUCT-INIT",
                    "type_check",
                    format!(
                        "cannot construct omitted-type composite literal for {}",
                        self.env.display_name(elem_ty)
                    ),
                )),
            };
        }
        let raw = self.parse_expr(1)?;
        self.resolve_generic_func_ref(raw, elem_ty)
    }
}

use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn parse_struct_literal(
        &mut self,
        target: GoType,
        start_span: Range<usize>,
    ) -> Go1Result<Expr> {
        // Go 1.24: Generic type alias to map (e.g. `Set[string]{"go": true}`)
        if let GoType::Map(kty, vty) = self.env.underlying(&target).clone() {
            let mut entries = Vec::new();
            while !self.cursor.consume("}") {
                if self.cursor.consume(";") {
                    continue;
                }
                let k = self.parse_expr(1)?;
                self.check_assignable(&k, &kty, None, "E-TYPE-ASSIGN")?;
                self.cursor.expect(":")?;
                let v = self.parse_composite_element(&vty)?;
                self.check_assignable(&v, &vty, None, "E-TYPE-ASSIGN")?;
                entries.push((k, v));
                if self.cursor.consume("}") {
                    break;
                }
                self.cursor.expect(",")?;
                let _ = self.cursor.consume(";");
            }
            return Ok(Expr {
                span: start_span,
                ty: Some(target.clone()),
                multi: Vec::new(),
                kind: ExprKind::MapLit {
                    map_ty: target,
                    entries,
                },
            });
        }
        let GoType::Struct(sid) = *self.env.underlying(&target) else {
            return Err(go1_error(
                self.cursor.file,
                start_span,
                "E-TYPE-STRUCT-INIT",
                "type_check",
                format!(
                    "cannot construct struct literal for non-struct type {}",
                    self.env.display_name(&target)
                ),
            ));
        };
        let sdef = self.env.structs[sid].clone();
        let mut fields: Vec<Option<Expr>> = vec![None; sdef.fields.len()];
        type PromotedInitMap = BTreeMap<usize, Vec<(Vec<(usize, usize)>, Expr, Range<usize>)>>;
        let mut promoted_fields: PromotedInitMap = BTreeMap::new();
        let mut positional = 0_usize;
        let mut saw_keyed = false;
        let mut saw_pos = false;

        while !self.cursor.consume("}") {
            if self.cursor.consume(";") {
                continue;
            }
            let is_keyed = matches!(
                self.cursor.tokens.as_slice(),
                [name, colon, ..] if is_identifier(name.text) && colon.text == ":"
            );
            if is_keyed {
                if saw_pos {
                    return Err(go1_error(
                        self.cursor.file,
                        self.cursor.peek().unwrap().span.clone(),
                        "E-TYPE-STRUCT-INIT",
                        "type_check",
                        "cannot mix keyed and unkeyed fields in struct literal",
                    ));
                }
                saw_keyed = true;
                let fname = self.cursor.expect_identifier()?;
                self.cursor.expect(":")?;
                if let Some(fidx) = sdef.fields.iter().position(|f| f.name == fname.text) {
                    if fields[fidx].is_some() || promoted_fields.contains_key(&fidx) {
                        return Err(go1_error(
                            self.cursor.file,
                            fname.span.clone(),
                            "E-TYPE-STRUCT-LIT-KEY",
                            "type_check",
                            format!("duplicate field {:?} in struct literal", fname.text),
                        ));
                    }
                    let val = self.parse_composite_element(&sdef.fields[fidx].ty)?;
                    self.check_assignable(&val, &sdef.fields[fidx].ty, None, "E-TYPE-STRUCT-INIT")?;
                    fields[fidx] = Some(val);
                } else {
                    // Go 1.27: promoted embedded field key (e.g. `Gopher{Name: "Gopher", Burrow: "B42"}`)
                    let path = match self.env.resolve_promoted_struct_field_path(sid, fname.text) {
                        Ok(Some(p)) if p.len() >= 2 => p,
                        Ok(_) => {
                            return Err(go1_error(
                                self.cursor.file,
                                fname.span.clone(),
                                "E-TYPE-UNKNOWN-FIELD",
                                "type_check",
                                format!(
                                    "unknown field {:?} in struct literal {}",
                                    fname.text, sdef.name
                                ),
                            ));
                        }
                        Err(_) => {
                            return Err(go1_error(
                                self.cursor.file,
                                fname.span.clone(),
                                "E-TYPE-STRUCT-LIT-KEY",
                                "type_check",
                                format!(
                                    "ambiguous promoted field {:?} in struct literal {}",
                                    fname.text, sdef.name
                                ),
                            ));
                        }
                    };
                    let top_idx = path[0].1;
                    if fields[top_idx].is_some() {
                        return Err(go1_error(
                            self.cursor.file,
                            fname.span.clone(),
                            "E-TYPE-STRUCT-LIT-KEY",
                            "type_check",
                            format!(
                                "promoted field {:?} conflicts with direct initialization of embedded field {}",
                                fname.text, sdef.fields[top_idx].name
                            ),
                        ));
                    }
                    let (leaf_sid, leaf_idx) = *path.last().unwrap();
                    let leaf_ty = self.env.structs[leaf_sid].fields[leaf_idx].ty.clone();
                    let val = self.parse_composite_element(&leaf_ty)?;
                    self.check_assignable(&val, &leaf_ty, None, "E-TYPE-STRUCT-INIT")?;
                    promoted_fields.entry(top_idx).or_default().push((
                        path[1..].to_vec(),
                        val,
                        fname.span.clone(),
                    ));
                }
            } else {
                if saw_keyed {
                    return Err(go1_error(
                        self.cursor.file,
                        self.cursor.peek().map(|t| t.span.clone()).unwrap_or(0..0),
                        "E-TYPE-STRUCT-INIT",
                        "type_check",
                        "cannot mix keyed and unkeyed fields in struct literal",
                    ));
                }
                saw_pos = true;
                if positional >= sdef.fields.len() {
                    return Err(go1_error(
                        self.cursor.file,
                        start_span,
                        "E-TYPE-STRUCT-INIT",
                        "type_check",
                        format!("too many values in struct literal {}", sdef.name),
                    ));
                }
                let val = self.parse_composite_element(&sdef.fields[positional].ty)?;
                self.check_assignable(
                    &val,
                    &sdef.fields[positional].ty,
                    None,
                    "E-TYPE-STRUCT-INIT",
                )?;
                fields[positional] = Some(val);
                positional += 1;
            }
            if self.cursor.consume("}") {
                break;
            }
            self.cursor.expect(",")?;
            let _ = self.cursor.consume(";");
        }
        if saw_pos && positional != sdef.fields.len() {
            return Err(go1_error(
                self.cursor.file,
                start_span,
                "E-TYPE-STRUCT-INIT",
                "type_check",
                format!(
                    "positional struct literal for {} requires all {} fields",
                    sdef.name,
                    sdef.fields.len()
                ),
            ));
        }
        // Materialize Go 1.27 promoted embedded field initializations into nested StructLits
        for (top_idx, sub_inits) in promoted_fields {
            let emb_ty = sdef.fields[top_idx].ty.clone();
            let GoType::Struct(emb_sid) = *self.env.underlying(&emb_ty) else {
                return Err(go1_error(
                    self.cursor.file,
                    start_span,
                    "E-TYPE-STRUCT-LIT-KEY",
                    "type_check",
                    "promoted struct literal key requires value-embedded struct",
                ));
            };
            let mut sub_fields: Vec<Option<Expr>> =
                vec![None; self.env.structs[emb_sid].fields.len()];
            for (sub_path, val, fspan) in sub_inits {
                let leaf_idx = sub_path[0].1;
                if sub_fields[leaf_idx].is_some() {
                    return Err(go1_error(
                        self.cursor.file,
                        fspan,
                        "E-TYPE-STRUCT-LIT-KEY",
                        "type_check",
                        "duplicate promoted field initialization in struct literal",
                    ));
                }
                sub_fields[leaf_idx] = Some(val);
            }
            fields[top_idx] = Some(Expr {
                span: start_span.clone(),
                ty: Some(emb_ty.clone()),
                multi: Vec::new(),
                kind: ExprKind::StructLit {
                    struct_ty: emb_ty,
                    fields: sub_fields,
                },
            });
        }
        Ok(Expr {
            span: start_span,
            ty: Some(target.clone()),
            multi: Vec::new(),
            kind: ExprKind::StructLit {
                struct_ty: target,
                fields,
            },
        })
    }
}

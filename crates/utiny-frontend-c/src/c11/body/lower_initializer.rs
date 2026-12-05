use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn lower_initializer(
        &mut self,
        init: &InitItem,
        expected: &C11Type,
        span: &Range<usize>,
    ) -> C11Result<()> {
        if let C11Type::Array(elem_ty, len) = expected {
            if matches!(**elem_ty, C11Type::Char | C11Type::SChar | C11Type::UChar) {
                let str_bytes = match init {
                    InitItem::Expr(Expr::StringLit(bytes, _)) => Some(bytes.as_slice()),
                    InitItem::List(items, _) => match items.as_slice() {
                        [(None, InitItem::Expr(Expr::StringLit(bytes, _)))] => {
                            Some(bytes.as_slice())
                        }
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(bytes) = str_bytes {
                    let arr_ir = self.env.intern_ir(expected);
                    let elem_ir = self.env.intern_ir(elem_ty);
                    let total = *len as usize;
                    for i in 0..total {
                        let b = bytes.get(i).copied().unwrap_or(0);
                        self.emit(InstructionV2::ConstInt {
                            ty: elem_ir,
                            bits: u64::from(b),
                        });
                    }
                    self.emit(InstructionV2::MakeArray {
                        ty: arr_ir,
                        len: *len,
                    });
                    return Ok(());
                }
            }
        }
        match (init, expected) {
            (InitItem::Expr(expr), _) => self.lower_expr_converted(expr, expected),
            (InitItem::List(items, lspan), C11Type::Array(elem_ty, len)) => {
                let arr_ir = self.env.intern_ir(expected);
                let elem_ir = self.env.intern_ir(elem_ty);
                let has_index_desig = items
                    .iter()
                    .any(|(d, _)| matches!(d, Some(InitDesig::Index(_))));
                if has_index_desig {
                    let mut slots: Vec<Option<&InitItem>> = vec![None; *len as usize];
                    let mut cursor = 0usize;
                    for (desig, item) in items {
                        let idx = match desig {
                            Some(InitDesig::Index(ci)) => {
                                if *ci < 0 || (*ci as u128) >= u128::from(*len) {
                                    return Err(c11_error(
                                        self.file,
                                        lspan.clone(),
                                        "E-TYPE-ARRAY-INIT",
                                        "type_check",
                                        format!(
                                            "array designator index {ci} out of bounds for length {len}"
                                        ),
                                    ));
                                }
                                *ci as usize
                            }
                            Some(InitDesig::Field(_)) => {
                                return Err(c11_error(
                                    self.file,
                                    lspan.clone(),
                                    "E-TYPE-ARRAY-INIT",
                                    "type_check",
                                    "field designator cannot initialize an array",
                                ));
                            }
                            None => {
                                if (cursor as u64) >= *len {
                                    return Err(c11_error(
                                        self.file,
                                        lspan.clone(),
                                        "E-TYPE-ARRAY-INIT",
                                        "type_check",
                                        format!("too many initializers for array of length {len}"),
                                    ));
                                }
                                cursor
                            }
                        };
                        slots[idx] = Some(item);
                        cursor = idx + 1;
                    }
                    for slot in slots {
                        if let Some(item) = slot {
                            self.lower_initializer(item, elem_ty, lspan)?;
                        } else {
                            self.emit(InstructionV2::ZeroInit(elem_ir));
                        }
                    }
                    self.emit(InstructionV2::MakeArray {
                        ty: arr_ir,
                        len: *len,
                    });
                    return Ok(());
                }
                if (items.len() as u64) > *len {
                    return Err(c11_error(
                        self.file,
                        lspan.clone(),
                        "E-TYPE-ARRAY-INIT",
                        "type_check",
                        format!(
                            "too many initializers ({}) for array of length {len}",
                            items.len()
                        ),
                    ));
                }
                for (desig, item) in items {
                    if desig.is_some() {
                        return Err(c11_error(
                            self.file,
                            lspan.clone(),
                            "E-TYPE-ARRAY-INIT",
                            "type_check",
                            "field designator cannot initialize an array",
                        ));
                    }
                    self.lower_initializer(item, elem_ty, lspan)?;
                }
                for _ in (items.len() as u64)..*len {
                    self.emit(InstructionV2::ZeroInit(elem_ir));
                }
                self.emit(InstructionV2::MakeArray {
                    ty: arr_ir,
                    len: *len,
                });
                Ok(())
            }
            (InitItem::List(items, lspan), C11Type::Struct(sid)) => {
                let sdef = self.env.structs[*sid].clone();
                let mut field_inits: Vec<Option<&InitItem>> = vec![None; sdef.fields.len()];
                let mut cursor = 0_usize;
                for (desig, item) in items {
                    let target_idx = match desig {
                        Some(InitDesig::Field(fname)) => {
                            let Some(idx) = sdef.fields.iter().position(|f| f.name == *fname)
                            else {
                                return Err(c11_error(
                                    self.file,
                                    lspan.clone(),
                                    "E-TYPE-UNKNOWN-FIELD",
                                    "type_check",
                                    format!("struct {} has no field {fname}", sdef.name),
                                ));
                            };
                            cursor = idx + 1;
                            idx
                        }
                        Some(InitDesig::Index(_)) => {
                            return Err(c11_error(
                                self.file,
                                lspan.clone(),
                                "E-TYPE-STRUCT-INIT",
                                "type_check",
                                "array designator cannot initialize a struct",
                            ));
                        }
                        None => {
                            if cursor >= sdef.fields.len() {
                                return Err(c11_error(
                                    self.file,
                                    lspan.clone(),
                                    "E-TYPE-STRUCT-INIT",
                                    "type_check",
                                    format!("too many initializers for struct {}", sdef.name),
                                ));
                            }
                            let idx = cursor;
                            cursor += 1;
                            idx
                        }
                    };
                    field_inits[target_idx] = Some(item);
                }
                for (fdef, opt_init) in sdef.fields.iter().zip(field_inits) {
                    if let Some(item) = opt_init {
                        self.lower_initializer(item, &fdef.ty, lspan)?;
                    } else {
                        let fir = self.env.intern_ir(&fdef.ty);
                        self.emit(InstructionV2::ZeroInit(fir));
                    }
                }
                self.emit(InstructionV2::MakeStruct { ty: sdef.ir_id });
                Ok(())
            }
            (InitItem::List(items, lspan), C11Type::Union(uid)) => {
                let udef = self.env.unions[*uid].clone();
                if items.is_empty() {
                    self.emit(InstructionV2::ZeroInit(udef.ir_id));
                    return Ok(());
                }
                if items.len() > 1 {
                    return Err(c11_error(
                        self.file,
                        lspan.clone(),
                        "E-TYPE-UNION-INIT",
                        "type_check",
                        "union initializer may initialize only one member",
                    ));
                }
                let (desig, item) = &items[0];
                let fidx = match desig {
                    Some(InitDesig::Field(fname)) => udef
                        .fields
                        .iter()
                        .position(|(n, _)| n == fname)
                        .ok_or_else(|| {
                            c11_error(
                                self.file,
                                lspan.clone(),
                                "E-TYPE-UNKNOWN-FIELD",
                                "type_check",
                                format!("union {} has no field {fname}", udef.name),
                            )
                        })?,
                    Some(InitDesig::Index(_)) => {
                        return Err(c11_error(
                            self.file,
                            lspan.clone(),
                            "E-TYPE-UNION-INIT",
                            "type_check",
                            "array designator cannot initialize a union",
                        ));
                    }
                    None => 0,
                };
                self.lower_initializer(item, &udef.fields[fidx].1, lspan)?;
                self.emit(InstructionV2::MakeUnion {
                    ty: udef.ir_id,
                    field_idx: fidx,
                });
                Ok(())
            }
            (InitItem::List(items, lspan), scalar) => {
                if items.is_empty() {
                    let ir = self.env.intern_ir(scalar);
                    self.emit(InstructionV2::ZeroInit(ir));
                    return Ok(());
                }
                if items.len() != 1 || items[0].0.is_some() {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-ASSIGN",
                        "type_check",
                        "scalar initializer list must contain a single expression",
                    ));
                }
                self.lower_initializer(&items[0].1, scalar, lspan)
            }
        }
    }

    pub(super) fn get_or_create_label(&mut self, name: &str) -> Option<usize> {
        if !self.emit_ir {
            return None;
        }
        if let Some(&blk) = self.labels.get(name) {
            Some(blk)
        } else {
            let blk = self.new_block();
            self.labels.insert(name.to_owned(), blk);
            Some(blk)
        }
    }
}

use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    pub(super) fn lower_ctor_pattern_test(
        &mut self,
        pat: &Pattern,
        scrut_slot: usize,
        scrut_ty: &Ty,
        matched: usize,
        failed: usize,
    ) {
        let (variant_idx, fields, is_struct_variant): (usize, Vec<Pattern>, bool) = match &pat.kind
        {
            PatternKind::Path(path) => (self.variant_index_of(path, scrut_ty), Vec::new(), false),
            PatternKind::TupleStruct { path, fields } => {
                (self.variant_index_of(path, scrut_ty), fields.clone(), false)
            }
            PatternKind::Struct { path, fields, .. } => {
                let ps: Vec<Pattern> = fields.iter().map(|f| f.pat.clone()).collect();
                (self.variant_index_of(path, scrut_ty), ps, true)
            }
            _ => (usize::MAX, Vec::new(), false),
        };
        let peeled = peel_ty(scrut_ty);
        match &peeled {
            Ty::Option(_) => {
                let want = variant_idx; // 0=Some, 1=None
                self.load_scrut(scrut_slot, scrut_ty);
                let e = self.ty_id(&peeled);
                self.emit(Inst::TaggedEnumTag { ty: e });
                self.const_int(&Ty::Int(super::super::types::IntKind::U32), want as i128);
                self.emit(Inst::CompareAt {
                    ty: self.cx.table.u32_id(),
                    op: CompareOpV2::Eq,
                    source: pat.span.clone(),
                });
                if fields.is_empty() {
                    self.branch(matched, failed);
                } else {
                    let sub_block = self.new_block();
                    self.branch(sub_block, failed);
                    self.set_block(sub_block);
                    // Extract payload and test subpattern.
                    let inner = match &peeled {
                        Ty::Option(t) => (**t).clone(),
                        _ => Ty::Infer,
                    };
                    let payload_slot = self.new_cell_slot(&inner);
                    self.alloc_cell(payload_slot);
                    self.load_scrut(scrut_slot, scrut_ty);
                    self.emit(Inst::TaggedEnumPayloadAt {
                        ty: e,
                        variant_idx: want,
                        field_idx: 0,
                        source: pat.span.clone(),
                    });
                    self.store_slot(payload_slot);
                    self.lower_pattern_test(&fields[0], payload_slot, &inner, matched, failed);
                }
            }
            Ty::Result(_, _) => {
                let want = variant_idx; // 0=Ok, 1=Err
                self.load_scrut(scrut_slot, scrut_ty);
                let e = self.ty_id(&peeled);
                self.emit(Inst::TaggedEnumTag { ty: e });
                self.const_int(&Ty::Int(super::super::types::IntKind::U32), want as i128);
                self.emit(Inst::CompareAt {
                    ty: self.cx.table.u32_id(),
                    op: CompareOpV2::Eq,
                    source: pat.span.clone(),
                });
                if fields.is_empty() {
                    self.branch(matched, failed);
                } else {
                    let sub_block = self.new_block();
                    self.branch(sub_block, failed);
                    self.set_block(sub_block);
                    let inner = match &peeled {
                        Ty::Result(t, er) => {
                            if want == 0 {
                                (**t).clone()
                            } else {
                                (**er).clone()
                            }
                        }
                        _ => Ty::Infer,
                    };
                    let payload_slot = self.new_cell_slot(&inner);
                    self.alloc_cell(payload_slot);
                    self.load_scrut(scrut_slot, scrut_ty);
                    self.emit(Inst::TaggedEnumPayloadAt {
                        ty: e,
                        variant_idx: want,
                        field_idx: 0,
                        source: pat.span.clone(),
                    });
                    self.store_slot(payload_slot);
                    self.lower_pattern_test(&fields[0], payload_slot, &inner, matched, failed);
                }
            }
            Ty::Enum { id, args } => {
                let edef = &self.prog.enums[*id];
                let subst = super::super::types::make_subst(&edef.type_params, args);
                let e = self.ty_id(&peeled);
                self.load_scrut(scrut_slot, scrut_ty);
                self.emit(Inst::TaggedEnumTag { ty: e });
                self.const_int(
                    &Ty::Int(super::super::types::IntKind::U32),
                    variant_idx as i128,
                );
                self.emit(Inst::CompareAt {
                    ty: self.cx.table.u32_id(),
                    op: CompareOpV2::Eq,
                    source: pat.span.clone(),
                });
                if fields.is_empty() {
                    self.branch(matched, failed);
                } else {
                    let sub_block = self.new_block();
                    self.branch(sub_block, failed);
                    self.set_block(sub_block);
                    let vdef = &edef.variants[variant_idx];
                    // Conjunctive subpattern tests on each field.
                    let mut next_blocks: Vec<usize> = Vec::new();
                    for _ in &fields {
                        next_blocks.push(self.new_block());
                    }
                    for (fi, fp) in fields.iter().enumerate() {
                        let fty = if is_struct_variant {
                            // For struct patterns fields are in pattern order; look up by name
                            // via the pattern's field name list handled by caller. Use index order.
                            vdef.fields
                                .get(fi)
                                .map(|(_, t)| t.subst(&subst))
                                .unwrap_or(Ty::Infer)
                        } else {
                            vdef.fields
                                .get(fi)
                                .map(|(_, t)| t.subst(&subst))
                                .unwrap_or(Ty::Infer)
                        };
                        let payload_slot = self.new_cell_slot(&fty);
                        self.alloc_cell(payload_slot);
                        self.load_scrut(scrut_slot, scrut_ty);
                        self.emit(Inst::TaggedEnumPayloadAt {
                            ty: e,
                            variant_idx,
                            field_idx: fi,
                            source: pat.span.clone(),
                        });
                        self.store_slot(payload_slot);
                        let next = next_blocks[fi];
                        self.lower_pattern_test(fp, payload_slot, &fty, next, failed);
                        self.set_block(next);
                    }
                    self.jump(matched);
                }
            }
            Ty::Struct { id, args } => {
                // Struct pattern: test each field subpattern conjunctively.
                let sdef = &self.prog.structs[*id];
                let subst = super::super::types::make_subst(&sdef.type_params, args);
                let struct_ty = self.ty_id(&peeled);
                if fields.is_empty() {
                    self.jump(matched);
                    return;
                }
                let field_names: Vec<String> = match &pat.kind {
                    PatternKind::Struct { fields, .. } => {
                        fields.iter().map(|f| f.name.clone()).collect()
                    }
                    _ => sdef.fields.iter().map(|f| f.name.clone()).collect(),
                };
                let mut next_blocks: Vec<usize> = Vec::new();
                for _ in &fields {
                    next_blocks.push(self.new_block());
                }
                for (fi, fp) in fields.iter().enumerate() {
                    let (idx, fty) = if let Some((i, fd)) = sdef
                        .fields
                        .iter()
                        .enumerate()
                        .find(|(_, f)| f.name == field_names[fi])
                    {
                        (i, fd.ty.subst(&subst))
                    } else {
                        (fi, Ty::Infer)
                    };
                    let _ = idx;
                    let payload_slot = self.new_cell_slot(&fty);
                    self.alloc_cell(payload_slot);
                    self.load_scrut(scrut_slot, scrut_ty);
                    self.emit(Inst::ProjectField {
                        ty: struct_ty,
                        field_idx: idx,
                    });
                    self.store_slot(payload_slot);
                    let next = next_blocks[fi];
                    self.lower_pattern_test(fp, payload_slot, &fty, next, failed);
                    self.set_block(next);
                }
                self.jump(matched);
            }
            _ => {
                self.jump(matched);
            }
        }
    }

    /// Resolves a constructor path to its variant index (Option/Result/user enum).
    fn variant_index_of(&self, path: &[String], scrut_ty: &Ty) -> usize {
        let last = path.last().map(String::as_str).unwrap_or("");
        let peeled = peel_ty(scrut_ty);
        match &peeled {
            Ty::Option(_) => {
                if last == "Some" {
                    0
                } else {
                    1
                }
            }
            Ty::Result(_, _) => {
                if last == "Ok" {
                    0
                } else {
                    1
                }
            }
            Ty::Enum { id, .. } => self.prog.enums[*id]
                .variants
                .iter()
                .position(|v| v.name == last)
                .unwrap_or(0),
            _ => 0,
        }
    }
}

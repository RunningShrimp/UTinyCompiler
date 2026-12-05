use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    /// Returns (creating if needed) the value-consuming drop glue `fn(val: T)`.
    /// Registered BEFORE the body is built so recursive types terminate.
    pub(super) fn drop_val_glue_for(&mut self, ty: &Ty) -> usize {
        let key = ty.clone();
        if let Some(&idx) = self.cx.drop_val_glues.get(&key) {
            return idx;
        }
        let glue_name = format!("__drop_val_{}", self.ty_id(ty).0);
        let idx = self.cx.fns.len();
        self.cx.fns.push(FunctionIrV2 {
            name: glue_name,
            params: Vec::new(),
            results: Vec::new(),
            entry: 0,
            blocks: Vec::new(),
        });
        self.cx.drop_val_glues.insert(key.clone(), idx);
        // Body.
        let value_ty = self.ty_id(ty);
        let mut g = GlueBuilder {
            fl: self,
            insts: vec![Inst::ScopeEnter],
            blocks: Vec::new(),
            scratch: 1,
        };
        match ty {
            Ty::Struct { id, args } => {
                let sdef = g.fl.prog.structs[*id].clone();
                let subst = super::super::types::make_subst(&sdef.type_params, args);
                for (i, f) in sdef.fields.iter().enumerate() {
                    let fty = f.ty.subst(&subst);
                    if !g.fl.prog.needs_drop(&fty) {
                        continue;
                    }
                    g.emit(Inst::LoadLocal(0));
                    g.emit(Inst::ProjectField {
                        ty: value_ty,
                        field_idx: i,
                    });
                    let fid = g.fl.ty_id(&fty);
                    g.drop_value(&fty, fid);
                }
            }
            Ty::Box(inner) => {
                if g.fl.prog.needs_drop(inner) {
                    g.emit(Inst::LoadLocal(0));
                    g.emit(Inst::LoadPtrAt {
                        ptr_ty: value_ty,
                        volatile: false,
                        atomic: false,
                        source: dummy_span(),
                    });
                    let inner_id = g.fl.ty_id(inner);
                    g.drop_value(inner, inner_id);
                }
                g.emit(Inst::LoadLocal(0));
                g.emit(Inst::HeapFreeAt {
                    ptr_ty: value_ty,
                    source: dummy_span(),
                });
            }
            Ty::Option(_) | Ty::Result(_, _) | Ty::Enum { .. } => {
                let variants: Vec<(usize, Vec<Ty>)> = match ty {
                    Ty::Option(t) => vec![(0, vec![(**t).clone()]), (1, vec![])],
                    Ty::Result(t, e) => vec![(0, vec![(**t).clone()]), (1, vec![(**e).clone()])],
                    Ty::Enum { id, args } => {
                        let edef = &g.fl.prog.enums[*id];
                        let subst = super::super::types::make_subst(&edef.type_params, args);
                        edef.variants
                            .iter()
                            .enumerate()
                            .map(|(i, v)| {
                                (
                                    i,
                                    v.fields
                                        .iter()
                                        .map(|(_, ft)| ft.subst(&subst))
                                        .filter(|t| !matches!(t, Ty::Unit))
                                        .collect::<Vec<_>>(),
                                )
                            })
                            .collect()
                    }
                    _ => unreachable!(),
                };
                // tag dispatch: each compare block loads the tag itself (blocks start
                // with an empty operand stack).
                let end_block = variants.len() * 2;
                for (i, (vi, fields)) in variants.iter().enumerate() {
                    let case_block = g.blocks.len() + 1;
                    let next_block = if i + 1 < variants.len() {
                        (i + 1) * 2
                    } else {
                        end_block
                    };
                    g.emit(Inst::LoadLocal(0));
                    g.emit(Inst::TaggedEnumTag { ty: value_ty });
                    g.emit(Inst::ConstInt {
                        ty: g.fl.cx.table.u32_id(),
                        bits: *vi as u64,
                    });
                    g.emit(Inst::CompareAt {
                        ty: g.fl.cx.table.u32_id(),
                        op: CompareOpV2::Eq,
                        source: dummy_span(),
                    });
                    // compare block (current position)
                    g.blocks.push(BlockIrV2 {
                        instructions: std::mem::take(&mut g.insts),
                        terminator: TerminatorV2::Branch {
                            if_true: case_block,
                            if_false: next_block,
                        },
                    });
                    let mut case_insts: Vec<Inst> = Vec::new();
                    for (fi, fty) in fields.iter().enumerate() {
                        if !g.fl.prog.needs_drop(fty) {
                            continue;
                        }
                        case_insts.push(Inst::LoadLocal(0));
                        case_insts.push(Inst::TaggedEnumPayloadAt {
                            ty: value_ty,
                            variant_idx: *vi,
                            field_idx: fi,
                            source: dummy_span(),
                        });
                        let fid = g.fl.ty_id(fty);
                        let mut sub = GlueBuilder {
                            fl: g.fl,
                            insts: case_insts,
                            blocks: Vec::new(),
                            scratch: g.scratch,
                        };
                        sub.drop_value(fty, fid);
                        case_insts = sub.insts;
                        g.scratch = sub.scratch;
                    }
                    // case block
                    g.blocks.push(BlockIrV2 {
                        instructions: case_insts,
                        terminator: TerminatorV2::Jump { target: end_block },
                    });
                }
                debug_assert_eq!(g.blocks.len(), end_block);
                g.blocks.push(BlockIrV2 {
                    instructions: Vec::new(),
                    terminator: TerminatorV2::Return { count: 0 },
                });
            }
            _ => {
                g.emit(Inst::Drop);
            }
        }
        let blocks = if matches!(ty, Ty::Option(_) | Ty::Result(_, _) | Ty::Enum { .. }) {
            g.blocks
        } else {
            let mut blocks = g.finish();
            let last = blocks.last_mut().expect("non-empty");
            last.instructions.push(Inst::ScopeExit);
            last.terminator = TerminatorV2::Return { count: 0 };
            blocks
        };
        let name = self.cx.fns[idx].name.clone();
        self.cx.fns[idx] = FunctionIrV2 {
            name,
            params: vec![value_ty],
            results: Vec::new(),
            entry: 0,
            blocks,
        };
        idx
    }

    /// Returns (creating if needed) the drop glue fn `fn(val_ptr: *T)`.
    pub(super) fn drop_glue_for(&mut self, ty: &Ty) -> usize {
        self.rec_depth += 1;
        assert!(self.rec_depth <= 50000, "REC drop_glue");
        let key = ty.clone();
        if let Some(&idx) = self.cx.drop_glues.get(&key) {
            return idx;
        }
        let glue_name = format!("__drop_glue_{}", self.ty_id(ty).0);
        let idx = self.cx.fns.len();
        self.cx.fns.push(FunctionIrV2 {
            name: glue_name.clone(),
            params: Vec::new(),
            results: Vec::new(),
            entry: 0,
            blocks: Vec::new(),
        });
        self.cx.drop_glues.insert(key.clone(), idx);
        let (params, blocks) = self.build_drop_glue(ty);
        self.cx.fns[idx] = FunctionIrV2 {
            name: glue_name,
            params,
            results: Vec::new(),
            entry: 0,
            blocks,
        };
        idx
    }

    fn build_drop_glue(&mut self, ty: &Ty) -> (Vec<TypeId>, Vec<BlockIrV2>) {
        let t_id = self.ty_id(ty);
        let ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: t_id,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        // Scratch slot layout: 0 = param ptr, 1 = scratch value (typed per use site).
        let mut g = GlueBuilder {
            fl: self,
            insts: Vec::new(),
            blocks: Vec::new(),
            scratch: 1,
        };
        // 1. User-defined Drop::drop(&mut self).
        let drop_fn = match ty {
            Ty::Struct { id, .. } => g.fl.prog.drop_impls_struct.get(id).copied(),
            Ty::Enum { id, .. } => g.fl.prog.drop_impls_enum.get(id).copied(),
            _ => None,
        };
        if let Some(df) = drop_fn {
            let callee = g.fl.cx.fn_index_for(g.fl.prog, df, &[]);
            g.emit(Inst::LoadLocal(0));
            g.emit(Inst::CallDirect { function: callee });
        }
        // 2. Recursive content cleanup: load the value into scratch and drop contents.
        g.emit(Inst::LoadLocal(0));
        g.emit(Inst::LoadPtrAt {
            ptr_ty,
            volatile: false,
            atomic: false,
            source: dummy_span(),
        });
        g.drop_value(ty, ptr_ty);
        let blocks = g.finish();
        (vec![ptr_ty], blocks)
    }

    pub(super) fn emit_zero_value(&mut self, ty: &Ty) {
        match ty {
            Ty::Bool => self.const_bool(false),
            Ty::Char => self.const_int(&Ty::Char, 0),
            t if t.is_int() => self.const_int(t, 0),
            Ty::Float(_) | Ty::FloatVar => {
                let id = self.ty_id(ty);
                self.emit(Inst::ConstFloat { ty: id, bits: 0 });
            }
            Ty::Str | Ty::String => self.const_string(""),
            Ty::Option(_) => {
                // `ZeroInit` would produce `Some(<zero>)`; the neutral value is `None`.
                let id = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: id,
                    variant_idx: 1,
                });
            }
            _ => {
                let id = self.ty_id(ty);
                self.emit(Inst::ZeroInit(id));
            }
        }
    }
}

use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    /// Registers RAII cleanup for a droppable local cell.
    pub(super) fn register_drop_for(&mut self, slot: usize, ty: &Ty) {
        if matches!(ty, Ty::RefGuard { .. }) {
            return; // guards get a dedicated RefCell-release cleanup at the borrow site
        }
        if !self.prog.needs_drop(ty) {
            return;
        }
        // Drop flag cell (bool).
        let flag = self.new_cell_slot(&Ty::Bool);
        self.alloc_cell(flag);
        self.const_bool(true);
        self.store_slot(flag);
        self.flag_slots.insert(slot, flag);
        self.drop_tys.insert(slot, ty.clone());
        // Env record: struct { val_ptr: *T, flag_ptr: *bool } on the heap.
        let val_ptr_ty = self.slot_ptr_tyids[slot];
        let flag_ptr_ty = self.slot_ptr_tyids[flag];
        let env_ty = self.cx.make_struct_type(
            &format!("__dropenv{}_{}", val_ptr_ty.0, flag_ptr_ty.0),
            &[val_ptr_ty, flag_ptr_ty],
        );
        let env_ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: env_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let env_slot = self.new_raw_slot(env_ptr_ty);
        self.emit(Inst::HeapAllocAt {
            ptr_ty: env_ptr_ty,
            count_on_stack: false,
            source: dummy_span(),
        });
        self.emit(Inst::StoreLocal(env_slot));
        self.addr_of(slot);
        self.addr_of(flag);
        self.emit(Inst::MakeStruct { ty: env_ty });
        let env_val_tmp = self.new_raw_slot(env_ty);
        self.emit(Inst::StoreLocal(env_val_tmp));
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::LoadLocal(env_val_tmp));
        self.emit(Inst::StorePtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: dummy_span(),
        });
        // Cleanup thunk closure registration.
        let thunk_fn = self.drop_thunk_for(ty);
        let func_ty = self.cx.table.intern(TypeKind::Func {
            params: Vec::new(),
            results: Vec::new(),
            is_closure: true,
        });
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::MakeClosure {
            func_ty,
            function: thunk_fn,
            env_ptr_ty: Some(env_ptr_ty),
        });
        self.emit(Inst::CleanupPush { func_ty });
    }

    /// Registers a RefCell-borrow release cleanup for a guard whose cell handle is
    /// produced by `load_cell` (pushes a RefCell value).
    pub(super) fn register_refcell_release(
        &mut self,
        cell_front: &Ty,
        mutable: bool,
        load_cell: impl Fn(&mut Self),
    ) {
        let cell_ty = self.ty_id(cell_front);
        let env_ty = self
            .cx
            .make_struct_type(&format!("__guardenv{}", cell_ty.0), &[cell_ty]);
        let env_ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: env_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let env_slot = self.new_raw_slot(env_ptr_ty);
        self.emit(Inst::HeapAllocAt {
            ptr_ty: env_ptr_ty,
            count_on_stack: false,
            source: dummy_span(),
        });
        self.emit(Inst::StoreLocal(env_slot));
        load_cell(self);
        self.emit(Inst::MakeStruct { ty: env_ty });
        let env_val_tmp = self.new_raw_slot(env_ty);
        self.emit(Inst::StoreLocal(env_val_tmp));
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::LoadLocal(env_val_tmp));
        self.emit(Inst::StorePtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: dummy_span(),
        });
        // Thunk fn per (cell_ty, mutable).
        let thunk_fn = self.guard_thunk_for(cell_front, cell_ty, env_ptr_ty, mutable);
        let func_ty = self.cx.table.intern(TypeKind::Func {
            params: Vec::new(),
            results: Vec::new(),
            is_closure: true,
        });
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::MakeClosure {
            func_ty,
            function: thunk_fn,
            env_ptr_ty: Some(env_ptr_ty),
        });
        self.emit(Inst::CleanupPush { func_ty });
    }

    fn guard_thunk_for(
        &mut self,
        cell_front: &Ty,
        cell_ty: TypeId,
        env_ptr_ty: TypeId,
        mutable: bool,
    ) -> usize {
        let key: Ty = if mutable {
            Ty::RefCell(Box::new(Ty::Bool))
        } else {
            cell_front.clone()
        };
        let key = if mutable { key } else { cell_front.clone() };
        if !mutable {
            if let Some(&idx) = self.cx.drop_thunks.get(&key) {
                return idx;
            }
        }
        let env_ty = self
            .cx
            .make_struct_type(&format!("__guardenv{}", cell_ty.0), &[cell_ty]);
        let blocks = vec![BlockIrV2 {
            instructions: vec![
                Inst::LoadLocal(0),
                Inst::LoadPtrAt {
                    ptr_ty: env_ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: dummy_span(),
                },
                Inst::ProjectField {
                    ty: env_ty,
                    field_idx: 0,
                },
                Inst::RefCellReleaseAt {
                    cell_ty,
                    mutable,
                    source: dummy_span(),
                },
            ],
            terminator: TerminatorV2::Return { count: 0 },
        }];
        let idx = self.cx.fns.len();
        self.cx.fns.push(FunctionIrV2 {
            name: format!("__guard_release_{}_{}", cell_ty.0, usize::from(mutable)),
            params: vec![env_ptr_ty],
            results: Vec::new(),
            entry: 0,
            blocks,
        });
        if !mutable {
            self.cx.drop_thunks.insert(key, idx);
        }
        idx
    }

    /// Declares a raw slot of an arbitrary TypeId (no memory cell).
    pub(super) fn new_raw_slot(&mut self, ty: TypeId) -> usize {
        let slot = self.next_slot;
        self.next_slot += 1;
        self.slot_front_tys.push(Ty::Infer);
        self.slot_ptr_tyids.push(ty);
        self.emit(Inst::Local(slot, ty));
        slot
    }

    /// Returns (creating if needed) the drop thunk fn for a type:
    /// `fn(env_ptr: *EnvRec)` = `if *flag { drop_glue_T(val_ptr) }`.
    fn drop_thunk_for(&mut self, ty: &Ty) -> usize {
        let key = ty.clone();
        if let Some(&idx) = self.cx.drop_thunks.get(&key) {
            return idx;
        }
        let glue_fn = self.drop_glue_for(ty);
        let t_id = self.ty_id(ty);
        let val_ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: t_id,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let bool_ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: self.cx.table.bool_id(),
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let env_ty = self.cx.make_struct_type(
            &format!("__dropenv{}_{}", val_ptr_ty.0, bool_ptr_ty.0),
            &[val_ptr_ty, bool_ptr_ty],
        );
        let env_ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: env_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let blocks = vec![
            BlockIrV2 {
                instructions: vec![
                    Inst::LoadLocal(0),
                    Inst::LoadPtrAt {
                        ptr_ty: env_ptr_ty,
                        volatile: false,
                        atomic: false,
                        source: dummy_span(),
                    },
                    Inst::ProjectField {
                        ty: env_ty,
                        field_idx: 1,
                    },
                    Inst::LoadPtrAt {
                        ptr_ty: bool_ptr_ty,
                        volatile: false,
                        atomic: false,
                        source: dummy_span(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 1,
                    if_false: 2,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    Inst::LoadLocal(0),
                    Inst::LoadPtrAt {
                        ptr_ty: env_ptr_ty,
                        volatile: false,
                        atomic: false,
                        source: dummy_span(),
                    },
                    Inst::ProjectField {
                        ty: env_ty,
                        field_idx: 0,
                    },
                    Inst::CallDirect { function: glue_fn },
                ],
                terminator: TerminatorV2::Return { count: 0 },
            },
            BlockIrV2 {
                instructions: Vec::new(),
                terminator: TerminatorV2::Return { count: 0 },
            },
        ];
        let idx = self.cx.fns.len();
        self.cx.fns.push(FunctionIrV2 {
            name: format!("__drop_thunk_{}", t_id.0),
            params: vec![env_ptr_ty],
            results: Vec::new(),
            entry: 0,
            blocks,
        });
        self.cx.drop_thunks.insert(key, idx);
        idx
    }
}

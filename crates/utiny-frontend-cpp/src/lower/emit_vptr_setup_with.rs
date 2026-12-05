use super::*;

impl<'u> Lowerer<'u> {
    pub(super) fn emit_vptr_setup_with(
        &mut self,
        fb: &mut FnBuilder,
        cname: &str,
        layout: &ClassLayout,
    ) {
        for (path, iface_ty, view_class) in &layout.vptr_paths {
            // FieldPtr chain from `this` to the vptr field
            let this_slot = fb.lookup("this").map(|(s, _)| s).unwrap_or(0);
            fb.emit(InstructionV2::LoadLocal(this_slot));
            let mut cur_class = cname.to_owned();
            let mut full_path = path.clone();
            full_path.push(0); // vptr field index within the root holder struct
            for (i, fidx) in full_path.iter().enumerate() {
                let cur_ir = self.class_ty(&cur_class);
                let cp = self.table.intern(TypeKind::Pointer {
                    target: cur_ir,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let (next_class, out_ty) = if i + 1 == full_path.len() {
                    (String::new(), *iface_ty)
                } else {
                    let ci = self.unit.classes.get(&cur_class).cloned();
                    let next = ci
                        .as_ref()
                        .and_then(|c| {
                            c.bases
                                .iter()
                                .find(|b| b.field_idx == *fidx)
                                .map(|b| b.base_class.clone())
                                .or_else(|| {
                                    c.fields
                                        .iter()
                                        .find(|f| f.field_idx == *fidx)
                                        .map(|f| f.ty.display())
                                })
                        })
                        .unwrap_or_default();
                    let field_ty = self.field_ty_at(&cur_class, *fidx);
                    (next, field_ty)
                };
                let out_ptr = self.table.intern(TypeKind::Pointer {
                    target: out_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: cp,
                    field_idx: *fidx,
                    out_ptr_ty: out_ptr,
                });
                if !next_class.is_empty() {
                    cur_class = next_class;
                }
            }
            let field_ptr_tmp = fb.alloc_local(self.table.i64_id());
            let _ = field_ptr_tmp;
            // MakeInterface with payload = this
            let itable_idx = self.itable_for(view_class, cname);
            let this_slot = fb.lookup("this").map(|(s, _)| s).unwrap_or(0);
            fb.emit(InstructionV2::LoadLocal(this_slot));
            let concrete = self.ptr_ty(&CppType::Class(cname.to_owned()));
            fb.emit(InstructionV2::MakeInterface {
                iface_ty: *iface_ty,
                concrete_ty: concrete,
                itable_idx: Some(itable_idx),
            });
            // Store into the vptr field: the FieldPtr result is on the stack below the interface
            let iface_ptr_ty = self.table.intern(TypeKind::Pointer {
                target: *iface_ty,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
            // Stack: [field_ptr, iface] -> need [iface, field_ptr] for StorePtr? StorePtr pops value then ptr?
            // StorePtrAt pops value, then pointer: check order — value pushed first, then ptr.
            // We have field_ptr pushed first, then iface. So we need a temp swap.
            let tmp = fb.alloc_local(*iface_ty);
            fb.emit(InstructionV2::Local(tmp, *iface_ty));
            fb.emit(InstructionV2::StoreLocal(tmp));
            // reload: ptr, then LoadLocal(tmp) => stack [ptr, iface]
            // but our field ptr was consumed... redo: store field ptr in temp too
            fb.emit(InstructionV2::LoadLocal(tmp));
            fb.emit(InstructionV2::StorePtrAt {
                ptr_ty: iface_ptr_ty,
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
        }
    }

    pub(super) fn field_ty_at(&mut self, cn: &str, fidx: usize) -> TypeId {
        let Some(ci) = self.unit.classes.get(cn).cloned() else {
            return self.table.unit_id();
        };
        if ci.is_polymorphic && ci.has_own_vptr && fidx == 0 {
            return self.iface_ty_for(cn);
        }
        if let Some(b) = ci.bases.iter().find(|b| b.field_idx == fidx) {
            return self.class_ty(&b.base_class);
        }
        if let Some(f) = ci.fields.iter().find(|f| f.field_idx == fidx) {
            return self.ty(&f.ty);
        }
        self.table.unit_id()
    }

    pub(super) fn itable_for(&mut self, view_class: &str, concrete: &str) -> usize {
        // Reuse existing matching itable if present
        let iface = self.iface_ty_for(view_class);
        let conc = self.class_ty(concrete);
        let conc_ptr = self.table.intern(TypeKind::Pointer {
            target: conc,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        for (i, it) in self.itables.iter().enumerate() {
            if it.interface_ty == iface && it.concrete_ty == conc_ptr {
                return i;
            }
        }
        // Build methods in strictly name-sorted slot order, using the CONCRETE
        // class's implementations of the view's slots (dynamic dispatch).
        let order = self.sorted_slot_order(view_class);
        let view_slots = self
            .unit
            .classes
            .get(view_class)
            .map(|c| c.vtable.clone())
            .unwrap_or_default();
        // The concrete class's impls for the view's slots: its vtable for the
        // view subobject (primary view = own vtable; secondary base = base subobject's).
        let impl_slots: Vec<super::super::types::VTableSlot> = if view_class == concrete {
            view_slots.clone()
        } else {
            match self.unit.classes.get(concrete) {
                Some(cc) => {
                    if view_class
                        == cc
                            .bases
                            .first()
                            .map(|b| b.base_class.clone())
                            .unwrap_or_default()
                        || cc.bases.is_empty()
                    {
                        cc.vtable.clone()
                    } else if let Some(b) = cc.bases.iter().find(|b| b.base_class == view_class) {
                        b.vtable_slots.clone()
                    } else {
                        cc.vtable.clone()
                    }
                }
                None => view_slots.clone(),
            }
        };
        let mut methods = Vec::with_capacity(view_slots.len());
        for slot_i in order {
            let slot = &view_slots[slot_i];
            // Match the concrete impl for this view slot (by name/params/dtor-ness).
            let impl_mangled = impl_slots
                .iter()
                .find(|s| {
                    s.method_name == slot.method_name
                        && s.is_dtor == slot.is_dtor
                        && s.param_types == slot.param_types
                        && s.is_const == slot.is_const
                })
                .and_then(|s| s.impl_mangled.clone())
                .unwrap_or_default();
            let thunk = self.vtable_thunk(view_class, concrete, slot_i, &impl_mangled, slot);
            methods.push(thunk);
        }
        let idx = self.itables.len();
        self.itables.push(ITableDef {
            interface_ty: iface,
            concrete_ty: conc_ptr,
            methods,
        });
        idx
    }
}

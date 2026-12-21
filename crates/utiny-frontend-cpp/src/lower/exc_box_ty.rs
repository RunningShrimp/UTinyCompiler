use super::*;

// ============================================================================
// Exception machinery
// ============================================================================

impl<'u> Lowerer<'u> {
    pub(super) fn exc_box_ty(&mut self) -> TypeId {
        let i64t = self.table.i64_id();
        let ids = self.table.intern(TypeKind::Array { elem: i64t, len: 8 });
        let i8t = self.table.i8_id();
        let obj = self.table.intern(TypeKind::Pointer {
            target: i8t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let (size, align, offsets) = self.layout_fields(&[i64t, ids, obj]);
        self.table.intern(TypeKind::Struct {
            nominal_id: self.nominal(CLASS_PREFIX, "__exception_box"),
            fields: vec![
                StructFieldDef {
                    name: "n_ids".to_owned(),
                    ty: i64t,
                    byte_offset: offsets[0],
                    bitfield: None,
                    embedded: false,
                },
                StructFieldDef {
                    name: "ids".to_owned(),
                    ty: ids,
                    byte_offset: offsets[1],
                    bitfield: None,
                    embedded: false,
                },
                StructFieldDef {
                    name: "obj".to_owned(),
                    ty: obj,
                    byte_offset: offsets[2],
                    bitfield: None,
                    embedded: false,
                },
            ],
            size,
            align,
            has_flex_array: false,
            flex_member: None,
        })
    }

    pub(super) fn class_id_of(&self, name: &str) -> i64 {
        // Deterministic class id: FNV-1a 64-bit over the qualified name.
        let mut h: u64 = 0xcbf29ce484222325;
        for b in name.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        h as i64
    }

    pub(super) fn emit_throw(
        &mut self,
        fb: &mut FnBuilder,
        e: &CheckedExpr,
        bag: &mut DiagnosticBag,
    ) {
        let obj_ty = self.ty(&e.ty);
        let obj_ptr = self.table.intern(TypeKind::Pointer {
            target: obj_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let heap_slot = fb.alloc_local(obj_ptr);
        fb.emit(InstructionV2::Local(heap_slot, obj_ptr));
        if let CheckedExprKind::Construct {
            class_name,
            ctor_mangled,
            args,
            ..
        } = &e.kind
        {
            // Construct the exception object directly on the heap so that its
            // vptr interface payload points to the permanent heap object (not
            // a stack temporary whose frame unwinds).
            fb.emit(InstructionV2::HeapAllocAt {
                ptr_ty: obj_ptr,
                count_on_stack: false,
                source: self.sp(),
            });
            fb.emit(InstructionV2::StoreLocal(heap_slot));
            if let Some(cm) = ctor_mangled {
                fb.emit(InstructionV2::LoadLocal(heap_slot));
                self.lower_call_args(fb, cm, args, bag);
                match self.call_target(cm) {
                    CallTarget::Direct(idx) => fb.emit(InstructionV2::CallDirect { function: idx }),
                    CallTarget::Extern(idx) => {
                        fb.emit(InstructionV2::CallExtern { import_idx: idx })
                    }
                }
            }
            self.emit_vptr_setup_for_var(fb, class_name, heap_slot);
        } else {
            // Non-construct throw: evaluate and copy the value to the heap.
            self.lower_expr(fb, e, bag);
            let tmp = fb.alloc_local(obj_ty);
            fb.emit(InstructionV2::Local(tmp, obj_ty));
            fb.emit(InstructionV2::StoreLocal(tmp));
            fb.emit(InstructionV2::HeapAllocAt {
                ptr_ty: obj_ptr,
                count_on_stack: false,
                source: self.sp(),
            });
            fb.emit(InstructionV2::StoreLocal(heap_slot));
            fb.emit(InstructionV2::LoadLocal(heap_slot));
            fb.emit(InstructionV2::LoadLocal(tmp));
            fb.emit(InstructionV2::StorePtrAt {
                ptr_ty: obj_ptr,
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
        }
        // 3. Build type-id list (class + all ancestors)
        let mut ids: Vec<i64> = Vec::new();
        if let CppType::Class(cn) = e.ty.strip_ref() {
            if let Some(ci) = self.unit.classes.get(cn) {
                for anc in &ci.all_ancestors {
                    ids.push(self.class_id_of(anc));
                }
            }
            if ids.is_empty() {
                ids.push(self.class_id_of(cn));
            }
        }
        ids.push(self.class_id_of(&e.ty.display()));
        ids.truncate(8);
        let n = ids.len() as u64;
        let exc_ty = self.exc_box_ty();
        let exc_ptr = self.table.intern(TypeKind::Pointer {
            target: exc_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::HeapAllocAt {
            ptr_ty: exc_ptr,
            count_on_stack: false,
            source: self.sp(),
        });
        let box_slot = fb.alloc_local(exc_ptr);
        fb.emit(InstructionV2::Local(box_slot, exc_ptr));
        fb.emit(InstructionV2::StoreLocal(box_slot));
        let i64t = self.table.i64_id();
        let i64_ptr = self.table.intern(TypeKind::Pointer {
            target: i64t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        // n_ids field
        fb.emit(InstructionV2::LoadLocal(box_slot));
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: exc_ptr,
            field_idx: 0,
            out_ptr_ty: i64_ptr,
        });
        fb.emit(InstructionV2::ConstInt { ty: i64t, bits: n });
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: i64_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        // ids array
        let ids_arr_ty = self.table.intern(TypeKind::Array { elem: i64t, len: 8 });
        let ids_arr_ptr = self.table.intern(TypeKind::Pointer {
            target: ids_arr_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        for (i, id) in ids.iter().enumerate() {
            fb.emit(InstructionV2::LoadLocal(box_slot));
            fb.emit(InstructionV2::FieldPtr {
                ptr_ty: exc_ptr,
                field_idx: 1,
                out_ptr_ty: ids_arr_ptr,
            });
            fb.emit(InstructionV2::CastAt {
                from: ids_arr_ptr,
                to: i64_ptr,
                mode: CastMode::PtrToPtr,
                source: self.sp(),
            });
            fb.emit(InstructionV2::ConstInt {
                ty: i64t,
                bits: i as u64,
            });
            fb.emit(InstructionV2::PtrAddAt {
                ptr_ty: i64_ptr,
                source: self.sp(),
            });
            fb.emit(InstructionV2::ConstInt {
                ty: i64t,
                bits: *id as u64,
            });
            fb.emit(InstructionV2::StorePtrAt {
                ptr_ty: i64_ptr,
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
        }
        // obj field: cast heap ptr to *i8
        let i8t = self.table.i8_id();
        let any_ptr = self.table.intern(TypeKind::Pointer {
            target: i8t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let any_ptr_ptr = self.table.intern(TypeKind::Pointer {
            target: any_ptr,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::LoadLocal(box_slot));
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: exc_ptr,
            field_idx: 2,
            out_ptr_ty: any_ptr_ptr,
        });
        fb.emit(InstructionV2::LoadLocal(heap_slot));
        fb.emit(InstructionV2::CastAt {
            from: obj_ptr,
            to: any_ptr,
            mode: CastMode::PtrToPtr,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: any_ptr_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        // Throw: load the box by value
        fb.emit(InstructionV2::LoadLocal(box_slot));
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: exc_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::ThrowAt {
            exc_ty,
            source: self.sp(),
        });
    }
}

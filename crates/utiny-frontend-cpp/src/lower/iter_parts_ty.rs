use super::*;

// ============================================================================
// STL helpers (iterators, algorithm helpers, shared_ptr internals, streams)
// ============================================================================

impl<'u> Lowerer<'u> {
    pub(super) fn iter_parts_ty(
        &mut self,
        elem: &CppType,
        _iter_ty: &CppType,
    ) -> (TypeId, Option<(CppType, CppType)>) {
        // If elem is a pair (map iteration), the iterator stores a slice of
        // pairs (built eagerly by MapBegin); deref is a plain SliceGetAt.
        if let CppType::Class(cn) = elem {
            if cn.starts_with("std::pair<") {
                if let Some(StlKind::Pair(k, v)) =
                    self.unit.classes.get(cn).and_then(|c| c.stl_kind.clone())
                {
                    let pair_t = self.class_ty(cn);
                    let ps = self.table.intern(TypeKind::Slice { elem: pair_t });
                    return (ps, Some((k, v)));
                }
            }
        }
        let et = self.ty(elem);
        let s = self.table.intern(TypeKind::Slice { elem: et });
        (s, None)
    }

    pub(super) fn emit_vec_iter_value(
        &mut self,
        fb: &mut FnBuilder,
        elem: &CppType,
        s_slot: usize,
        i_slot: usize,
    ) {
        let et = self.ty(elem);
        let s_ty = self.table.intern(TypeKind::Slice { elem: et });
        let i64t = self.table.i64_id();
        let it_cn = format!("std::vector<{}>::iterator", elem.display());
        let it_ty = self.class_ty(&it_cn);
        let _ = (s_ty, i64t);
        let it_ptr = self.table.intern(TypeKind::Pointer {
            target: it_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::StackAllocAt {
            ptr_ty: it_ptr,
            count_on_stack: false,
            readonly: false,
            source: self.sp(),
        });
        let slot = fb.alloc_local(it_ptr);
        fb.emit(InstructionV2::Local(slot, it_ptr));
        fb.emit(InstructionV2::StoreLocal(slot));
        // field 0 = s
        fb.emit(InstructionV2::LoadLocal(slot));
        let s_ptr = self.table.intern(TypeKind::Pointer {
            target: s_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: it_ptr,
            field_idx: 0,
            out_ptr_ty: s_ptr,
        });
        fb.emit(InstructionV2::LoadLocal(s_slot));
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: s_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        // field 1 = i
        fb.emit(InstructionV2::LoadLocal(slot));
        let i_ptr = self.table.intern(TypeKind::Pointer {
            target: i64t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: it_ptr,
            field_idx: 1,
            out_ptr_ty: i_ptr,
        });
        fb.emit(InstructionV2::LoadLocal(i_slot));
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: i_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::LoadLocal(slot));
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: it_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
    }

    pub(super) fn emit_map_iter_value(
        &mut self,
        fb: &mut FnBuilder,
        k: &CppType,
        v: &CppType,
        keys_slot: usize,
        _vals_slot: usize,
        i_slot: usize,
    ) {
        // Map iterator struct is { s: Slice<Pair>, i } — but we store keys slice in field 0
        // and vals in field 2 conceptually; to keep the iterator uniform (2 fields), we
        // build a slice of pairs eagerly.
        let kt = self.ty(k);
        let vt = self.ty(v);
        let pair_cn = format!("std::pair<{}, {}>", k.display(), v.display());
        let pair_ty = self.class_ty(&pair_cn);
        let pair_slice = self.table.intern(TypeKind::Slice { elem: pair_ty });
        let keys_slice = self.table.intern(TypeKind::Slice { elem: kt });
        let vals_slice = self.table.intern(TypeKind::Slice { elem: vt });
        let i64t = self.table.i64_id();
        // Build pairs slice via a helper function
        let zip = self.map_zip_helper(k, v);
        fb.emit(InstructionV2::LoadLocal(keys_slot));
        let vals_slot = _vals_slot;
        fb.emit(InstructionV2::LoadLocal(vals_slot));
        fb.emit(InstructionV2::CallDirect { function: zip });
        let ps_slot = fb.alloc_local(pair_slice);
        fb.emit(InstructionV2::Local(ps_slot, pair_slice));
        fb.emit(InstructionV2::StoreLocal(ps_slot));
        let _ = (keys_slice, vals_slice, i64t);
        let it_cn = format!("std::map<{}, {}>::iterator", k.display(), v.display());
        let it_ty = self.class_ty(&it_cn);
        let it_ptr = self.table.intern(TypeKind::Pointer {
            target: it_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::StackAllocAt {
            ptr_ty: it_ptr,
            count_on_stack: false,
            readonly: false,
            source: self.sp(),
        });
        let slot = fb.alloc_local(it_ptr);
        fb.emit(InstructionV2::Local(slot, it_ptr));
        fb.emit(InstructionV2::StoreLocal(slot));
        fb.emit(InstructionV2::LoadLocal(slot));
        let s_ptr = self.table.intern(TypeKind::Pointer {
            target: pair_slice,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: it_ptr,
            field_idx: 0,
            out_ptr_ty: s_ptr,
        });
        fb.emit(InstructionV2::LoadLocal(ps_slot));
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: s_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::LoadLocal(slot));
        let i_ptr = self.table.intern(TypeKind::Pointer {
            target: i64t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: it_ptr,
            field_idx: 1,
            out_ptr_ty: i_ptr,
        });
        fb.emit(InstructionV2::LoadLocal(i_slot));
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: i_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::LoadLocal(slot));
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: it_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
    }
}

use super::*;

// ============================================================================
// STL helpers (iterators, algorithm helpers, shared_ptr internals, streams)
// ============================================================================

impl<'u> Lowerer<'u> {
    pub(super) fn emit_iter_struct(
        &mut self,
        fb: &mut FnBuilder,
        _src_ty: &CppType,
        s_slot: usize,
        at_end: bool,
    ) {
        let s_ty = self.table.string_id();
        let i64t = self.table.i64_id();
        let it_ty = self.class_ty("std::string::iterator");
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
        if at_end {
            fb.emit(InstructionV2::LoadLocal(s_slot));
            fb.emit(InstructionV2::StringLen);
        } else {
            fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
        }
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

    pub(super) fn algo_helper(&mut self, name: &str, elem: &CppType) -> usize {
        let fname = format!("__cpp_algo_{}_{}", name, sanitize(&elem.display()));
        if let Some(sig) = self.fn_sigs.get(&fname) {
            if let Some(idx) = sig.local_idx {
                return idx;
            }
        }
        match name {
            "sort" => self.gen_sort_fn(&fname, elem),
            "accumulate" => self.gen_accumulate_fn(&fname, elem),
            "binary_search" => self.gen_binary_search_fn(&fname, elem),
            "reverse" => self.gen_reverse_fn(&fname, elem),
            "lower_bound" | "upper_bound" => self.gen_bound_fn(&fname, elem, name == "upper_bound"),
            "find" => self.gen_find_fn(&fname, elem),
            "count" => self.gen_count_fn(&fname, elem),
            "fill" => self.gen_fill_fn(&fname, elem),
            "copy" => self.gen_copy_fn(&fname, elem),
            _ => self.gen_nop_fn(&fname, elem),
        }
    }

    pub(super) fn iter_pair_tys(&mut self, elem: &CppType) -> (TypeId, TypeId) {
        let it_cn = format!("std::vector<{}>::iterator", elem.display());
        let it_ty = self.class_ty(&it_cn);
        let et = self.ty(elem);
        (it_ty, et)
    }
}

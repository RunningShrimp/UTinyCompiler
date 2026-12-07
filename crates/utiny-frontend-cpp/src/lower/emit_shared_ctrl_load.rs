use super::*;

// ============================================================================
// STL helpers (iterators, algorithm helpers, shared_ptr internals, streams)
// ============================================================================

impl<'u> Lowerer<'u> {
    pub(super) fn emit_shared_ctrl_load(
        &mut self,
        fb: &mut FnBuilder,
        inner: &CppType,
        s_slot: usize,
    ) -> usize {
        // Given a local holding the shared_ptr VALUE, extract the ctrl pointer.
        let sp_cn = format!("std::shared_ptr<{}>", inner.display());
        let sp_ty = self.class_ty(&sp_cn);
        let sp_ptr = self.table.intern(TypeKind::Pointer {
            target: sp_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let ctrl_ptr = self.shared_ctrl_ptr_ty();
        let ctrl_pptr = self.table.intern(TypeKind::Pointer {
            target: ctrl_ptr,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let cell = fb.alloc_local(sp_ptr);
        fb.emit(InstructionV2::Local(cell, sp_ptr));
        fb.emit(InstructionV2::StackAllocAt {
            ptr_ty: sp_ptr,
            count_on_stack: false,
            readonly: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(cell));
        fb.emit(InstructionV2::LoadLocal(cell));
        fb.emit(InstructionV2::LoadLocal(s_slot));
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: sp_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::LoadLocal(cell));
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: sp_ptr,
            field_idx: 1,
            out_ptr_ty: ctrl_pptr,
        });
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: ctrl_pptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        let c_slot = fb.alloc_local(ctrl_ptr);
        fb.emit(InstructionV2::Local(c_slot, ctrl_ptr));
        fb.emit(InstructionV2::StoreLocal(c_slot));
        c_slot
    }

    pub(super) fn emit_shared_strong_adj(
        &mut self,
        fb: &mut FnBuilder,
        inner: &CppType,
        s_slot: usize,
        delta: i64,
    ) {
        let ctrl_ptr = self.shared_ctrl_ptr_ty();
        let c_slot = self.emit_shared_ctrl_load(fb, inner, s_slot);
        let i64t = self.table.i64_id();
        let strong_ptr = self.table.intern(TypeKind::Pointer {
            target: i64t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let has_bb = fb.new_block();
        let done_bb = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(c_slot));
        fb.emit(InstructionV2::ConstNull(ctrl_ptr));
        fb.emit(InstructionV2::CompareAt {
            ty: ctrl_ptr,
            op: CompareOpV2::Ne,
            source: self.sp(),
        });
        fb.seal(TerminatorV2::Branch {
            if_true: has_bb,
            if_false: done_bb,
        });
        fb.goto(has_bb);
        fb.emit(InstructionV2::LoadLocal(c_slot));
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: ctrl_ptr,
            field_idx: 0,
            out_ptr_ty: strong_ptr,
        });
        let sf_slot = fb.alloc_local(strong_ptr);
        fb.emit(InstructionV2::Local(sf_slot, strong_ptr));
        fb.emit(InstructionV2::StoreLocal(sf_slot));
        fb.emit(InstructionV2::LoadLocal(sf_slot));
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: strong_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::ConstInt {
            ty: i64t,
            bits: delta as u64,
        });
        fb.emit(InstructionV2::IntOpAt {
            ty: i64t,
            op: IntOp::Add,
            overflow: OverflowMode::Wrapping,
            source: self.sp(),
        });
        let tmp = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(tmp, i64t));
        fb.emit(InstructionV2::StoreLocal(tmp));
        fb.emit(InstructionV2::LoadLocal(sf_slot));
        fb.emit(InstructionV2::LoadLocal(tmp));
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: strong_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        fb.seal(TerminatorV2::Jump { target: done_bb });
        fb.goto(done_bb);
    }

    pub(super) fn shared_deleter(&mut self, inner: &CppType, dtor: Option<String>) -> usize {
        let name = format!("__cpp_delete_{}", sanitize(&inner.display()));
        if let Some(sig) = self.fn_sigs.get(&name) {
            if let Some(idx) = sig.local_idx {
                return idx;
            }
        }
        let it = self.ty(inner);
        let i8t = self.table.i8_id();
        let any_ptr = self.table.intern(TypeKind::Pointer {
            target: i8t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let pt = self.table.intern(TypeKind::Pointer {
            target: it,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let params = vec![any_ptr];
        let idx = self.functions.len();
        let mut fb = FnBuilder::new(params.clone(), 0);
        // cast obj to *T
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::CastAt {
            from: any_ptr,
            to: pt,
            mode: CastMode::PtrToPtr,
            source: self.sp(),
        });
        let p_slot = fb.alloc_local(pt);
        fb.emit(InstructionV2::Local(p_slot, pt));
        fb.emit(InstructionV2::StoreLocal(p_slot));
        // run dtor if any
        if let Some(dm) = dtor {
            fb.emit(InstructionV2::LoadLocal(p_slot));
            match self.call_target(&dm) {
                CallTarget::Direct(f) => fb.emit(InstructionV2::CallDirect { function: f }),
                CallTarget::Extern(f) => fb.emit(InstructionV2::CallExtern { import_idx: f }),
            }
        }
        // free
        fb.emit(InstructionV2::LoadLocal(p_slot));
        fb.emit(InstructionV2::HeapFreeAt {
            ptr_ty: pt,
            source: self.sp(),
        });
        fb.seal(TerminatorV2::Return { count: 0 });
        self.functions.push(FunctionIrV2 {
            name: name.clone(),
            params: params.clone(),
            results: vec![],
            entry: 0,
            blocks: fb.blocks,
        });
        self.fn_sigs.insert(
            name.clone(),
            FnSig {
                params,
                results: vec![],
                local_idx: Some(idx),
            },
        );
        self.exports.push(ExportFunc {
            symbol: name,
            local_fn_idx: idx,
            params: vec![any_ptr],
            results: vec![],
            is_public: false,
            is_hidden: false,
            source: None,
        });
        idx
    }

    pub(super) fn find_ctor_mangled(&mut self, cn: &str, argc: usize) -> Option<String> {
        self.unit.classes.get(cn).and_then(|ci| {
            ci.methods
                .iter()
                .find(|m| m.is_ctor && m.min_args <= argc && argc <= m.params.len())
                .map(|m| m.mangled.clone())
        })
    }
}

use super::*;

// ============================================================================
// STL helpers (iterators, algorithm helpers, shared_ptr internals, streams)
// ============================================================================

impl<'u> Lowerer<'u> {
    pub(super) fn map_zip_helper(&mut self, k: &CppType, v: &CppType) -> usize {
        let name = format!(
            "__cpp_zip_{}_{}",
            sanitize(&k.display()),
            sanitize(&v.display())
        );
        if let Some(sig) = self.fn_sigs.get(&name) {
            if let Some(idx) = sig.local_idx {
                return idx;
            }
        }
        let kt = self.ty(k);
        let vt = self.ty(v);
        let keys_slice = self.table.intern(TypeKind::Slice { elem: kt });
        let vals_slice = self.table.intern(TypeKind::Slice { elem: vt });
        let pair_cn = format!("std::pair<{}, {}>", k.display(), v.display());
        let pair_ty = self.class_ty(&pair_cn);
        let pair_slice = self.table.intern(TypeKind::Slice { elem: pair_ty });
        let params = vec![keys_slice, vals_slice];
        let results = vec![pair_slice];
        let idx = self.functions.len();
        let mut fb = FnBuilder::new(params.clone(), 1);
        // out = []; n = len(keys); for i in 0..n: out.push({keys[i], vals[i]})
        let out_slot = fb.alloc_local(pair_slice);
        fb.emit(InstructionV2::Local(out_slot, pair_slice));
        let i64t = self.table.i64_id();
        fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
        fb.emit(InstructionV2::SliceMakeAt {
            slice_ty: pair_slice,
            has_cap: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(out_slot));
        let n_slot = fb.alloc_local(self.table.i64_id());
        let i64t = self.table.i64_id();
        fb.emit(InstructionV2::Local(n_slot, i64t));
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::SliceLen(keys_slice));
        fb.emit(InstructionV2::StoreLocal(n_slot));
        let i_slot = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(i_slot, i64t));
        fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
        fb.emit(InstructionV2::StoreLocal(i_slot));
        let cond_bb = fb.new_block();
        let body_bb = fb.new_block();
        let after_bb = fb.new_block();
        fb.seal(TerminatorV2::Jump { target: cond_bb });
        fb.goto(cond_bb);
        fb.emit(InstructionV2::LoadLocal(i_slot));
        fb.emit(InstructionV2::LoadLocal(n_slot));
        fb.emit(InstructionV2::CompareAt {
            ty: i64t,
            op: CompareOpV2::Lt,
            source: self.sp(),
        });
        fb.seal(TerminatorV2::Branch {
            if_true: body_bb,
            if_false: after_bb,
        });
        fb.goto(body_bb);
        // build pair
        let pair_ptr = self.table.intern(TypeKind::Pointer {
            target: pair_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::StackAllocAt {
            ptr_ty: pair_ptr,
            count_on_stack: false,
            readonly: false,
            source: self.sp(),
        });
        let p_slot = fb.alloc_local(pair_ptr);
        fb.emit(InstructionV2::Local(p_slot, pair_ptr));
        fb.emit(InstructionV2::StoreLocal(p_slot));
        // first = keys[i]
        fb.emit(InstructionV2::LoadLocal(p_slot));
        let k_ptr = self.table.intern(TypeKind::Pointer {
            target: kt,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: pair_ptr,
            field_idx: 0,
            out_ptr_ty: k_ptr,
        });
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(i_slot));
        fb.emit(InstructionV2::SliceGetAt {
            slice_ty: keys_slice,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: k_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        // second = vals[i]
        fb.emit(InstructionV2::LoadLocal(p_slot));
        let v_ptr = self.table.intern(TypeKind::Pointer {
            target: vt,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: pair_ptr,
            field_idx: 1,
            out_ptr_ty: v_ptr,
        });
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::LoadLocal(i_slot));
        fb.emit(InstructionV2::SliceGetAt {
            slice_ty: vals_slice,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: v_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        // out.push(pair)
        fb.emit(InstructionV2::LoadLocal(out_slot));
        fb.emit(InstructionV2::LoadLocal(p_slot));
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: pair_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::SliceAppendAt {
            slice_ty: pair_slice,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(out_slot));
        // i++
        fb.emit(InstructionV2::LoadLocal(i_slot));
        fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
        fb.emit(InstructionV2::IntOpAt {
            ty: i64t,
            op: IntOp::Add,
            overflow: OverflowMode::Wrapping,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(i_slot));
        fb.seal(TerminatorV2::Jump { target: cond_bb });
        fb.goto(after_bb);
        fb.emit(InstructionV2::LoadLocal(out_slot));
        fb.seal(TerminatorV2::Return { count: 1 });
        self.functions.push(FunctionIrV2 {
            name: name.clone(),
            params: params.clone(),
            results: results.clone(),
            entry: 0,
            blocks: fb.blocks,
        });
        self.fn_sigs.insert(
            name.clone(),
            FnSig {
                params,
                results,
                local_idx: Some(idx),
            },
        );
        self.exports.push(ExportFunc {
            symbol: name.clone(),
            local_fn_idx: idx,
            params: self.functions[idx].params.clone(),
            results: self.functions[idx].results.clone(),
            is_public: false,
            is_hidden: false,
            source: None,
        });
        idx
    }

    pub(super) fn lower_iter_adj(
        &mut self,
        fb: &mut FnBuilder,
        arg: &CheckedExpr,
        elem: &CppType,
        delta: i64,
        bag: &mut DiagnosticBag,
    ) {
        // iter.i += delta (in place), result = the iterator
        self.lower_addr_of(fb, arg, bag);
        let it_ty = self.ty(&arg.ty.strip_ref().clone());
        let it_ptr = self.table.intern(TypeKind::Pointer {
            target: it_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let p_slot = fb.alloc_local(it_ptr);
        fb.emit(InstructionV2::Local(p_slot, it_ptr));
        fb.emit(InstructionV2::StoreLocal(p_slot));
        let i64t = self.table.i64_id();
        let i_ptr = self.table.intern(TypeKind::Pointer {
            target: i64t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::LoadLocal(p_slot));
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: it_ptr,
            field_idx: 1,
            out_ptr_ty: i_ptr,
        });
        let fp_slot = fb.alloc_local(i_ptr);
        fb.emit(InstructionV2::Local(fp_slot, i_ptr));
        fb.emit(InstructionV2::StoreLocal(fp_slot));
        fb.emit(InstructionV2::LoadLocal(fp_slot));
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: i_ptr,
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
        fb.emit(InstructionV2::LoadLocal(fp_slot));
        fb.emit(InstructionV2::LoadLocal(tmp));
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: i_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        let _ = elem;
        // result: the iterator value
        fb.emit(InstructionV2::LoadLocal(p_slot));
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: it_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        let _ = bag;
    }
}

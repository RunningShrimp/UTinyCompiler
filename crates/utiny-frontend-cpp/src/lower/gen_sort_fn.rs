use super::*;

// ============================================================================
// STL helpers (iterators, algorithm helpers, shared_ptr internals, streams)
// ============================================================================

impl<'u> Lowerer<'u> {
    pub(super) fn gen_sort_fn(&mut self, fname: &str, elem: &CppType) -> usize {
        let (it_ty, et) = self.iter_pair_tys(elem);
        let params = vec![it_ty, it_ty];
        let results = vec![];
        let idx = self.functions.len();
        let mut fb = FnBuilder::new(params.clone(), 0);
        // Insertion sort on the shared backing slice: for i in (lo+1)..hi: insert a[i] into place
        // We only support integer-family elements for comparisons here.
        let s_ty = self.table.intern(TypeKind::Slice { elem: et });
        let i64t = self.table.i64_id();
        // extract s, lo, hi from the two iterators
        // s = it1.s ; lo = it1.i ; hi = it2.i
        let s_slot = fb.alloc_local(s_ty);
        fb.emit(InstructionV2::Local(s_slot, s_ty));
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::ProjectField {
            ty: it_ty,
            field_idx: 0,
        });
        fb.emit(InstructionV2::StoreLocal(s_slot));
        let lo_slot = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(lo_slot, i64t));
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::ProjectField {
            ty: it_ty,
            field_idx: 1,
        });
        fb.emit(InstructionV2::StoreLocal(lo_slot));
        let hi_slot = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(hi_slot, i64t));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::ProjectField {
            ty: it_ty,
            field_idx: 1,
        });
        fb.emit(InstructionV2::StoreLocal(hi_slot));
        // i = lo + 1
        let i_slot = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(i_slot, i64t));
        fb.emit(InstructionV2::LoadLocal(lo_slot));
        fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
        fb.emit(InstructionV2::IntOpAt {
            ty: i64t,
            op: IntOp::Add,
            overflow: OverflowMode::Wrapping,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(i_slot));
        let outer_cond = fb.new_block();
        let outer_body = fb.new_block();
        let after = fb.new_block();
        fb.seal(TerminatorV2::Jump { target: outer_cond });
        fb.goto(outer_cond);
        fb.emit(InstructionV2::LoadLocal(i_slot));
        fb.emit(InstructionV2::LoadLocal(hi_slot));
        fb.emit(InstructionV2::CompareAt {
            ty: i64t,
            op: CompareOpV2::Lt,
            source: self.sp(),
        });
        fb.seal(TerminatorV2::Branch {
            if_true: outer_body,
            if_false: after,
        });
        fb.goto(outer_body);
        // key = s[i]; j = i
        let key_slot = fb.alloc_local(et);
        fb.emit(InstructionV2::Local(key_slot, et));
        fb.emit(InstructionV2::LoadLocal(s_slot));
        fb.emit(InstructionV2::LoadLocal(i_slot));
        fb.emit(InstructionV2::SliceGetAt {
            slice_ty: s_ty,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(key_slot));
        let j_slot = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(j_slot, i64t));
        fb.emit(InstructionV2::LoadLocal(i_slot));
        fb.emit(InstructionV2::StoreLocal(j_slot));
        // while (j > lo && s[j-1] > key) { s[j] = s[j-1]; j-- }
        let inner_cond = fb.new_block();
        let inner_body = fb.new_block();
        let inner_after = fb.new_block();
        fb.seal(TerminatorV2::Jump { target: inner_cond });
        fb.goto(inner_cond);
        fb.emit(InstructionV2::LoadLocal(j_slot));
        fb.emit(InstructionV2::LoadLocal(lo_slot));
        fb.emit(InstructionV2::CompareAt {
            ty: i64t,
            op: CompareOpV2::Gt,
            source: self.sp(),
        });
        let check2 = fb.new_block();
        fb.seal(TerminatorV2::Branch {
            if_true: check2,
            if_false: inner_after,
        });
        fb.goto(check2);
        fb.emit(InstructionV2::LoadLocal(s_slot));
        fb.emit(InstructionV2::LoadLocal(j_slot));
        fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
        fb.emit(InstructionV2::IntOpAt {
            ty: i64t,
            op: IntOp::Sub,
            overflow: OverflowMode::Wrapping,
            source: self.sp(),
        });
        fb.emit(InstructionV2::SliceGetAt {
            slice_ty: s_ty,
            source: self.sp(),
        });
        fb.emit(InstructionV2::LoadLocal(key_slot));
        fb.emit(InstructionV2::CompareAt {
            ty: et,
            op: CompareOpV2::Gt,
            source: self.sp(),
        });
        fb.seal(TerminatorV2::Branch {
            if_true: inner_body,
            if_false: inner_after,
        });
        fb.goto(inner_body);
        // s[j] = s[j-1]
        fb.emit(InstructionV2::LoadLocal(s_slot));
        fb.emit(InstructionV2::LoadLocal(j_slot));
        fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
        fb.emit(InstructionV2::IntOpAt {
            ty: i64t,
            op: IntOp::Sub,
            overflow: OverflowMode::Wrapping,
            source: self.sp(),
        });
        fb.emit(InstructionV2::SliceGetAt {
            slice_ty: s_ty,
            source: self.sp(),
        });
        // Stack: [val]; set at j
        let val_slot = fb.alloc_local(et);
        fb.emit(InstructionV2::Local(val_slot, et));
        fb.emit(InstructionV2::StoreLocal(val_slot));
        fb.emit(InstructionV2::LoadLocal(s_slot));
        fb.emit(InstructionV2::LoadLocal(j_slot));
        fb.emit(InstructionV2::LoadLocal(val_slot));
        fb.emit(InstructionV2::SliceSetAt {
            slice_ty: s_ty,
            source: self.sp(),
        });
        // j--
        fb.emit(InstructionV2::LoadLocal(j_slot));
        fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
        fb.emit(InstructionV2::IntOpAt {
            ty: i64t,
            op: IntOp::Sub,
            overflow: OverflowMode::Wrapping,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(j_slot));
        fb.seal(TerminatorV2::Jump { target: inner_cond });
        fb.goto(inner_after);
        // s[j] = key
        fb.emit(InstructionV2::LoadLocal(s_slot));
        fb.emit(InstructionV2::LoadLocal(j_slot));
        fb.emit(InstructionV2::LoadLocal(key_slot));
        fb.emit(InstructionV2::SliceSetAt {
            slice_ty: s_ty,
            source: self.sp(),
        });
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
        fb.seal(TerminatorV2::Jump { target: outer_cond });
        fb.goto(after);
        fb.seal(TerminatorV2::Return { count: 0 });
        self.finish_helper(fname, idx, params, results, fb)
    }

    pub(super) fn gen_accumulate_fn(&mut self, fname: &str, elem: &CppType) -> usize {
        let (it_ty, et) = self.iter_pair_tys(elem);
        let params = vec![it_ty, it_ty, et];
        let results = vec![et];
        let idx = self.functions.len();
        let mut fb = FnBuilder::new(params.clone(), 1);
        let s_ty = self.table.intern(TypeKind::Slice { elem: et });
        let i64t = self.table.i64_id();
        let s_slot = fb.alloc_local(s_ty);
        fb.emit(InstructionV2::Local(s_slot, s_ty));
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::ProjectField {
            ty: it_ty,
            field_idx: 0,
        });
        fb.emit(InstructionV2::StoreLocal(s_slot));
        let i_slot = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(i_slot, i64t));
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::ProjectField {
            ty: it_ty,
            field_idx: 1,
        });
        fb.emit(InstructionV2::StoreLocal(i_slot));
        let hi_slot = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(hi_slot, i64t));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::ProjectField {
            ty: it_ty,
            field_idx: 1,
        });
        fb.emit(InstructionV2::StoreLocal(hi_slot));
        let acc_slot = fb.alloc_local(et);
        fb.emit(InstructionV2::Local(acc_slot, et));
        fb.emit(InstructionV2::LoadLocal(2));
        fb.emit(InstructionV2::StoreLocal(acc_slot));
        let cond = fb.new_block();
        let body = fb.new_block();
        let after = fb.new_block();
        fb.seal(TerminatorV2::Jump { target: cond });
        fb.goto(cond);
        fb.emit(InstructionV2::LoadLocal(i_slot));
        fb.emit(InstructionV2::LoadLocal(hi_slot));
        fb.emit(InstructionV2::CompareAt {
            ty: i64t,
            op: CompareOpV2::Lt,
            source: self.sp(),
        });
        fb.seal(TerminatorV2::Branch {
            if_true: body,
            if_false: after,
        });
        fb.goto(body);
        fb.emit(InstructionV2::LoadLocal(acc_slot));
        fb.emit(InstructionV2::LoadLocal(s_slot));
        fb.emit(InstructionV2::LoadLocal(i_slot));
        fb.emit(InstructionV2::SliceGetAt {
            slice_ty: s_ty,
            source: self.sp(),
        });
        fb.emit(InstructionV2::IntOpAt {
            ty: et,
            op: IntOp::Add,
            overflow: OverflowMode::Wrapping,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(acc_slot));
        fb.emit(InstructionV2::LoadLocal(i_slot));
        fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
        fb.emit(InstructionV2::IntOpAt {
            ty: i64t,
            op: IntOp::Add,
            overflow: OverflowMode::Wrapping,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(i_slot));
        fb.seal(TerminatorV2::Jump { target: cond });
        fb.goto(after);
        fb.emit(InstructionV2::LoadLocal(acc_slot));
        fb.seal(TerminatorV2::Return { count: 1 });
        self.finish_helper(fname, idx, params, results, fb)
    }
}

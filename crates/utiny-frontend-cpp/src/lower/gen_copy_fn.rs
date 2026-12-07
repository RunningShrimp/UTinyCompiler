use super::*;

// ============================================================================
// STL helpers (iterators, algorithm helpers, shared_ptr internals, streams)
// ============================================================================

impl<'u> Lowerer<'u> {
    /// `std::copy(src_begin, src_end, dst_begin)`: element-wise copy from the source
    /// range into the destination range (`dst[dst_i + k] = src[src_lo + k]`).
    pub(super) fn gen_copy_fn(&mut self, fname: &str, elem: &CppType) -> usize {
        let (it_ty, et) = self.iter_pair_tys(elem);
        let params = vec![it_ty, it_ty, it_ty];
        let idx = self.functions.len();
        let mut fb = FnBuilder::new(params.clone(), 0);
        let s_ty = self.table.intern(TypeKind::Slice { elem: et });
        let i64t = self.table.i64_id();
        // src_s = param0.s, src_i = param0.i, src_hi = param1.i
        let src_s = fb.alloc_local(s_ty);
        fb.emit(InstructionV2::Local(src_s, s_ty));
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::ProjectField {
            ty: it_ty,
            field_idx: 0,
        });
        fb.emit(InstructionV2::StoreLocal(src_s));
        let src_i = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(src_i, i64t));
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::ProjectField {
            ty: it_ty,
            field_idx: 1,
        });
        fb.emit(InstructionV2::StoreLocal(src_i));
        let src_hi = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(src_hi, i64t));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::ProjectField {
            ty: it_ty,
            field_idx: 1,
        });
        fb.emit(InstructionV2::StoreLocal(src_hi));
        // dst_s = param2.s, dst_i = param2.i
        let dst_s = fb.alloc_local(s_ty);
        fb.emit(InstructionV2::Local(dst_s, s_ty));
        fb.emit(InstructionV2::LoadLocal(2));
        fb.emit(InstructionV2::ProjectField {
            ty: it_ty,
            field_idx: 0,
        });
        fb.emit(InstructionV2::StoreLocal(dst_s));
        let dst_i = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(dst_i, i64t));
        fb.emit(InstructionV2::LoadLocal(2));
        fb.emit(InstructionV2::ProjectField {
            ty: it_ty,
            field_idx: 1,
        });
        fb.emit(InstructionV2::StoreLocal(dst_i));
        // while (src_i < src_hi) { dst_s[dst_i] = src_s[src_i]; src_i++; dst_i++; }
        let cond = fb.new_block();
        let body = fb.new_block();
        let after = fb.new_block();
        fb.seal(TerminatorV2::Jump { target: cond });
        fb.goto(cond);
        fb.emit(InstructionV2::LoadLocal(src_i));
        fb.emit(InstructionV2::LoadLocal(src_hi));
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
        fb.emit(InstructionV2::LoadLocal(dst_s));
        fb.emit(InstructionV2::LoadLocal(dst_i));
        fb.emit(InstructionV2::LoadLocal(src_s));
        fb.emit(InstructionV2::LoadLocal(src_i));
        fb.emit(InstructionV2::SliceGetAt {
            slice_ty: s_ty,
            source: self.sp(),
        });
        fb.emit(InstructionV2::SliceSetAt {
            slice_ty: s_ty,
            source: self.sp(),
        });
        for slot in [src_i, dst_i] {
            fb.emit(InstructionV2::LoadLocal(slot));
            fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
            fb.emit(InstructionV2::IntOpAt {
                ty: i64t,
                op: IntOp::Add,
                overflow: OverflowMode::Wrapping,
                source: self.sp(),
            });
            fb.emit(InstructionV2::StoreLocal(slot));
        }
        fb.seal(TerminatorV2::Jump { target: cond });
        fb.goto(after);
        fb.seal(TerminatorV2::Return { count: 0 });
        self.finish_helper(fname, idx, params, vec![], fb)
    }

    pub(super) fn gen_nop_fn(&mut self, fname: &str, elem: &CppType) -> usize {
        let (it_ty, _) = self.iter_pair_tys(elem);
        let params = vec![it_ty, it_ty];
        let idx = self.functions.len();
        let mut fb = FnBuilder::new(params.clone(), 0);
        fb.seal(TerminatorV2::Return { count: 0 });
        self.finish_helper(fname, idx, params, vec![], fb)
    }

    pub(super) fn finish_helper(
        &mut self,
        fname: &str,
        idx: usize,
        params: Vec<TypeId>,
        results: Vec<TypeId>,
        fb: FnBuilder,
    ) -> usize {
        self.functions.push(FunctionIrV2 {
            name: fname.to_owned(),
            params: params.clone(),
            results: results.clone(),
            entry: 0,
            blocks: fb.blocks,
        });
        self.fn_sigs.insert(
            fname.to_owned(),
            FnSig {
                params: params.clone(),
                results: results.clone(),
                local_idx: Some(idx),
            },
        );
        self.exports.push(ExportFunc {
            symbol: fname.to_owned(),
            local_fn_idx: idx,
            params,
            results,
            is_public: false,
            is_hidden: false,
            source: None,
        });
        idx
    }

    pub(super) fn pointee_is_polymorphic(&mut self, var_ty: &CppType) -> bool {
        let CppType::Class(cn) = var_ty else {
            return false;
        };
        let Some(StlKind::UniquePtr(CppType::Class(ecn))) =
            self.unit.classes.get(cn).and_then(|c| c.stl_kind.clone())
        else {
            return false;
        };
        self.unit
            .classes
            .get(&ecn)
            .is_some_and(|c| c.is_polymorphic)
    }

    /// Emits a virtual destructor dispatch through the object's vptr.
    pub(super) fn emit_virtual_dtor(
        &mut self,
        fb: &mut FnBuilder,
        p_slot: usize,
        var_ty: &CppType,
        _dm: &str,
    ) {
        let CppType::Class(cn) = var_ty else { return };
        let Some(StlKind::UniquePtr(CppType::Class(ecn))) =
            self.unit.classes.get(cn).and_then(|c| c.stl_kind.clone())
        else {
            return;
        };
        // Load the vptr from the pointee object and call the dtor slot.
        let eir = self.ty(&CppType::Class(ecn.clone()));
        let ep = self.table.intern(TypeKind::Pointer {
            target: eir,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        // Find the dtor slot in the pointee's vtable
        let Some(ci) = self.unit.classes.get(&ecn).cloned() else {
            return;
        };
        let Some(slot) = ci.vtable.iter().find(|s| s.is_dtor).map(|s| s.slot_idx) else {
            return;
        };
        let iface = self.iface_ty_for(&ecn);
        let vpath = self.primary_vptr_path(&ecn);
        fb.emit(InstructionV2::LoadLocal(p_slot));
        let mut cur = ecn.clone();
        for fidx in &vpath {
            let cur_ir = self.ty(&CppType::Class(cur.clone()));
            let cp = self.table.intern(TypeKind::Pointer {
                target: cur_ir,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
            let next = self
                .unit
                .classes
                .get(&cur)
                .and_then(|c| c.bases.iter().find(|b| b.field_idx == *fidx))
                .map(|b| b.base_class.clone())
                .unwrap_or_default();
            let next_ir = self.ty(&CppType::Class(next.clone()));
            let out = self.table.intern(TypeKind::Pointer {
                target: next_ir,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
            fb.emit(InstructionV2::FieldPtr {
                ptr_ty: cp,
                field_idx: *fidx,
                out_ptr_ty: out,
            });
            cur = next;
        }
        let cur_ir = self.ty(&CppType::Class(cur.clone()));
        let cp = self.table.intern(TypeKind::Pointer {
            target: cur_ir,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let iface_ptr = self.table.intern(TypeKind::Pointer {
            target: iface,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: cp,
            field_idx: 0,
            out_ptr_ty: iface_ptr,
        });
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: iface_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        let _ = ep;
        // Remap slot to name-sorted position
        let order = self.sorted_slot_order(&ecn);
        let method_idx = order.iter().position(|&s| s == slot).unwrap_or(slot);
        fb.emit(InstructionV2::CallInterfaceAt {
            iface_ty: iface,
            method_idx,
            source: self.sp(),
        });
    }

    /// Returns the pointee dtor for `std::unique_ptr<T>`'s element if nontrivial.
    pub(super) fn s_dtor_for(&mut self, var_ty: &CppType) -> Option<String> {
        let CppType::Class(cn) = var_ty else {
            return None;
        };
        let kind = self.unit.classes.get(cn).and_then(|c| c.stl_kind.clone())?;
        let StlKind::UniquePtr(elem) = kind else {
            return None;
        };
        // Find a dtor for the element type
        let CppType::Class(ecn) = elem else {
            return None;
        };
        let dm = self
            .unit
            .classes
            .get(&ecn)
            .and_then(|c| c.dtor_mangled.clone());
        // For polymorphic classes, unique_ptr delete dispatches the virtual dtor.
        // Our unique_ptr holds the most-derived pointer, so a direct dtor call is correct.
        dm
    }

    pub(super) fn shared_ctrl_ptr_ty(&mut self) -> TypeId {
        let ctrl = self.shared_ctrl_ty();
        self.table.intern(TypeKind::Pointer {
            target: ctrl,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        })
    }
}

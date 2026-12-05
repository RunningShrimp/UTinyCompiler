use super::*;

// ============================================================================
// Exception machinery
// ============================================================================

impl<'u> Lowerer<'u> {
    pub(super) fn emit_exc_obj(&mut self, fb: &mut FnBuilder, exc_slot: usize, cty: &CppType) {
        let exc_ty = self.exc_box_ty();
        let exc_ptr = self.table.intern(TypeKind::Pointer {
            target: exc_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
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
        // &exc (the local holds the struct by value; take address via a cell)
        // exc_slot holds the struct VALUE in a local slot; to access fields we need a pointer.
        let exc_cell = fb.alloc_local(exc_ptr);
        fb.emit(InstructionV2::Local(exc_cell, exc_ptr));
        fb.emit(InstructionV2::StackAllocAt {
            ptr_ty: exc_ptr,
            count_on_stack: false,
            readonly: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(exc_cell));
        fb.emit(InstructionV2::LoadLocal(exc_cell));
        fb.emit(InstructionV2::LoadLocal(exc_slot));
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: exc_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        // obj field
        fb.emit(InstructionV2::LoadLocal(exc_cell));
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: exc_ptr,
            field_idx: 2,
            out_ptr_ty: any_ptr_ptr,
        });
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: any_ptr_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        let target_ptr = self.ptr_ty(cty);
        fb.emit(InstructionV2::CastAt {
            from: any_ptr,
            to: target_ptr,
            mode: CastMode::PtrToPtr,
            source: self.sp(),
        });
    }

    pub(super) fn emit_catch_match(
        &mut self,
        fb: &mut FnBuilder,
        exc_slot: usize,
        catch: &super::super::types::CheckedCatch,
        _idx: usize,
    ) -> bool {
        // catch (...): unconditional match
        let Some(cty) = &catch.catch_ty else {
            let bt = self.table.bool_id();
            let _ = bt;
            fb.emit(InstructionV2::ConstBool(true));
            return true;
        };
        // Compute the set of acceptable class ids: catch class + all derived classes in this TU
        let mut accepted: Vec<i64> = Vec::new();
        if let CppType::Class(cc) = cty.strip_ref() {
            for (name, ci) in &self.unit.classes {
                if ci.all_ancestors.contains(cc) {
                    accepted.push(self.class_id_of(name));
                }
            }
            accepted.push(self.class_id_of(cc));
        } else {
            accepted.push(self.class_id_of(&cty.display()));
        }
        accepted.sort();
        accepted.dedup();
        // For small accept sets, unroll: acc = (ids[0..n] contains id1 || id2 ...)
        // We test each accepted id against the box's id list via a helper loop:
        // match = false; for j in 0..n: if ids[j] == acc_id { match = true }
        // Emit as: OR over accepted ids of a per-id scan.
        let exc_ty = self.exc_box_ty();
        let exc_ptr = self.table.intern(TypeKind::Pointer {
            target: exc_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let i64t = self.table.i64_id();
        let i64_ptr = self.table.intern(TypeKind::Pointer {
            target: i64t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        // Address of the box
        let exc_cell = fb.alloc_local(exc_ptr);
        fb.emit(InstructionV2::Local(exc_cell, exc_ptr));
        fb.emit(InstructionV2::StackAllocAt {
            ptr_ty: exc_ptr,
            count_on_stack: false,
            readonly: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(exc_cell));
        fb.emit(InstructionV2::LoadLocal(exc_cell));
        fb.emit(InstructionV2::LoadLocal(exc_slot));
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: exc_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        // n_ids
        fb.emit(InstructionV2::LoadLocal(exc_cell));
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: exc_ptr,
            field_idx: 0,
            out_ptr_ty: i64_ptr,
        });
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: i64_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        let n_slot = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(n_slot, i64t));
        fb.emit(InstructionV2::StoreLocal(n_slot));
        // match_slot = false
        let bt = self.table.bool_id();
        let match_slot = fb.alloc_local(bt);
        fb.emit(InstructionV2::Local(match_slot, bt));
        fb.emit(InstructionV2::ConstBool(false));
        fb.emit(InstructionV2::StoreLocal(match_slot));
        // For each accepted id, scan ids[0..n]
        for acc in accepted {
            // if match: skip
            let scan_bb = fb.new_block();
            let next_bb = fb.new_block();
            fb.emit(InstructionV2::LoadLocal(match_slot));
            fb.seal(TerminatorV2::Branch {
                if_true: next_bb,
                if_false: scan_bb,
            });
            fb.goto(scan_bb);
            // unrolled scan over 8 slots with n guard
            for i in 0..8u64 {
                let cont_bb = fb.new_block();
                // if i >= n: done with this id
                fb.emit(InstructionV2::LoadLocal(n_slot));
                fb.emit(InstructionV2::ConstInt { ty: i64t, bits: i });
                fb.emit(InstructionV2::CompareAt {
                    ty: i64t,
                    op: CompareOpV2::Le,
                    source: self.sp(),
                });
                fb.seal(TerminatorV2::Branch {
                    if_true: next_bb,
                    if_false: cont_bb,
                });
                fb.goto(cont_bb);
                // ids[i] == acc?
                let ids_arr_ty = self.table.intern(TypeKind::Array { elem: i64t, len: 8 });
                let ids_arr_ptr = self.table.intern(TypeKind::Pointer {
                    target: ids_arr_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadLocal(exc_cell));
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
                fb.emit(InstructionV2::ConstInt { ty: i64t, bits: i });
                fb.emit(InstructionV2::PtrAddAt {
                    ptr_ty: i64_ptr,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: i64_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::ConstInt {
                    ty: i64t,
                    bits: acc as u64,
                });
                fb.emit(InstructionV2::CompareAt {
                    ty: i64t,
                    op: CompareOpV2::Eq,
                    source: self.sp(),
                });
                let set_bb = fb.new_block();
                let skip_bb = fb.new_block();
                fb.seal(TerminatorV2::Branch {
                    if_true: set_bb,
                    if_false: skip_bb,
                });
                fb.goto(set_bb);
                fb.emit(InstructionV2::ConstBool(true));
                fb.emit(InstructionV2::StoreLocal(match_slot));
                fb.seal(TerminatorV2::Jump { target: next_bb });
                fb.goto(skip_bb);
                // continue to next i
            }
            if fb.sealed() {
                let nb = fb.new_block();
                fb.goto(nb);
            }
            fb.seal(TerminatorV2::Jump { target: next_bb });
            fb.goto(next_bb);
        }
        fb.emit(InstructionV2::LoadLocal(match_slot));
        true
    }
}

// ============================================================================
// Synthesized helpers (STL dtors already handled; shared_ptr make/delete)
// ============================================================================

impl<'u> Lowerer<'u> {
    pub(super) fn synthesize_stl_dtors(&mut self) {}
    pub(super) fn synthesize_shared_helpers(&mut self) {}
    pub(super) fn emit_itables(&mut self) {}

    pub(super) fn lower_lambda(&mut self, l: &CheckedLambda, bag: &mut DiagnosticBag) {
        self.lambda_fn_idx(l.id, Some(l));
        self.lower_lambda_body(l, bag);
    }
}

// ============================================================================
// Expression lowering
// ============================================================================

impl<'u> Lowerer<'u> {
    pub(super) fn params_of(&mut self, mangled: &str) -> Option<Vec<CppType>> {
        // Methods first
        for ci in self.unit.classes.values() {
            for m in &ci.methods {
                if m.mangled == mangled {
                    let mut ps: Vec<CppType> = Vec::new();
                    if !m.is_static {
                        ps.push(CppType::Pointer {
                            pointee: Box::new(CppType::Class(m.owner_class.clone())),
                            is_const: m.is_const,
                        });
                    }
                    ps.extend(m.params.iter().cloned());
                    return Some(ps);
                }
            }
        }
        self.unit.extern_fns.get(mangled).map(|(ps, _)| ps.clone())
    }
}

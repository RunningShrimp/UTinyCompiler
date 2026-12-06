use super::*;
use crate::types::CheckedVarDecl;

impl<'u> Lowerer<'u> {
    pub(super) fn lower_var_decl(
        &mut self,
        fb: &mut FnBuilder,
        vd: &CheckedVarDecl,
        bag: &mut DiagnosticBag,
    ) {
        let pt = self.ptr_ty(&vd.ty);
        let slot = fb.alloc_local(pt);
        fb.emit(InstructionV2::Local(slot, pt));
        fb.emit(InstructionV2::StackAllocAt {
            ptr_ty: pt,
            count_on_stack: false,
            readonly: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(slot));
        // Initializer
        match &vd.init {
            Some(init) => self.lower_var_init(fb, vd, pt, slot, init, bag),
            None => self.lower_var_default_init(fb, pt, slot, vd, bag),
        }
        fb.declare(&vd.name, slot, &vd.ty);
        self.lower_var_cleanup(fb, vd, pt, slot);
    }

    pub(super) fn lower_var_init(
        &mut self,
        fb: &mut FnBuilder,
        vd: &CheckedVarDecl,
        pt: TypeId,
        slot: usize,
        init: &CheckedVarInit,
        bag: &mut DiagnosticBag,
    ) {
        match init {
            CheckedVarInit::Expr(e) => {
                let tmp = self.stash_expr(fb, e, bag);
                fb.emit(InstructionV2::LoadLocal(slot));
                fb.emit(InstructionV2::LoadLocal(tmp));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: pt,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            CheckedVarInit::CtorCall {
                class_name,
                ctor_mangled,
                args,
            } => {
                let mut arg_exprs: Vec<CheckedExpr> = Vec::new();
                for a in args {
                    arg_exprs.push(a.clone());
                }
                // Stack: receiver first, then args
                fb.emit(InstructionV2::LoadLocal(slot));
                if let Some(cm) = ctor_mangled {
                    self.lower_call_args(fb, cm, &arg_exprs, bag);
                }
                if let Some(cm) = ctor_mangled {
                    match self.call_target(cm) {
                        CallTarget::Direct(idx) => {
                            fb.emit(InstructionV2::CallDirect { function: idx })
                        }
                        CallTarget::Extern(idx) => {
                            fb.emit(InstructionV2::CallExtern { import_idx: idx })
                        }
                    }
                } else if arg_exprs.len() == 1 {
                    // No ctor selected (e.g. string_view from string):
                    // store the single argument into the object cell.
                    self.lower_expr(fb, &arg_exprs[0], bag);
                    fb.emit(InstructionV2::StorePtrAt {
                        ptr_ty: pt,
                        volatile: false,
                        atomic: false,
                        source: self.sp(),
                    });
                } else if let Some(ci) = self.unit.classes.get(class_name).cloned() {
                    // Aggregate/default init: zero the object, then vptr setup
                    let _ = ci;
                    self.emit_vptr_setup_for_var(fb, class_name, slot);
                }
            }
            CheckedVarInit::Aggregate(elems) => {
                self.lower_var_init_aggregate(fb, pt, slot, vd, elems, bag);
            }
        }
    }

    pub(super) fn lower_var_cleanup(
        &mut self,
        fb: &mut FnBuilder,
        vd: &CheckedVarDecl,
        pt: TypeId,
        slot: usize,
    ) {
        // RAII cleanup registration
        if let Some(dm) = &vd.dtor_mangled {
            let thunk = self.cleanup_thunk(dm, &vd.ty);
            fb.emit(InstructionV2::LoadLocal(slot));
            let env_ty = pt;
            let thunk_fn_ty = self.table.intern(TypeKind::Func {
                params: vec![],
                results: vec![],
                is_closure: true,
            });
            fb.emit(InstructionV2::MakeClosure {
                func_ty: thunk_fn_ty,
                function: thunk,
                env_ptr_ty: Some(env_ty),
            });
            fb.emit(InstructionV2::CleanupPush {
                func_ty: thunk_fn_ty,
            });
        }
    }
}

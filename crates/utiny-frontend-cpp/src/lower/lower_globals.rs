use super::*;

impl<'u> Lowerer<'u> {
    /// Materialize namespace-scope globals as per-entry stack cells (the
    /// C11 lane's pattern, lower_impl_fn.rs): each global is allocated,
    /// registered and its `Expr` initializer stored. CtorCall / Aggregate /
    /// cross-global initializers are deferred to a later layer.
    /// Cloned first so `self.lower_expr` can take &mut self.
    pub(super) fn materialize_globals(&mut self, fb: &mut FnBuilder, bag: &mut DiagnosticBag) {
        let globals: Vec<(String, CppType, Option<CheckedExpr>)> = self
            .unit
            .static_vars
            .iter()
            .map(|(n, (t, i))| (n.clone(), t.clone(), i.clone()))
            .collect();
        for (name, gty, ginit) in &globals {
            let gptr = self.ptr_ty(gty);
            let slot = fb.alloc_local(gptr);
            fb.emit(InstructionV2::Local(slot, gptr));
            fb.emit(InstructionV2::StackAllocAt {
                ptr_ty: gptr,
                count_on_stack: false,
                readonly: false,
                source: self.sp(),
            });
            fb.emit(InstructionV2::StoreLocal(slot));
            fb.declare(name, slot, gty);
            if let Some(e) = ginit {
                fb.emit(InstructionV2::LoadLocal(slot));
                self.lower_expr(fb, e, bag);
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: gptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
        }
    }
}

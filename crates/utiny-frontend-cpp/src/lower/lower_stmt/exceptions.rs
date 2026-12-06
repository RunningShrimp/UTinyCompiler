use super::*;
use crate::types::CheckedCatch;

impl<'u> Lowerer<'u> {
    pub(super) fn lower_try_stmt(
        &mut self,
        fb: &mut FnBuilder,
        try_body: &[CheckedStmt],
        catches: &[CheckedCatch],
        bag: &mut DiagnosticBag,
    ) {
        let exc_ty = self.exc_box_ty();
        let catch_bb = fb.new_block();
        let after_bb = fb.new_block();
        fb.emit(InstructionV2::TryPush {
            catch_block: catch_bb,
            exc_ty,
        });
        // The try body is its own scope so try-local dtors run during unwind.
        fb.emit(InstructionV2::ScopeEnter);
        fb.scope_depth += 1;
        fb.push_scope();
        for st in try_body {
            self.lower_stmt(fb, st, bag);
        }
        fb.pop_scope();
        if !fb.sealed() {
            fb.emit(InstructionV2::ScopeExit);
            fb.scope_depth = fb.scope_depth.saturating_sub(1);
            fb.emit(InstructionV2::TryPop);
            fb.seal(TerminatorV2::Jump { target: after_bb });
        } else {
            fb.scope_depth = fb.scope_depth.saturating_sub(1);
        }
        // Catch dispatch
        fb.goto(catch_bb);
        let exc_slot = match fb.exc_local {
            Some(s) => s,
            None => {
                let s = fb.alloc_local(exc_ty);
                fb.exc_local = Some(s);
                fb.emit(InstructionV2::Local(s, exc_ty));
                s
            }
        };
        fb.emit(InstructionV2::CatchValue { exc_ty });
        fb.emit(InstructionV2::StoreLocal(exc_slot));
        let mut next_bb = catch_bb;
        for (ci, catch) in catches.iter().enumerate() {
            let body_bb = fb.new_block();
            let following_bb = fb.new_block();
            // Match test
            let matches = self.emit_catch_match(fb, exc_slot, catch, ci);
            let _ = matches;
            fb.seal(TerminatorV2::Branch {
                if_true: body_bb,
                if_false: following_bb,
            });
            fb.goto(body_bb);
            // Bind catch variable
            fb.push_scope();
            fb.emit(InstructionV2::ScopeEnter);
            fb.scope_depth += 1;
            if let Some(var) = &catch.var_name {
                if let Some(cty) = &catch.catch_ty {
                    let pt = self.ptr_ty(cty);
                    let slot = fb.alloc_local(pt);
                    fb.emit(InstructionV2::Local(slot, pt));
                    // obj field of exc box
                    self.emit_exc_obj(fb, exc_slot, cty);
                    fb.emit(InstructionV2::StoreLocal(slot));
                    fb.declare(var, slot, cty);
                }
            }
            for st in &catch.body {
                self.lower_stmt(fb, st, bag);
            }
            if !fb.sealed() {
                fb.emit(InstructionV2::ClearException);
                fb.pop_scope();
                fb.emit(InstructionV2::ScopeExit);
                fb.scope_depth = fb.scope_depth.saturating_sub(1);
                fb.seal(TerminatorV2::Jump { target: after_bb });
            } else {
                fb.pop_scope();
                fb.scope_depth = fb.scope_depth.saturating_sub(1);
            }
            fb.goto(following_bb);
            next_bb = following_bb;
        }
        let _ = next_bb;
        // No catch matched: rethrow (or swallow if catch(...) present — handled as catch-all above)
        let has_catch_all = catches.iter().any(|c| c.catch_ty.is_none());
        if !has_catch_all {
            fb.emit(InstructionV2::RethrowAt { source: self.sp() });
            // RethrowAt transfers control; seal the block with a matching
            // (unreachable) return for the verifier's signature check.
            for _ in 0..fb.ret_count {
                let i32t = self.table.i32_id();
                fb.emit(InstructionV2::ConstInt { ty: i32t, bits: 0 });
            }
            let rc = fb.ret_count;
            fb.seal(TerminatorV2::Return { count: rc });
        } else {
            fb.emit(InstructionV2::ClearException);
            fb.seal(TerminatorV2::Jump { target: after_bb });
        }
        fb.goto(after_bb);
    }

    pub(super) fn lower_throw_stmt(
        &mut self,
        fb: &mut FnBuilder,
        expr: Option<&CheckedExpr>,
        bag: &mut DiagnosticBag,
    ) {
        match expr {
            Some(e) => {
                self.emit_throw(fb, e, bag);
            }
            None => {
                fb.emit(InstructionV2::RethrowAt { source: self.sp() });
            }
        }
    }
}

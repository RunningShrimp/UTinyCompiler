use super::*;

impl<'u> Lowerer<'u> {
    pub(super) fn lower_block_stmt(
        &mut self,
        fb: &mut FnBuilder,
        stmts: &[CheckedStmt],
        bag: &mut DiagnosticBag,
    ) {
        fb.emit(InstructionV2::ScopeEnter);
        fb.scope_depth += 1;
        fb.push_scope();
        for st in stmts {
            self.lower_stmt(fb, st, bag);
        }
        fb.pop_scope();
        if !fb.sealed() {
            fb.emit(InstructionV2::ScopeExit);
            fb.scope_depth = fb.scope_depth.saturating_sub(1);
        } else {
            fb.scope_depth = fb.scope_depth.saturating_sub(1);
        }
    }

    pub(super) fn lower_expr_stmt(
        &mut self,
        fb: &mut FnBuilder,
        e: &CheckedExpr,
        bag: &mut DiagnosticBag,
    ) {
        self.lower_expr(fb, e, bag);
        self.drop_expr_result(fb, e);
    }

    pub(super) fn lower_return_stmt(
        &mut self,
        fb: &mut FnBuilder,
        e: Option<&CheckedExpr>,
        bag: &mut DiagnosticBag,
    ) {
        if let Some(re) = e {
            let ret_ref = fb.ret_ty.is_ref();
            let is_class_lvalue =
                matches!(re.ty.strip_ref(), CppType::Class(_)) && re.cat == ValueCat::LValue;
            if ret_ref && is_class_lvalue {
                self.lower_addr_of(fb, re, bag);
            } else {
                self.lower_expr(fb, re, bag);
            }
            let sd = fb.scope_depth;
            self.emit_scope_exits(fb, sd);
            fb.seal(TerminatorV2::Return { count: 1 });
        } else {
            let sd = fb.scope_depth;
            self.emit_scope_exits(fb, sd);
            fb.seal(TerminatorV2::Return { count: 0 });
        }
    }

    pub(super) fn lower_if_stmt(
        &mut self,
        fb: &mut FnBuilder,
        cond: &CheckedExpr,
        then_branch: &CheckedStmt,
        else_branch: Option<&CheckedStmt>,
        bag: &mut DiagnosticBag,
    ) {
        self.lower_expr(fb, cond, bag);
        let then_bb = fb.new_block();
        let else_bb = fb.new_block();
        let merge_bb = fb.new_block();
        fb.seal(TerminatorV2::Branch {
            if_true: then_bb,
            if_false: else_bb,
        });
        fb.goto(then_bb);
        self.lower_stmt(fb, then_branch, bag);
        if !fb.sealed() {
            fb.seal(TerminatorV2::Jump { target: merge_bb });
        }
        fb.goto(else_bb);
        if let Some(eb) = else_branch {
            self.lower_stmt(fb, eb, bag);
        }
        if !fb.sealed() {
            fb.seal(TerminatorV2::Jump { target: merge_bb });
        }
        fb.goto(merge_bb);
    }

    pub(super) fn lower_while_stmt(
        &mut self,
        fb: &mut FnBuilder,
        cond: &CheckedExpr,
        body: &CheckedStmt,
        bag: &mut DiagnosticBag,
    ) {
        let cond_bb = fb.new_block();
        let body_bb = fb.new_block();
        let after_bb = fb.new_block();
        fb.seal(TerminatorV2::Jump { target: cond_bb });
        fb.goto(cond_bb);
        self.lower_expr(fb, cond, bag);
        fb.seal(TerminatorV2::Branch {
            if_true: body_bb,
            if_false: after_bb,
        });
        fb.goto(body_bb);
        fb.loop_stack.push(LoopCtx {
            break_target: after_bb,
            continue_target: cond_bb,
            scope_base: fb.scope_depth,
        });
        self.lower_stmt(fb, body, bag);
        fb.loop_stack.pop();
        if !fb.sealed() {
            fb.seal(TerminatorV2::Jump { target: cond_bb });
        }
        fb.goto(after_bb);
    }

    pub(super) fn lower_do_while_stmt(
        &mut self,
        fb: &mut FnBuilder,
        body: &CheckedStmt,
        cond: &CheckedExpr,
        bag: &mut DiagnosticBag,
    ) {
        let body_bb = fb.new_block();
        let cond_bb = fb.new_block();
        let after_bb = fb.new_block();
        fb.seal(TerminatorV2::Jump { target: body_bb });
        fb.goto(body_bb);
        fb.loop_stack.push(LoopCtx {
            break_target: after_bb,
            continue_target: cond_bb,
            scope_base: fb.scope_depth,
        });
        self.lower_stmt(fb, body, bag);
        fb.loop_stack.pop();
        if !fb.sealed() {
            fb.seal(TerminatorV2::Jump { target: cond_bb });
        }
        fb.goto(cond_bb);
        self.lower_expr(fb, cond, bag);
        fb.seal(TerminatorV2::Branch {
            if_true: body_bb,
            if_false: after_bb,
        });
        fb.goto(after_bb);
    }

    pub(super) fn lower_for_stmt(
        &mut self,
        fb: &mut FnBuilder,
        init: Option<&CheckedStmt>,
        cond: Option<&CheckedExpr>,
        step: Option<&CheckedExpr>,
        body: &CheckedStmt,
        bag: &mut DiagnosticBag,
    ) {
        fb.emit(InstructionV2::ScopeEnter);
        fb.scope_depth += 1;
        fb.push_scope();
        if let Some(i) = init {
            self.lower_stmt(fb, i, bag);
        }
        let cond_bb = fb.new_block();
        let body_bb = fb.new_block();
        let step_bb = fb.new_block();
        let after_bb = fb.new_block();
        fb.seal(TerminatorV2::Jump { target: cond_bb });
        fb.goto(cond_bb);
        match cond {
            Some(c) => {
                self.lower_expr(fb, c, bag);
                fb.seal(TerminatorV2::Branch {
                    if_true: body_bb,
                    if_false: after_bb,
                });
            }
            None => {
                fb.seal(TerminatorV2::Jump { target: body_bb });
            }
        }
        fb.goto(body_bb);
        fb.loop_stack.push(LoopCtx {
            break_target: after_bb,
            continue_target: step_bb,
            scope_base: fb.scope_depth,
        });
        self.lower_stmt(fb, body, bag);
        fb.loop_stack.pop();
        if !fb.sealed() {
            fb.seal(TerminatorV2::Jump { target: step_bb });
        }
        fb.goto(step_bb);
        if let Some(st) = step {
            self.lower_expr(fb, st, bag);
            self.drop_expr_result(fb, st);
        }
        fb.seal(TerminatorV2::Jump { target: cond_bb });
        fb.goto(after_bb);
        fb.pop_scope();
        fb.emit(InstructionV2::ScopeExit);
        fb.scope_depth = fb.scope_depth.saturating_sub(1);
    }

    pub(super) fn lower_break_stmt(&mut self, fb: &mut FnBuilder) {
        if let Some(lc) = fb.loop_stack.last() {
            let (t, base) = (lc.break_target, lc.scope_base);
            let n = fb.scope_depth.saturating_sub(base);
            self.emit_scope_exits(fb, n);
            fb.seal(TerminatorV2::Jump { target: t });
        }
    }

    pub(super) fn lower_continue_stmt(&mut self, fb: &mut FnBuilder) {
        if let Some(lc) = fb.loop_stack.last() {
            let (t, base) = (lc.continue_target, lc.scope_base);
            let n = fb.scope_depth.saturating_sub(base);
            self.emit_scope_exits(fb, n);
            fb.seal(TerminatorV2::Jump { target: t });
        }
    }
}

use super::*;
use crate::types::CheckedSwitchCase;

impl<'u> Lowerer<'u> {
    pub(super) fn lower_switch_stmt(
        &mut self,
        fb: &mut FnBuilder,
        cond: &CheckedExpr,
        cases: &[CheckedSwitchCase],
        bag: &mut DiagnosticBag,
    ) {
        self.lower_expr(fb, cond, bag);
        let cond_slot = fb.alloc_local(self.ty(&cond.ty));
        let ct = self.ty(&cond.ty);
        fb.emit(InstructionV2::Local(cond_slot, ct));
        fb.emit(InstructionV2::StoreLocal(cond_slot));
        let after_bb = fb.new_block();
        let mut case_bbs = Vec::with_capacity(cases.len());
        for _ in cases {
            case_bbs.push(fb.new_block());
        }
        // Comparison chain
        let mut next_check = fb.new_block();
        fb.seal(TerminatorV2::Jump { target: next_check });
        let mut default_bb: Option<usize> = None;
        for (i, case) in cases.iter().enumerate() {
            fb.goto(next_check);
            match case.label {
                Some(lbl) => {
                    fb.emit(InstructionV2::LoadLocal(cond_slot));
                    let ct2 = self.ty(&cond.ty);
                    fb.emit(InstructionV2::ConstInt {
                        ty: ct2,
                        bits: lbl as u64,
                    });
                    fb.emit(InstructionV2::CompareAt {
                        ty: ct2,
                        op: CompareOpV2::Eq,
                        source: self.sp(),
                    });
                    next_check = fb.new_block();
                    fb.seal(TerminatorV2::Branch {
                        if_true: case_bbs[i],
                        if_false: next_check,
                    });
                }
                None => {
                    default_bb = Some(case_bbs[i]);
                    fb.seal(TerminatorV2::Jump {
                        target: case_bbs[i],
                    });
                }
            }
        }
        fb.goto(next_check);
        if let Some(db) = default_bb {
            fb.seal(TerminatorV2::Jump { target: db });
        } else {
            fb.seal(TerminatorV2::Jump { target: after_bb });
        }
        // Case bodies (with fallthrough to next)
        for (i, case) in cases.iter().enumerate() {
            fb.goto(case_bbs[i]);
            fb.emit(InstructionV2::ScopeEnter);
            fb.scope_depth += 1;
            fb.push_scope();
            fb.loop_stack.push(LoopCtx {
                break_target: after_bb,
                continue_target: after_bb,
                scope_base: fb.scope_depth,
            });
            for st in &case.stmts {
                self.lower_stmt(fb, st, bag);
            }
            fb.loop_stack.pop();
            fb.pop_scope();
            if !fb.sealed() {
                fb.emit(InstructionV2::ScopeExit);
                fb.scope_depth = fb.scope_depth.saturating_sub(1);
                // Fallthrough to next case or after
                let next = if i + 1 < case_bbs.len() {
                    case_bbs[i + 1]
                } else {
                    after_bb
                };
                fb.seal(TerminatorV2::Jump { target: next });
            } else {
                fb.scope_depth = fb.scope_depth.saturating_sub(1);
            }
        }
        fb.goto(after_bb);
    }
}

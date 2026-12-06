use super::*;

mod aggregate;
mod control;
mod exceptions;
mod switch;
mod vars;

// ============================================================================
// Statement lowering
// ============================================================================

impl<'u> Lowerer<'u> {
    pub(super) fn lower_stmt(
        &mut self,
        fb: &mut FnBuilder,
        s: &CheckedStmt,
        bag: &mut DiagnosticBag,
    ) {
        if fb.sealed() {
            let nb = fb.new_block();
            fb.goto(nb);
        }
        match s {
            CheckedStmt::Block(stmts, _) => self.lower_block_stmt(fb, stmts, bag),
            CheckedStmt::VarDecl(vd) => self.lower_var_decl(fb, vd, bag),
            CheckedStmt::Expr(e, _) => self.lower_expr_stmt(fb, e, bag),
            CheckedStmt::Return(e, _) => self.lower_return_stmt(fb, e.as_ref(), bag),
            CheckedStmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => self.lower_if_stmt(fb, cond, then_branch, else_branch.as_deref(), bag),
            CheckedStmt::While { cond, body, .. } => self.lower_while_stmt(fb, cond, body, bag),
            CheckedStmt::DoWhile { body, cond, .. } => {
                self.lower_do_while_stmt(fb, body, cond, bag)
            }
            CheckedStmt::For {
                init,
                cond,
                step,
                body,
                ..
            } => self.lower_for_stmt(fb, init.as_deref(), cond.as_ref(), step.as_ref(), body, bag),
            CheckedStmt::Switch { cond, cases, .. } => self.lower_switch_stmt(fb, cond, cases, bag),
            CheckedStmt::Break(_) => self.lower_break_stmt(fb),
            CheckedStmt::Continue(_) => self.lower_continue_stmt(fb),
            CheckedStmt::Try {
                try_body, catches, ..
            } => self.lower_try_stmt(fb, try_body, catches, bag),
            CheckedStmt::Throw { expr, .. } => self.lower_throw_stmt(fb, expr.as_ref(), bag),
            CheckedStmt::Empty => {}
        }
    }
}

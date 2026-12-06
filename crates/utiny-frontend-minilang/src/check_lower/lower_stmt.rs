use super::*;

mod let_assign;

impl<'a, 'b> FnLowerer<'a, 'b> {
    pub(super) fn lower_stmt(&mut self, stmt: &Stmt) -> bool {
        match stmt {
            Stmt::Let {
                name,
                name_span,
                ty,
                init,
            } => self.lower_let_stmt(name, name_span, ty.as_ref(), init),
            Stmt::Assign {
                target,
                target_span,
                value,
            } => self.lower_assign_stmt(target, target_span, value),
            Stmt::If {
                cond,
                then_block,
                else_block,
                ..
            } => {
                if let ExprKind::BoolLit(b) = cond.kind {
                    let mut w = Diagnostic::warning_with_span(
                        "W-CONST-CONDITION",
                        "type_check",
                        format!("`if` condition is always {b}"),
                        self.span(&cond.span),
                        "simplify the branch or replace the constant condition with a runtime check",
                    );
                    w.anchor = Some(format!(
                        "fn:{}/const_cond:{}",
                        self.fn_name, cond.span.start
                    ));
                    self.env.push_diag(*w);
                }
                let cond_res = self.lower_expr(cond, Some(MiniType::Bool));
                if cond_res.ty == MiniType::Error {
                    let _ = self.record_cascade_once(&cond_res);
                    self.emit_ir = false;
                } else if cond_res.ty != MiniType::Bool {
                    self.emit_cond_type_error("if", &cond.span, cond_res.ty);
                    self.emit_ir = false;
                }

                if self.emit_ir && !self.terminated {
                    if let Some(eb) = else_block {
                        let then_blk = self.new_block();
                        let else_blk = self.new_block();
                        self.finish_block(TerminatorV2::Branch {
                            if_true: then_blk,
                            if_false: else_blk,
                        });

                        self.switch_to(then_blk);
                        let then_ret = self.lower_block(then_block);
                        let then_term = self.terminated;
                        let then_end = self.cur;

                        self.switch_to(else_blk);
                        let else_ret = self.lower_block(eb);
                        let else_term = self.terminated;
                        let else_end = self.cur;

                        if !then_term || !else_term {
                            let merge_blk = self.new_block();
                            if !then_term {
                                self.blocks[then_end].terminator =
                                    TerminatorV2::Jump { target: merge_blk };
                            }
                            if !else_term {
                                self.blocks[else_end].terminator =
                                    TerminatorV2::Jump { target: merge_blk };
                            }
                            self.switch_to(merge_blk);
                        } else {
                            self.terminated = true;
                        }
                        then_ret && else_ret
                    } else {
                        let then_blk = self.new_block();
                        let merge_blk = self.new_block();
                        self.finish_block(TerminatorV2::Branch {
                            if_true: then_blk,
                            if_false: merge_blk,
                        });
                        self.switch_to(then_blk);
                        let _ = self.lower_block(then_block);
                        if !self.terminated {
                            self.finish_block(TerminatorV2::Jump { target: merge_blk });
                        }
                        self.switch_to(merge_blk);
                        false
                    }
                } else {
                    let then_ret = self.lower_block(then_block);
                    let else_ret = else_block
                        .as_ref()
                        .map(|eb| self.lower_block(eb))
                        .unwrap_or(false);
                    then_ret && else_ret
                }
            }
            Stmt::While { cond, body, .. } => {
                if self.emit_ir && !self.terminated {
                    let cond_blk = self.new_block();
                    let body_blk = self.new_block();
                    let exit_blk = self.new_block();
                    self.finish_block(TerminatorV2::Jump { target: cond_blk });

                    self.switch_to(cond_blk);
                    let cond_res = self.lower_expr(cond, Some(MiniType::Bool));
                    if cond_res.ty == MiniType::Error {
                        let _ = self.record_cascade_once(&cond_res);
                        self.emit_ir = false;
                    } else if cond_res.ty != MiniType::Bool {
                        self.emit_cond_type_error("while", &cond.span, cond_res.ty);
                        self.emit_ir = false;
                    }
                    self.finish_block(TerminatorV2::Branch {
                        if_true: body_blk,
                        if_false: exit_blk,
                    });

                    self.switch_to(body_blk);
                    let _ = self.lower_block(body);
                    if !self.terminated {
                        self.finish_block(TerminatorV2::Jump { target: cond_blk });
                    }
                    self.switch_to(exit_blk);
                } else {
                    let cond_res = self.lower_expr(cond, Some(MiniType::Bool));
                    if cond_res.ty == MiniType::Error {
                        let _ = self.record_cascade_once(&cond_res);
                    } else if cond_res.ty != MiniType::Bool {
                        self.emit_cond_type_error("while", &cond.span, cond_res.ty);
                    }
                    let _ = self.lower_block(body);
                }
                false
            }
            Stmt::Return { value, .. } => {
                self.ret_counter += 1;
                let expected = (self.ret_ty != MiniType::Error).then_some(self.ret_ty);
                let val_res = self.lower_expr(value, expected);
                if self.ret_ty != MiniType::Error {
                    if val_res.ty == MiniType::Error {
                        let _ = self.record_cascade_once(&val_res);
                        self.emit_ir = false;
                    } else if val_res.ty != self.ret_ty {
                        let exp_s = self.env.type_name(self.ret_ty);
                        let act_s = self.env.type_name(val_res.ty);
                        let mut diag = Diagnostic::user_source_with_span(
                            "E-MINILANG-TYPE-RETURN",
                            "type_check",
                            format!(
                                "mismatched return type in `{}`: expected `{exp_s}`, found `{act_s}`",
                                self.fn_name
                            ),
                            self.span(&value.span),
                            format!("return an expression of type `{exp_s}`"),
                        );
                        diag.expected = Some(Box::new(json!(exp_s)));
                        diag.actual = Some(Box::new(json!(act_s)));
                        diag.anchor =
                            Some(format!("fn:{}/return:{}", self.fn_name, self.ret_counter));
                        diag.constraint_id = Some("minilang.type.return".to_owned());
                        self.env.push_diag(*diag);
                        self.emit_ir = false;
                    }
                }
                self.finish_block(TerminatorV2::Return { count: 1 });
                true
            }
            Stmt::Expr { expr } => {
                let res = self.lower_expr(expr, None);
                if res.ty == MiniType::Error {
                    let _ = self.record_cascade_once(&res);
                    self.emit_ir = false;
                } else {
                    self.push_inst(InstructionV2::Drop);
                }
                false
            }
        }
    }
}

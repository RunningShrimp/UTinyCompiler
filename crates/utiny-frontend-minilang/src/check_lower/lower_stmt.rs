use super::*;

impl<'a, 'b> FnLowerer<'a, 'b> {
    pub(super) fn lower_stmt(&mut self, stmt: &Stmt) -> bool {
        match stmt {
            Stmt::Let {
                name,
                name_span,
                ty,
                init,
                ..
            } => {
                let declared_ty = ty.as_ref().map(|tr| {
                    self.env.resolve_type_ref(
                        self.file,
                        tr,
                        &format!("fn:{}/let:{name}", self.fn_name),
                    )
                });
                let init_res = self.lower_expr(init, declared_ty);

                let (final_ty, poison_root) = match declared_ty {
                    Some(MiniType::Error) => (MiniType::Error, init_res.poison_root.clone()),
                    Some(exp_ty) => {
                        if init_res.ty == MiniType::Error {
                            let suppressed = self.record_cascade_once(&init_res);
                            (MiniType::Error, suppressed.poison_root)
                        } else if init_res.ty == exp_ty {
                            (exp_ty, None)
                        } else {
                            let fp = self.emit_assign_mismatch(
                                exp_ty,
                                &init_res,
                                &init.span,
                                format!("fn:{}/let:{name}", self.fn_name),
                            );
                            self.env.bag.poison_symbol(
                                format!("fn:{}/local:{name}", self.fn_name),
                                fp.clone(),
                            );
                            self.emit_ir = false;
                            (MiniType::Error, Some(fp))
                        }
                    }
                    None => {
                        if init_res.ty == MiniType::Error {
                            let suppressed = self.record_cascade_once(&init_res);
                            (MiniType::Error, suppressed.poison_root)
                        } else {
                            (init_res.ty, None)
                        }
                    }
                };

                if self.env.collect_facts && final_ty != MiniType::Error {
                    let ty_str = self.env.type_name(final_ty);
                    self.env
                        .facts
                        .declare(name, self.file, name_span, EntityKind::LocalV2(ty_str));
                }

                let slot = if self.emit_ir && final_ty != MiniType::Error {
                    let s = self.alloc_slot(name_span, final_ty).unwrap_or(0);
                    self.push_inst(InstructionV2::StoreLocal(s));
                    s
                } else {
                    0
                };

                if let Some(scope) = self.scopes.last_mut() {
                    scope.insert(
                        name.clone(),
                        LocalVar {
                            slot,
                            ty: final_ty,
                            decl_file: self.file.to_owned(),
                            decl_span: name_span.clone(),
                            poison_root,
                            is_param: false,
                            read_count: 0,
                            write_count: 0,
                            last_write_span: None,
                        },
                    );
                }
                false
            }
            Stmt::Assign {
                target,
                target_span,
                value,
                ..
            } => {
                let existing = self.lookup_var(target).cloned();
                let Some(var) = existing else {
                    let mut diag = Diagnostic::user_source_with_span(
                        "E-MINILANG-BIND",
                        "bind",
                        format!("cannot assign to undeclared variable `{target}`"),
                        self.span(target_span),
                        format!(
                            "declare `{target}` with `let {target}: Type = ...;` before assigning"
                        ),
                    );
                    diag.anchor = Some(format!("fn:{}/assign:{target}:undef", self.fn_name));
                    self.attach_ident_typo_help(target, &mut diag);
                    self.env.push_diag(*diag);
                    self.emit_ir = false;
                    let _ = self.lower_expr(value, None);
                    return false;
                };
                if let Some(vm) = self.lookup_var_mut(target) {
                    vm.write_count += 1;
                    vm.last_write_span = Some(target_span.clone());
                }
                if self.env.collect_facts {
                    self.env.facts.local(self.file, target_span, &var.decl_span);
                }
                let expected = (var.ty != MiniType::Error).then_some(var.ty);
                let val_res = self.lower_expr(value, expected);
                if var.ty == MiniType::Error {
                    if !val_res.cascade_recorded {
                        self.env
                            .bag
                            .record_suppressed_cascade(var.poison_root.as_deref());
                    }
                    self.emit_ir = false;
                    return false;
                }
                if val_res.ty == MiniType::Error {
                    let _ = self.record_cascade_once(&val_res);
                    self.emit_ir = false;
                    return false;
                }
                if val_res.ty != var.ty {
                    self.emit_assign_mismatch(
                        var.ty,
                        &val_res,
                        &value.span,
                        format!("fn:{}/assign:{target}", self.fn_name),
                    );
                    self.emit_ir = false;
                    return false;
                }
                self.push_inst(InstructionV2::StoreLocal(var.slot));
                false
            }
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

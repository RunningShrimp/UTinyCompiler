use super::*;

mod delete_stmt;
mod import_stmt;

impl<'a> FnCtx<'a> {
    pub(super) fn emit_stmt(&mut self, s: &'a Stmt) {
        self.cur_span = s.span.clone();
        match &s.kind {
            StmtKind::Pass => {}
            StmtKind::Expr(e) => {
                if matches!(e.kind, ExprKind::Constant(Constant::Str(_))) {
                    return; // docstring: skip evaluation
                }
                let t = self.emit_expr(e);
                self.temp_free(t);
            }
            StmtKind::Return(value) => {
                let v = match value {
                    Some(e) => self.emit_expr(e),
                    None => self.null_const(),
                };
                if self.gstate.is_some() {
                    self.temp_free(v);
                    self.emit_pending_finallies(0);
                    self.emit_set_gen_state(-1);
                    self.emit_raise_stop_iteration();
                } else {
                    self.emit_pending_finallies(0);
                    self.t_load(v);
                    self.fb.ret(1);
                    self.temp_free(v);
                }
                let dead = self.fb.new_block();
                self.fb.switch_to(dead);
                self.fb.emit(InstructionV2::DynConst {
                    lit: DynLiteral::Null,
                });
                self.fb.ret(1);
            }
            StmtKind::Assign { targets, value } => {
                let v = self.emit_expr(value);
                for t in targets {
                    self.emit_assign_target(t, v);
                }
                self.temp_free(v);
            }
            StmtKind::AugAssign { target, op, value } => {
                self.emit_aug_assign(target, *op, value);
            }
            StmtKind::AnnAssign {
                target,
                annotation,
                value,
            } => {
                if let Some(ns) = self.class_mode {
                    // Record the annotation into the class `__annotations__` dict.
                    let ann_val = self.emit_expr(annotation);
                    self.t_load(ns);
                    self.fb.emit(InstructionV2::DynConst {
                        lit: DynLiteral::Str(b"__annotations__".to_vec()),
                    });
                    self.fb.emit(InstructionV2::DynBinaryAt {
                        op: DynBinaryOp::GetItem,
                        source: self.sp(),
                    });
                    let ann_dict = self.temp_alloc();
                    self.t_store(ann_dict);
                    self.t_load(ann_dict);
                    if let ExprKind::Name(n) = &target.kind {
                        self.fb.emit(InstructionV2::DynConst {
                            lit: DynLiteral::Str(n.as_bytes().to_vec()),
                        });
                        self.t_load(ann_val);
                        self.fb.emit(InstructionV2::DynContainerAt {
                            op: DynContainerOp::SetItem,
                            arity: 3,
                            source: self.sp(),
                        });
                    }
                    self.temp_free(ann_dict);
                    self.temp_free(ann_val);
                }
                if let Some(v) = value {
                    let val = self.emit_expr(v);
                    self.emit_assign_target(target, val);
                    self.temp_free(val);
                }
            }
            StmtKind::TypeAlias { name, value, .. } => {
                let v = self.emit_expr(value);
                self.emit_name_store(name, v);
                self.temp_free(v);
            }
            StmtKind::If { test, body, orelse } => {
                if is_type_checking_guard(test) {
                    // `if TYPE_CHECKING:` blocks are compile-time only: never executed.
                    return;
                }
                let t = self.emit_expr(test);
                let b = self.emit_truthy_local(t);
                self.temp_free(t);
                let then_blk = self.fb.new_block();
                let else_blk = self.fb.new_block();
                let end_blk = self.fb.new_block();
                self.fb.emit(InstructionV2::LoadLocal(b));
                self.fb.branch(then_blk, else_blk);
                self.fb.switch_to(then_blk);
                self.emit_stmts(body);
                self.fb.jump(end_blk);
                self.fb.switch_to(else_blk);
                self.emit_stmts(orelse);
                self.fb.jump(end_blk);
                self.fb.switch_to(end_blk);
            }
            StmtKind::While { test, body, orelse } => {
                let cond_blk = self.fb.new_block();
                let body_blk = self.fb.new_block();
                let else_blk = self.fb.new_block();
                let end_blk = self.fb.new_block();
                self.fb.jump(cond_blk);
                self.fb.switch_to(cond_blk);
                let t = self.emit_expr(test);
                let b = self.emit_truthy_local(t);
                self.temp_free(t);
                self.fb.emit(InstructionV2::LoadLocal(b));
                self.fb.branch(body_blk, else_blk);
                self.fb.switch_to(body_blk);
                let fdepth = self.finally_stack.len();
                self.loop_stack.push((end_blk, cond_blk, fdepth));
                self.emit_stmts(body);
                self.loop_stack.pop();
                self.fb.jump(cond_blk);
                self.fb.switch_to(else_blk);
                self.emit_stmts(orelse);
                self.fb.jump(end_blk);
                self.fb.switch_to(end_blk);
            }
            StmtKind::For {
                target,
                iter,
                body,
                orelse,
            } => {
                self.emit_for_loop(target, iter, body, orelse);
            }
            StmtKind::Break => {
                let Some((brk, _, fdepth)) = self.loop_stack.last().copied() else {
                    return;
                };
                self.emit_pending_finallies(fdepth);
                self.fb.jump(brk);
                let dead = self.fb.new_block();
                self.fb.switch_to(dead);
                self.fb.emit(InstructionV2::DynConst {
                    lit: DynLiteral::Null,
                });
                self.fb.ret(1);
            }
            StmtKind::Continue => {
                let Some((_, cont, fdepth)) = self.loop_stack.last().copied() else {
                    return;
                };
                self.emit_pending_finallies(fdepth);
                self.fb.jump(cont);
                let dead = self.fb.new_block();
                self.fb.switch_to(dead);
                self.fb.emit(InstructionV2::DynConst {
                    lit: DynLiteral::Null,
                });
                self.fb.ret(1);
            }
            StmtKind::FunctionDef(fd) => {
                self.emit_function_def(fd);
            }
            StmtKind::ClassDef(cd) => {
                self.emit_class_def(cd);
            }
            StmtKind::With { items, body } => {
                self.emit_with(items, body);
            }
            StmtKind::Try {
                body,
                handlers,
                orelse,
                finalbody,
            } => {
                self.emit_try(body, handlers, orelse, finalbody);
            }
            StmtKind::Raise { exc, cause } => match exc {
                Some(e) => {
                    let x = self.emit_expr(e);
                    if let Some(c) = cause {
                        let cv = self.emit_expr(c);
                        let name = self.str_const("__cause__");
                        let r = self.emit_helper_call("__utiny_setattr", &[x, name, cv]);
                        self.temp_free(r);
                        self.temp_free(name);
                        self.temp_free(cv);
                    }
                    let r = self.emit_helper_call("__utiny_raise", &[x]);
                    self.temp_free(r);
                    self.temp_free(x);
                    self.fb.emit(InstructionV2::DynConst {
                        lit: DynLiteral::Null,
                    });
                    self.fb.ret(1);
                    let dead = self.fb.new_block();
                    self.fb.switch_to(dead);
                    self.fb.emit(InstructionV2::DynConst {
                        lit: DynLiteral::Null,
                    });
                    self.fb.ret(1);
                    self.fb.emit(InstructionV2::DynConst {
                        lit: DynLiteral::Null,
                    });
                    self.fb.ret(1);
                }
                None => {
                    self.emit_pending_finallies(0);
                    self.fb.emit(InstructionV2::RethrowAt { source: self.sp() });
                    self.fb.emit(InstructionV2::DynConst {
                        lit: DynLiteral::Null,
                    });
                    self.fb.ret(1);
                    let dead = self.fb.new_block();
                    self.fb.switch_to(dead);
                    self.fb.emit(InstructionV2::DynConst {
                        lit: DynLiteral::Null,
                    });
                    self.fb.ret(1);
                }
            },
            StmtKind::Assert { test, msg } => {
                let t = self.emit_expr(test);
                let b = self.emit_truthy_local(t);
                self.temp_free(t);
                let ok_blk = self.fb.new_block();
                let fail_blk = self.fb.new_block();
                self.fb.emit(InstructionV2::LoadLocal(b));
                self.fb.branch(ok_blk, fail_blk);
                self.fb.switch_to(fail_blk);
                let m = match msg {
                    Some(e) => self.emit_expr(e),
                    None => self.null_const(),
                };
                let cls = self.emit_global_read("AssertionError");
                let args = self.temp_alloc();
                self.t_load(m);
                self.fb.emit(InstructionV2::DynContainerAt {
                    op: DynContainerOp::MakeList,
                    arity: 1,
                    source: self.sp(),
                });
                self.t_store(args);
                let kw = self.temp_alloc();
                self.fb.emit(InstructionV2::DynContainerAt {
                    op: DynContainerOp::MakeDict,
                    arity: 0,
                    source: self.sp(),
                });
                self.t_store(kw);
                let inst = self.emit_py_call(cls, args, kw);
                let r = self.emit_helper_call("__utiny_raise", &[inst]);
                self.temp_free(r);
                self.temp_free(inst);
                self.temp_free(cls);
                self.temp_free(args);
                self.temp_free(kw);
                self.temp_free(m);
                self.fb.jump(ok_blk);
                self.fb.switch_to(ok_blk);
            }
            StmtKind::Import(aliases) => self.emit_import(aliases),
            StmtKind::ImportFrom {
                level,
                module,
                names,
            } => self.emit_import_from(*level, module.as_deref(), names),
            StmtKind::Global(_) | StmtKind::Nonlocal(_) => {}
            StmtKind::Delete(targets) => self.emit_delete(targets),
        }
    }
}

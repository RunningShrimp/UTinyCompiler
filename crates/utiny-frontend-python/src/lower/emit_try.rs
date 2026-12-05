use super::*;

impl<'a> FnCtx<'a> {
    pub(super) fn emit_try(
        &mut self,
        body: &'a [Stmt],
        handlers: &'a [super::super::ast::ExceptHandler],
        orelse: &'a [Stmt],
        finalbody: &'a [Stmt],
    ) {
        // Inside a generator, a `try` region that spans a `yield` cannot use VM exception
        // handlers (suspension destroys the frame and its handler stack, so the resume
        // path would underflow). Fall back to linear lowering: body runs without a VM
        // handler, `else`/`finally` execute on the normal path; exceptions propagate.
        let spans_yield = self.gstate.is_some()
            && (stmts_contain_yield(body)
                || stmts_contain_yield(orelse)
                || stmts_contain_yield(finalbody)
                || handlers.iter().any(|h| stmts_contain_yield(&h.body)));
        if spans_yield {
            self.emit_stmts(body);
            self.emit_stmts(orelse);
            self.emit_stmts(finalbody);
            return;
        }
        let has_finally = !finalbody.is_empty();
        let catch_blk = self.fb.new_block();
        let end_blk = self.fb.new_block();
        self.fb.emit(InstructionV2::TryPush {
            catch_block: catch_blk,
            exc_ty: self.packet_ty,
        });
        if has_finally {
            self.finally_stack.push(finalbody);
        }
        self.emit_stmts(body);
        self.fb.emit(InstructionV2::TryPop);
        self.emit_stmts(orelse);
        if has_finally {
            self.emit_stmts(finalbody);
            self.finally_stack.pop();
        }
        self.fb.jump(end_blk);
        // Catch path
        self.fb.switch_to(catch_blk);
        let catch2_blk = if has_finally {
            let b = self.fb.new_block();
            self.fb.emit(InstructionV2::TryPush {
                catch_block: b,
                exc_ty: self.packet_ty,
            });
            Some(b)
        } else {
            None
        };
        let exc = self.temp_alloc();
        self.fb.emit(InstructionV2::CatchValue {
            exc_ty: self.packet_ty,
        });
        self.fb.emit(InstructionV2::ProjectField {
            ty: self.packet_ty,
            field_idx: 0,
        });
        self.t_store(exc);
        let after_handlers = self.fb.new_block();
        let rethrow_blk = self.fb.new_block();
        for h in handlers {
            let next_blk = self.fb.new_block();
            match &h.typ {
                None => {
                    // Bare except: matches everything.
                    self.emit_except_binding(h, exc);
                    self.emit_stmts(&h.body);
                    self.emit_except_cleanup(h);
                    self.fb.jump(after_handlers);
                    self.fb.switch_to(next_blk);
                }
                Some(typ) => {
                    let match_blk = self.fb.new_block();
                    let cls = self.emit_expr(typ);
                    let m = self.emit_helper_call("__utiny_isinstance", &[exc, cls]);
                    let b = self.emit_truthy_local(m);
                    self.temp_free(m);
                    self.temp_free(cls);
                    self.fb.emit(InstructionV2::LoadLocal(b));
                    self.fb.branch(match_blk, next_blk);
                    self.fb.switch_to(match_blk);
                    self.emit_except_binding(h, exc);
                    self.emit_stmts(&h.body);
                    self.emit_except_cleanup(h);
                    self.fb.jump(after_handlers);
                    self.fb.switch_to(next_blk);
                }
            }
        }
        self.fb.jump(rethrow_blk);
        self.fb.switch_to(after_handlers);
        if has_finally {
            self.fb.emit(InstructionV2::TryPop);
            self.emit_stmts(finalbody);
        }
        self.fb.jump(end_blk);
        // No handler matched: finally, then rethrow.
        self.fb.switch_to(rethrow_blk);
        if has_finally {
            self.emit_stmts(finalbody);
        }
        self.fb.emit(InstructionV2::RethrowAt { source: self.sp() });
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        self.fb.ret(1);
        // Exception raised while handling: finally, then propagate.
        if let Some(b2) = catch2_blk {
            self.fb.switch_to(b2);
            self.emit_stmts(finalbody);
            self.fb.emit(InstructionV2::RethrowAt { source: self.sp() });
            self.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Null,
            });
            self.fb.ret(1);
        }
        self.fb.switch_to(end_blk);
        self.temp_free(exc);
    }

    fn emit_except_binding(&mut self, h: &'a super::super::ast::ExceptHandler, exc: Temp) {
        if let Some((name, _)) = &h.name {
            self.emit_name_store(name, exc);
        }
    }

    /// Emits the StopIteration check for iteration protocol handlers: fast IR class-id
    /// comparison (covers the built-in StopIteration and keeps `__utiny_isinstance` off
    /// the loop-exhaustion path, which would otherwise recurse through its own iteration).
    pub(super) fn emit_stop_iteration_check(
        &mut self,
        exc: Temp,
        matched_blk: usize,
        other_blk: usize,
    ) {
        let cls = self.emit_builtin_fetch("StopIteration");
        let slow_blk = self.fb.new_block();
        // Fast path: ObjClassId(exc) == CID_STOP_ITERATION (10) -> matched.
        self.t_load(exc);
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjClassId,
            arity: 1,
            source: self.sp(),
        });
        self.fb.emit(InstructionV2::ConstInt {
            ty: self.types.i64_ty,
            bits: 10,
        });
        self.fb.emit(InstructionV2::CompareAt {
            ty: self.types.i64_ty,
            op: CompareOpV2::Eq,
            source: self.sp(),
        });
        self.fb.branch(matched_blk, slow_blk);
        self.fb.switch_to(slow_blk);
        let m = self.emit_helper_call("__utiny_isinstance", &[exc, cls]);
        let b = self.emit_truthy_local(m);
        self.temp_free(m);
        self.temp_free(cls);
        self.fb.emit(InstructionV2::LoadLocal(b));
        self.fb.branch(matched_blk, other_blk);
    }

    fn emit_except_cleanup(&mut self, h: &'a super::super::ast::ExceptHandler) {
        // CPython deletes the bound exception name at handler exit.
        if let Some((name, _)) = &h.name {
            let v = self.null_const();
            self.emit_name_store(name, v);
            self.temp_free(v);
        }
    }

    pub(super) fn emit_assign_target(&mut self, target: &'a Expr, value: Temp) {
        match &target.kind {
            ExprKind::Name(n) => {
                self.emit_name_store(n, value);
            }
            ExprKind::Attribute {
                value: obj, attr, ..
            } => {
                let o = self.emit_expr(obj);
                let name = self.str_const(attr);
                let r = self.emit_fast_call("__ut_fast_setattr", &[o, name, value]);
                self.temp_free(r);
                self.temp_free(name);
                self.temp_free(o);
            }
            ExprKind::Subscript { value: obj, slice } => {
                let o = self.emit_expr(obj);
                let key = self.emit_subscript_key(slice);
                let r = self.emit_fast_call("__ut_fast_setitem", &[o, key, value]);
                self.temp_free(r);
                self.temp_free(key);
                self.temp_free(o);
            }
            ExprKind::Tuple(elts) | ExprKind::List(elts) => {
                let n_star = elts
                    .iter()
                    .filter(|e| matches!(e.kind, ExprKind::Starred(_)))
                    .count();
                let has_star = n_star > 0;
                let star_pos = elts
                    .iter()
                    .position(|e| matches!(e.kind, ExprKind::Starred(_)))
                    .unwrap_or(usize::MAX);
                let before = if has_star { star_pos } else { elts.len() };
                let after = if has_star {
                    elts.len() - star_pos - 1
                } else {
                    0
                };
                let b = self.int_const(before as i64);
                let hs = self.bool_const(has_star);
                let a = self.int_const(after as i64);
                let unpacked = self.emit_helper_call("__py_unpack", &[value, b, hs, a]);
                self.temp_free(b);
                self.temp_free(hs);
                self.temp_free(a);
                for (i, elt) in elts.iter().enumerate() {
                    let item = self.temp_alloc();
                    self.t_load(unpacked);
                    self.fb.emit(InstructionV2::DynConst {
                        lit: DynLiteral::BigInt(i.to_string()),
                    });
                    self.fb.emit(InstructionV2::DynBinaryAt {
                        op: DynBinaryOp::GetItem,
                        source: self.sp(),
                    });
                    self.t_store(item);
                    match &elt.kind {
                        ExprKind::Starred(inner) => self.emit_assign_target(inner, item),
                        _ => self.emit_assign_target(elt, item),
                    }
                    self.temp_free(item);
                }
                self.temp_free(unpacked);
            }
            ExprKind::Starred(inner) => {
                self.emit_assign_target(inner, value);
            }
            _ => {}
        }
    }
}

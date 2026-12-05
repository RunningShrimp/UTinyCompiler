use super::*;

impl<'a> FnCtx<'a> {
    pub(super) fn emit_for_loop(
        &mut self,
        target: &'a Expr,
        iter: &'a Expr,
        body: &'a [Stmt],
        orelse: &'a [Stmt],
    ) {
        let it_val = self.emit_expr(iter);
        let it = self.emit_helper_call("__utiny_iter", &[it_val]);
        self.temp_free(it_val);
        // Fast path: materialized sequence iterators (cid 31) iterate exception-free via
        // `__py_seq_next`; generators/custom iterators use the StopIteration protocol.
        let seq_loop = self.fb.new_block();
        let exc_loop = self.fb.new_block();
        let end_blk = self.fb.new_block();
        self.t_load(it);
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjClassId,
            arity: 1,
            source: self.sp(),
        });
        self.fb.emit(InstructionV2::ConstInt {
            ty: self.types.i64_ty,
            bits: 31,
        });
        self.fb.emit(InstructionV2::CompareAt {
            ty: self.types.i64_ty,
            op: CompareOpV2::Eq,
            source: self.sp(),
        });
        self.fb.branch(seq_loop, exc_loop);
        self.fb.switch_to(seq_loop);
        self.emit_seq_for_loop(target, body, orelse, it, end_blk);
        self.fb.switch_to(exc_loop);
        self.emit_exc_for_loop(target, body, orelse, it, end_blk);
        self.fb.switch_to(end_blk);
        self.temp_free(it);
    }

    fn emit_seq_for_loop(
        &mut self,
        target: &'a Expr,
        body: &'a [Stmt],
        orelse: &'a [Stmt],
        it: Temp,
        end_blk: usize,
    ) {
        let loop_blk = self.fb.new_block();
        let body_blk = self.fb.new_block();
        let else_blk = self.fb.new_block();
        self.fb.jump(loop_blk);
        self.fb.switch_to(loop_blk);
        let v = self.emit_helper_call("__py_seq_next", &[it]);
        let missing = self.emit_builtin_fetch("_MISSING");
        self.t_load(v);
        self.t_load(missing);
        self.fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Is,
            source: self.sp(),
        });
        self.temp_free(missing);
        self.fb.branch(else_blk, body_blk);
        self.fb.switch_to(body_blk);
        self.emit_assign_target(target, v);
        self.temp_free(v);
        let fdepth = self.finally_stack.len();
        self.loop_stack.push((end_blk, loop_blk, fdepth));
        self.emit_stmts(body);
        self.loop_stack.pop();
        self.fb.jump(loop_blk);
        self.fb.switch_to(else_blk);
        self.emit_stmts(orelse);
        self.fb.jump(end_blk);
    }

    fn emit_exc_for_loop(
        &mut self,
        target: &'a Expr,
        body: &'a [Stmt],
        orelse: &'a [Stmt],
        it: Temp,
        end_blk: usize,
    ) {
        let loop_blk = self.fb.new_block();
        let exc_blk = self.fb.new_block();
        let else_blk = self.fb.new_block();
        let rethrow_blk = self.fb.new_block();
        self.fb.jump(loop_blk);
        self.fb.switch_to(loop_blk);
        self.fb.emit(InstructionV2::TryPush {
            catch_block: exc_blk,
            exc_ty: self.packet_ty,
        });
        let v = self.emit_helper_call("__utiny_next", &[it]);
        self.fb.emit(InstructionV2::TryPop);
        self.emit_assign_target(target, v);
        self.temp_free(v);
        let fdepth = self.finally_stack.len();
        self.loop_stack.push((end_blk, loop_blk, fdepth));
        self.emit_stmts(body);
        self.loop_stack.pop();
        self.fb.jump(loop_blk);
        // Exception dispatch: StopIteration -> else, anything else -> rethrow.
        self.fb.switch_to(exc_blk);
        let exc = self.temp_alloc();
        self.fb.emit(InstructionV2::CatchValue {
            exc_ty: self.packet_ty,
        });
        self.fb.emit(InstructionV2::ProjectField {
            ty: self.packet_ty,
            field_idx: 0,
        });
        self.t_store(exc);
        self.emit_stop_iteration_check(exc, else_blk, rethrow_blk);
        self.temp_free(exc);
        self.fb.switch_to(rethrow_blk);
        self.fb.emit(InstructionV2::RethrowAt { source: self.sp() });
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        self.fb.ret(1);
        self.fb.switch_to(else_blk);
        self.emit_stmts(orelse);
        self.fb.jump(end_blk);
    }

    pub(super) fn emit_with(&mut self, items: &'a [super::super::ast::WithItem], body: &'a [Stmt]) {
        if items.is_empty() {
            self.emit_stmts(body);
            return;
        }
        let item = &items[0];
        let mgr = self.emit_expr(&item.context_expr);
        let exit_name = self.str_const("__exit__");
        let exit_fn = self.emit_helper_call("__utiny_getattr", &[mgr, exit_name]);
        self.temp_free(exit_name);
        let enter_name = self.str_const("__enter__");
        let enter_fn = self.emit_helper_call("__utiny_getattr", &[mgr, enter_name]);
        self.temp_free(enter_name);
        let empty_args = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(empty_args);
        let empty_kw = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeDict,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(empty_kw);
        let entered = self.emit_py_call(enter_fn, empty_args, empty_kw);
        self.temp_free(enter_fn);
        if let Some(vars) = &item.optional_vars {
            self.emit_assign_target(vars, entered);
        }
        self.temp_free(entered);
        // try: body / except: exit(...) maybe suppress
        let catch_blk = self.fb.new_block();
        let suppress_blk = self.fb.new_block();
        let rethrow_blk = self.fb.new_block();
        let end_blk = self.fb.new_block();
        self.fb.emit(InstructionV2::TryPush {
            catch_block: catch_blk,
            exc_ty: self.packet_ty,
        });
        self.emit_with(&items[1..], body);
        self.fb.emit(InstructionV2::TryPop);
        // Normal exit: __exit__(None, None, None)
        let none1 = self.null_const();
        let none2 = self.null_const();
        let none3 = self.null_const();
        let exit_args = self.temp_alloc();
        self.t_load(none1);
        self.t_load(none2);
        self.t_load(none3);
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: 3,
            source: self.sp(),
        });
        self.t_store(exit_args);
        let r = self.emit_py_call(exit_fn, exit_args, empty_kw);
        self.temp_free(r);
        self.temp_free(exit_args);
        self.temp_free(none1);
        self.temp_free(none2);
        self.temp_free(none3);
        self.fb.jump(end_blk);
        // Exception path
        self.fb.switch_to(catch_blk);
        let exc = self.temp_alloc();
        self.fb.emit(InstructionV2::CatchValue {
            exc_ty: self.packet_ty,
        });
        self.fb.emit(InstructionV2::ProjectField {
            ty: self.packet_ty,
            field_idx: 0,
        });
        self.t_store(exc);
        let exc_cls = self.emit_helper_call("__utiny_type_of", &[exc]);
        let arg_list = self.temp_alloc();
        self.t_load(exc_cls);
        self.t_load(exc);
        let tb_null = self.null_const();
        self.t_load(tb_null);
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: 3,
            source: self.sp(),
        });
        self.t_store(arg_list);
        let kw = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeDict,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(kw);
        let suppress = self.emit_py_call(exit_fn, arg_list, kw);
        let b = self.emit_truthy_local(suppress);
        self.fb.emit(InstructionV2::LoadLocal(b));
        self.fb.branch(suppress_blk, rethrow_blk);
        self.fb.switch_to(suppress_blk);
        self.fb.jump(end_blk);
        self.fb.switch_to(rethrow_blk);
        self.fb.emit(InstructionV2::RethrowAt { source: self.sp() });
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        self.fb.ret(1);
        self.fb.switch_to(end_blk);
        self.temp_free(tb_null);
        self.temp_free(arg_list);
        self.temp_free(kw);
        self.temp_free(suppress);
        self.temp_free(exc_cls);
        self.temp_free(exc);
        self.temp_free(empty_args);
        self.temp_free(empty_kw);
        self.temp_free(exit_fn);
        self.temp_free(mgr);
    }
}

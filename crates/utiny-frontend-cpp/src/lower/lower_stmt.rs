use super::*;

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
            CheckedStmt::Block(stmts, _) => {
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
            CheckedStmt::VarDecl(vd) => {
                let pt = self.ptr_ty(&vd.ty);
                let slot = fb.alloc_local(pt);
                fb.emit(InstructionV2::Local(slot, pt));
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: pt,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::StoreLocal(slot));
                // Initializer
                match &vd.init {
                    Some(CheckedVarInit::Expr(e)) => {
                        let tmp = self.stash_expr(fb, e, bag);
                        fb.emit(InstructionV2::LoadLocal(slot));
                        fb.emit(InstructionV2::LoadLocal(tmp));
                        fb.emit(InstructionV2::StorePtrAt {
                            ptr_ty: pt,
                            volatile: false,
                            atomic: false,
                            source: self.sp(),
                        });
                    }
                    Some(CheckedVarInit::CtorCall {
                        class_name,
                        ctor_mangled,
                        args,
                    }) => {
                        let mut arg_exprs: Vec<CheckedExpr> = Vec::new();
                        for a in args {
                            arg_exprs.push(a.clone());
                        }
                        // Stack: receiver first, then args
                        fb.emit(InstructionV2::LoadLocal(slot));
                        if let Some(cm) = ctor_mangled {
                            self.lower_call_args(fb, cm, &arg_exprs, bag);
                        }
                        if let Some(cm) = ctor_mangled {
                            match self.call_target(cm) {
                                CallTarget::Direct(idx) => {
                                    fb.emit(InstructionV2::CallDirect { function: idx })
                                }
                                CallTarget::Extern(idx) => {
                                    fb.emit(InstructionV2::CallExtern { import_idx: idx })
                                }
                            }
                        } else if arg_exprs.len() == 1 {
                            // No ctor selected (e.g. string_view from string):
                            // store the single argument into the object cell.
                            self.lower_expr(fb, &arg_exprs[0], bag);
                            fb.emit(InstructionV2::StorePtrAt {
                                ptr_ty: pt,
                                volatile: false,
                                atomic: false,
                                source: self.sp(),
                            });
                        } else if let Some(ci) = self.unit.classes.get(class_name).cloned() {
                            // Aggregate/default init: zero the object, then vptr setup
                            let _ = ci;
                            self.emit_vptr_setup_for_var(fb, class_name, slot);
                        }
                    }
                    Some(CheckedVarInit::Aggregate(elems)) => {
                        // Struct aggregate: per-field store (array fields get
                        // element-wise stores; arrays are never stack values).
                        // std::array lowers to a plain IR array: element-wise.
                        let struct_ci = match &vd.ty {
                            CppType::Class(cn) => self
                                .unit
                                .classes
                                .get(cn)
                                .filter(|ci| !matches!(ci.stl_kind, Some(StlKind::Array(_, _))))
                                .cloned(),
                            _ => None,
                        };
                        if let Some(ci) = struct_ci {
                            let struct_ptr = pt;
                            for (i, e) in elems.iter().enumerate() {
                                let Some(f) = ci.fields.get(i) else { break };
                                let fty_ir = self.ty(&f.ty);
                                let fptr = self.table.intern(TypeKind::Pointer {
                                    target: fty_ir,
                                    qualifiers: Qualifiers::default(),
                                    allow_arithmetic: true,
                                });
                                if let CheckedExprKind::InitList(inner) = &e.kind {
                                    // Array field: element-wise store
                                    if let CppType::Array { elem, .. } = &f.ty {
                                        let elem_ir = self.ty(elem);
                                        let ep = self.table.intern(TypeKind::Pointer {
                                            target: elem_ir,
                                            qualifiers: Qualifiers::default(),
                                            allow_arithmetic: true,
                                        });
                                        let i64t = self.table.i64_id();
                                        for (j, el) in inner.iter().enumerate() {
                                            fb.emit(InstructionV2::LoadLocal(slot));
                                            fb.emit(InstructionV2::FieldPtr {
                                                ptr_ty: struct_ptr,
                                                field_idx: f.field_idx,
                                                out_ptr_ty: fptr,
                                            });
                                            // Decay ptr-to-array to ptr-to-elem
                                            fb.emit(InstructionV2::CastAt {
                                                from: fptr,
                                                to: ep,
                                                mode: CastMode::PtrToPtr,
                                                source: self.sp(),
                                            });
                                            fb.emit(InstructionV2::ConstInt {
                                                ty: i64t,
                                                bits: j as u64,
                                            });
                                            fb.emit(InstructionV2::PtrAddAt {
                                                ptr_ty: ep,
                                                source: self.sp(),
                                            });
                                            self.lower_expr(fb, el, bag);
                                            fb.emit(InstructionV2::StorePtrAt {
                                                ptr_ty: ep,
                                                volatile: false,
                                                atomic: false,
                                                source: self.sp(),
                                            });
                                        }
                                        continue;
                                    }
                                }
                                fb.emit(InstructionV2::LoadLocal(slot));
                                fb.emit(InstructionV2::FieldPtr {
                                    ptr_ty: struct_ptr,
                                    field_idx: f.field_idx,
                                    out_ptr_ty: fptr,
                                });
                                self.lower_expr(fb, e, bag);
                                fb.emit(InstructionV2::StorePtrAt {
                                    ptr_ty: fptr,
                                    volatile: false,
                                    atomic: false,
                                    source: self.sp(),
                                });
                            }
                        } else {
                            // C array / std::array aggregate init: element-wise
                            // store (decay ptr-to-array to ptr-to-elem first).
                            for (i, e) in elems.iter().enumerate() {
                                let elem_ty = self.ty(&e.ty);
                                let elem_ptr = self.table.intern(TypeKind::Pointer {
                                    target: elem_ty,
                                    qualifiers: Qualifiers::default(),
                                    allow_arithmetic: true,
                                });
                                let i64t = self.table.i64_id();
                                fb.emit(InstructionV2::LoadLocal(slot));
                                fb.emit(InstructionV2::CastAt {
                                    from: pt,
                                    to: elem_ptr,
                                    mode: CastMode::PtrToPtr,
                                    source: self.sp(),
                                });
                                fb.emit(InstructionV2::ConstInt {
                                    ty: i64t,
                                    bits: i as u64,
                                });
                                fb.emit(InstructionV2::PtrAddAt {
                                    ptr_ty: elem_ptr,
                                    source: self.sp(),
                                });
                                self.lower_expr(fb, e, bag);
                                fb.emit(InstructionV2::StorePtrAt {
                                    ptr_ty: elem_ptr,
                                    volatile: false,
                                    atomic: false,
                                    source: self.sp(),
                                });
                            }
                        }
                    }
                    None => {
                        // Default init for class types: call default ctor if any
                        if let CppType::Class(cn) = &vd.ty {
                            // STL value types need real default values (nil
                            // maps/slices would fault on first use).
                            let stl = self.unit.classes.get(cn).and_then(|ci| ci.stl_kind.clone());
                            let mut stl_initialized = false;
                            match &stl {
                                Some(StlKind::Map(k, v)) | Some(StlKind::UnorderedMap(k, v)) => {
                                    let kt = self.ty(k);
                                    let vt = self.ty(v);
                                    let map_ty =
                                        self.table.intern(TypeKind::Map { key: kt, value: vt });
                                    fb.emit(InstructionV2::LoadLocal(slot));
                                    fb.emit(InstructionV2::MapMake { map_ty });
                                    stl_initialized = true;
                                }
                                Some(StlKind::Vector(elem)) => {
                                    let et = self.ty(elem);
                                    let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                                    let i64t = self.table.i64_id();
                                    fb.emit(InstructionV2::LoadLocal(slot));
                                    fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
                                    fb.emit(InstructionV2::SliceMakeAt {
                                        slice_ty,
                                        has_cap: false,
                                        source: self.sp(),
                                    });
                                    stl_initialized = true;
                                }
                                Some(StlKind::String) | Some(StlKind::StringView) => {
                                    fb.emit(InstructionV2::LoadLocal(slot));
                                    fb.emit(InstructionV2::ConstString(Vec::new()));
                                    stl_initialized = true;
                                }
                                Some(StlKind::Optional(_)) => {
                                    let opt_ty = self.class_ty(cn);
                                    fb.emit(InstructionV2::LoadLocal(slot));
                                    fb.emit(InstructionV2::MakeTaggedEnum {
                                        ty: opt_ty,
                                        variant_idx: 0,
                                    });
                                    stl_initialized = true;
                                }
                                _ => {}
                            }
                            if stl_initialized {
                                fb.emit(InstructionV2::StorePtrAt {
                                    ptr_ty: pt,
                                    volatile: false,
                                    atomic: false,
                                    source: self.sp(),
                                });
                            } else {
                                let ctor = self.default_ctor(cn);
                                if let Some(cm) = ctor {
                                    fb.emit(InstructionV2::LoadLocal(slot));
                                    match self.call_target(&cm) {
                                        CallTarget::Direct(idx) => {
                                            fb.emit(InstructionV2::CallDirect { function: idx })
                                        }
                                        CallTarget::Extern(idx) => {
                                            fb.emit(InstructionV2::CallExtern { import_idx: idx })
                                        }
                                    }
                                }
                                self.emit_vptr_setup_for_var(fb, cn, slot);
                            }
                        }
                    }
                }
                fb.declare(&vd.name, slot, &vd.ty);
                // RAII cleanup registration
                if let Some(dm) = &vd.dtor_mangled {
                    let thunk = self.cleanup_thunk(dm, &vd.ty);
                    fb.emit(InstructionV2::LoadLocal(slot));
                    let env_ty = pt;
                    let thunk_fn_ty = self.table.intern(TypeKind::Func {
                        params: vec![],
                        results: vec![],
                        is_closure: true,
                    });
                    fb.emit(InstructionV2::MakeClosure {
                        func_ty: thunk_fn_ty,
                        function: thunk,
                        env_ptr_ty: Some(env_ty),
                    });
                    fb.emit(InstructionV2::CleanupPush {
                        func_ty: thunk_fn_ty,
                    });
                }
            }
            CheckedStmt::Expr(e, _) => {
                self.lower_expr(fb, e, bag);
                self.drop_expr_result(fb, e);
            }
            CheckedStmt::Return(e, _) => {
                if let Some(re) = e {
                    let ret_ref = fb.ret_ty.is_ref();
                    let is_class_lvalue = matches!(re.ty.strip_ref(), CppType::Class(_))
                        && re.cat == ValueCat::LValue;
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
            CheckedStmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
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
            CheckedStmt::While { cond, body, .. } => {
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
            CheckedStmt::DoWhile { body, cond, .. } => {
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
            CheckedStmt::For {
                init,
                cond,
                step,
                body,
                ..
            } => {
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
            CheckedStmt::Switch { cond, cases, .. } => {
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
            CheckedStmt::Break(_) => {
                if let Some(lc) = fb.loop_stack.last() {
                    let (t, base) = (lc.break_target, lc.scope_base);
                    let n = fb.scope_depth.saturating_sub(base);
                    self.emit_scope_exits(fb, n);
                    fb.seal(TerminatorV2::Jump { target: t });
                }
            }
            CheckedStmt::Continue(_) => {
                if let Some(lc) = fb.loop_stack.last() {
                    let (t, base) = (lc.continue_target, lc.scope_base);
                    let n = fb.scope_depth.saturating_sub(base);
                    self.emit_scope_exits(fb, n);
                    fb.seal(TerminatorV2::Jump { target: t });
                }
            }
            CheckedStmt::Try {
                try_body, catches, ..
            } => {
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
            CheckedStmt::Throw { expr, .. } => match expr {
                Some(e) => {
                    self.emit_throw(fb, e, bag);
                }
                None => {
                    fb.emit(InstructionV2::RethrowAt { source: self.sp() });
                }
            },
            CheckedStmt::Empty => {}
        }
    }
}

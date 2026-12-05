use super::*;

impl<'a> FnCtx<'a> {
    /// Calls an arbitrary callable with prebuilt args list and kwargs dict (fast path for fns).
    pub(super) fn emit_py_call(&mut self, f: Temp, args_t: Temp, kw_t: Temp) -> Temp {
        let res = self.temp_alloc();
        let blk_fast = self.fb.new_block();
        let blk_slow = self.fb.new_block();
        let blk_end = self.fb.new_block();
        self.t_load(f);
        self.fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: self.sp(),
        });
        self.fb.emit(InstructionV2::ConstInt {
            ty: self.types.i32_ty,
            bits: 12,
        });
        self.fb.emit(InstructionV2::CompareAt {
            ty: self.types.i32_ty,
            op: CompareOpV2::Eq,
            source: self.sp(),
        });
        self.fb.branch(blk_fast, blk_slow);
        self.fb.switch_to(blk_fast);
        self.t_load(f);
        self.t_load(args_t);
        self.t_load(kw_t);
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::CallDyn,
            arity: 2,
            source: self.sp(),
        });
        self.t_store(res);
        self.fb.jump(blk_end);
        self.fb.switch_to(blk_slow);
        let helper_args = self.temp_alloc();
        self.t_load(f);
        self.t_load(args_t);
        self.t_load(kw_t);
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: 3,
            source: self.sp(),
        });
        self.t_store(helper_args);
        let empty_kw = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeDict,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(empty_kw);
        let hf = self.emit_builtin_fetch("__utiny_call");
        self.t_load(hf);
        self.t_load(helper_args);
        self.t_load(empty_kw);
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::CallDyn,
            arity: 2,
            source: self.sp(),
        });
        self.t_store(res);
        self.temp_free(helper_args);
        self.temp_free(empty_kw);
        self.temp_free(hf);
        self.fb.jump(blk_end);
        self.fb.switch_to(blk_end);
        res
    }

    /// Truthy-tests a DynValue temp into a fresh bool-typed local (fast inline for non-objects).
    pub(super) fn emit_truthy_local(&mut self, t: Temp) -> usize {
        let out = self.fb.alloc_local(self.types.bool_ty);
        let blk_obj = self.fb.new_block();
        let blk_prim = self.fb.new_block();
        let blk_end = self.fb.new_block();
        self.t_load(t);
        self.fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: self.sp(),
        });
        self.fb.emit(InstructionV2::ConstInt {
            ty: self.types.i32_ty,
            bits: 11,
        });
        self.fb.emit(InstructionV2::CompareAt {
            ty: self.types.i32_ty,
            op: CompareOpV2::Eq,
            source: self.sp(),
        });
        self.fb.branch(blk_obj, blk_prim);
        self.fb.switch_to(blk_prim);
        self.t_load(t);
        self.fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::Truthy,
            source: self.sp(),
        });
        self.fb.emit(InstructionV2::StoreLocal(out));
        self.fb.jump(blk_end);
        self.fb.switch_to(blk_obj);
        let res = self.emit_helper_call("__utiny_truthy", &[t]);
        self.t_load(res);
        self.fb.emit(InstructionV2::DynUnboxAt {
            to_ty: self.types.bool_ty,
            source: self.sp(),
        });
        self.fb.emit(InstructionV2::StoreLocal(out));
        self.temp_free(res);
        self.fb.jump(blk_end);
        self.fb.switch_to(blk_end);
        out
    }

    pub(super) fn emit_name_read(&mut self, name: &str) -> Temp {
        if let Some(ns) = self.class_mode {
            // Class namespace first, then the ENCLOSING function's cells (CPython class
            // bodies read closure variables), then module globals/builtins.
            if let Some(&slot) = self.cell_index.get(name) {
                if !self.globals.contains(name) {
                    let res = self.temp_alloc();
                    let blk_get = self.fb.new_block();
                    let blk_cell = self.fb.new_block();
                    let blk_end = self.fb.new_block();
                    self.fb.emit(InstructionV2::DynConst {
                        lit: DynLiteral::Str(name.as_bytes().to_vec()),
                    });
                    self.t_load(ns);
                    self.fb.emit(InstructionV2::DynBinaryAt {
                        op: DynBinaryOp::Contains,
                        source: self.sp(),
                    });
                    self.fb.branch(blk_get, blk_cell);
                    self.fb.switch_to(blk_get);
                    self.t_load(ns);
                    self.fb.emit(InstructionV2::DynConst {
                        lit: DynLiteral::Str(name.as_bytes().to_vec()),
                    });
                    self.fb.emit(InstructionV2::DynBinaryAt {
                        op: DynBinaryOp::GetItem,
                        source: self.sp(),
                    });
                    self.t_store(res);
                    self.fb.jump(blk_end);
                    self.fb.switch_to(blk_cell);
                    self.emit_cell_read(slot);
                    self.t_store(res);
                    self.fb.jump(blk_end);
                    self.fb.switch_to(blk_end);
                    return res;
                }
            }
            let res = self.temp_alloc();
            let blk_get = self.fb.new_block();
            let blk_glob = self.fb.new_block();
            let blk_end = self.fb.new_block();
            self.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Str(name.as_bytes().to_vec()),
            });
            self.t_load(ns);
            self.fb.emit(InstructionV2::DynBinaryAt {
                op: DynBinaryOp::Contains,
                source: self.sp(),
            });
            self.fb.branch(blk_get, blk_glob);
            self.fb.switch_to(blk_get);
            self.t_load(ns);
            self.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Str(name.as_bytes().to_vec()),
            });
            self.fb.emit(InstructionV2::DynBinaryAt {
                op: DynBinaryOp::GetItem,
                source: self.sp(),
            });
            self.t_store(res);
            self.fb.jump(blk_end);
            self.fb.switch_to(blk_glob);
            let g = self.emit_global_read(name);
            self.t_load(g);
            self.t_store(res);
            self.temp_free(g);
            self.fb.jump(blk_end);
            self.fb.switch_to(blk_end);
            return res;
        }
        if let Some(&slot) = self.cell_index.get(name) {
            if !self.globals.contains(name) {
                let t = self.temp_alloc();
                self.emit_cell_read(slot);
                self.t_store(t);
                return t;
            }
        }
        self.emit_global_read(name)
    }

    pub(super) fn emit_name_store(&mut self, name: &str, value: Temp) {
        if let Some(ns) = self.class_mode {
            self.t_load(ns);
            self.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Str(name.as_bytes().to_vec()),
            });
            self.t_load(value);
            self.fb.emit(InstructionV2::DynContainerAt {
                op: DynContainerOp::SetItem,
                arity: 3,
                source: self.sp(),
            });
            return;
        }
        if let Some(&slot) = self.cell_index.get(name) {
            if !self.globals.contains(name) {
                self.t_load(value);
                self.emit_cell_write_from_stack(slot);
                return;
            }
        }
        // Module or declared-global store: setattr on the module object.
        self.emit_cell_read(0);
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(name.as_bytes().to_vec()),
        });
        self.t_load(value);
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjSetAttr,
            arity: 3,
            source: self.sp(),
        });
    }

    // ========================================================================
    // Statement lowering
    // ========================================================================
    pub(super) fn emit_stmts(&mut self, stmts: &'a [Stmt]) {
        for s in stmts {
            self.emit_stmt(s);
        }
    }

    pub(super) fn emit_pending_finallies(&mut self, from_depth: usize) {
        let suites: Vec<&'a [Stmt]> = self.finally_stack[from_depth..].to_vec();
        for suite in suites.into_iter().rev() {
            self.emit_stmts(suite);
        }
    }
}

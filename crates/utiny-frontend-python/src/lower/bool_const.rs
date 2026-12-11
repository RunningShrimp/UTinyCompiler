use super::*;
use crate::runtime::CID_NAME_ERROR;

impl<'a> FnCtx<'a> {
    pub(super) fn bool_const(&mut self, b: bool) -> Temp {
        let t = self.temp_alloc();
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Bool(b),
        });
        self.t_store(t);
        t
    }

    pub(super) fn temp_alloc(&mut self) -> Temp {
        let n_cells = self.env_n_cells;
        if let Some(g) = &mut self.gstate {
            if let Some(slot) = g.temp_free.pop() {
                return Temp::Cell(slot);
            }
            if g.temp_next < n_cells {
                let slot = g.temp_next;
                g.temp_next += 1;
                return Temp::Cell(slot);
            }
            // Pool exhausted: recycle the pool base deterministically (temps never nest this deep).
            return Temp::Cell(n_cells - GEN_TEMP_CELLS);
        }
        Temp::Ir(self.fb.alloc_dyn_temp())
    }

    pub(super) fn temp_free(&mut self, t: Temp) {
        match t {
            Temp::Ir(slot) => self.fb.free_dyn_temp(slot),
            Temp::Cell(slot) => {
                if let Some(g) = &mut self.gstate {
                    g.temp_free.push(slot);
                }
            }
        }
    }

    pub(super) fn t_load(&mut self, t: Temp) {
        match t {
            Temp::Ir(slot) => self.fb.emit(InstructionV2::LoadLocal(slot)),
            Temp::Cell(slot) => self.emit_cell_read(slot),
        }
    }

    pub(super) fn t_store(&mut self, t: Temp) {
        match t {
            Temp::Ir(slot) => self.fb.emit(InstructionV2::StoreLocal(slot)),
            Temp::Cell(slot) => self.emit_cell_write_from_stack(slot),
        }
    }

    /// Pushes the value of env cell `slot` (a DynValue) onto the stack.
    pub(super) fn emit_cell_read(&mut self, slot: usize) {
        self.fb.emit(InstructionV2::LoadLocal(self.env_local));
        self.fb.emit(InstructionV2::FieldPtr {
            ptr_ty: self.env_ptr_ty,
            field_idx: slot,
            out_ptr_ty: self.ptr_ptr_dyn,
        });
        self.fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: self.ptr_ptr_dyn,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        self.fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: self.types.ptr_dyn_ty,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
    }

    /// Pops a DynValue from the stack and stores it into env cell `slot`.
    pub(super) fn emit_cell_write_from_stack(&mut self, slot: usize) {
        let tmp = self.fb.alloc_dyn_temp();
        self.fb.emit(InstructionV2::StoreLocal(tmp));
        self.fb.emit(InstructionV2::LoadLocal(self.env_local));
        self.fb.emit(InstructionV2::FieldPtr {
            ptr_ty: self.env_ptr_ty,
            field_idx: slot,
            out_ptr_ty: self.ptr_ptr_dyn,
        });
        self.fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: self.ptr_ptr_dyn,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        self.fb.emit(InstructionV2::LoadLocal(tmp));
        self.fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: self.types.ptr_dyn_ty,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        self.fb.free_dyn_temp(tmp);
    }

    /// Creates a fresh heap cell holding the value currently on the stack;
    /// returns the IR local slot holding the cell pointer.
    pub(super) fn emit_new_cell_from_stack(&mut self) -> usize {
        let v = self.fb.alloc_dyn_temp();
        self.fb.emit(InstructionV2::StoreLocal(v));
        let cp = self.fb.alloc_local(self.types.ptr_dyn_ty);
        self.fb.emit(InstructionV2::HeapAllocAt {
            ptr_ty: self.types.ptr_dyn_ty,
            count_on_stack: false,
            source: self.sp(),
        });
        self.fb.emit(InstructionV2::StoreLocal(cp));
        self.fb.emit(InstructionV2::LoadLocal(cp));
        self.fb.emit(InstructionV2::LoadLocal(v));
        self.fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: self.types.ptr_dyn_ty,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        self.fb.free_dyn_temp(v);
        cp
    }

    /// Reads a module-global (or builtin) name; native inline implementation.
    pub(super) fn emit_global_read(&mut self, name: &str) -> Temp {
        let res = self.temp_alloc();
        let blk_mod = self.fb.new_block();
        let blk_no_mod = self.fb.new_block();
        let blk_bi = self.fb.new_block();
        let blk_fail = self.fb.new_block();
        let blk_end = self.fb.new_block();
        // if hasattr(modobj, name): res = getattr
        self.emit_cell_read(0);
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(name.as_bytes().to_vec()),
        });
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjHasAttr,
            arity: 2,
            source: self.sp(),
        });
        self.fb.branch(blk_mod, blk_no_mod);
        self.fb.switch_to(blk_mod);
        self.emit_cell_read(0);
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(name.as_bytes().to_vec()),
        });
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjGetAttr,
            arity: 2,
            source: self.sp(),
        });
        self.t_store(res);
        self.fb.jump(blk_end);
        // elif hasattr(builtins, name): res = getattr(builtins)
        self.fb.switch_to(blk_no_mod);
        self.emit_cell_read(2);
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(name.as_bytes().to_vec()),
        });
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjHasAttr,
            arity: 2,
            source: self.sp(),
        });
        self.fb.branch(blk_bi, blk_fail);
        self.fb.switch_to(blk_bi);
        self.emit_cell_read(2);
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(name.as_bytes().to_vec()),
        });
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjGetAttr,
            arity: 2,
            source: self.sp(),
        });
        self.t_store(res);
        self.fb.jump(blk_end);
        // else: raise NameError — directly emitted (class allocator + raise
        // packet intrinsic), NOT via a builtins-dict helper lookup, so the
        // miss path stays self-sufficient even when the prelude is narrowed
        // (TEST-PY3-NARROW, route D of the 2026-12-11 research report).
        self.fb.switch_to(blk_fail);
        let name_t = self.str_const(name);
        let disp = self.str_const(&format!("name '{name}' is not defined"));
        let alloc_idx = self.prog.intrinsics.class_allocs[&CID_NAME_ERROR];
        let unit = self.temp_alloc();
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        self.t_store(unit);
        self.t_load(unit);
        self.t_load(unit);
        self.fb.emit(InstructionV2::CallDirect {
            function: alloc_idx,
        });
        let exc = self.temp_alloc();
        self.t_store(exc);
        let _ = self.emit_intrinsic("__ut_raise_packet", &[exc, disp]);
        self.temp_free(exc);
        self.temp_free(unit);
        self.temp_free(name_t);
        self.temp_free(disp);
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        self.t_store(res);
        self.fb.jump(blk_end);
        self.fb.switch_to(blk_end);
        res
    }

    /// Fetches an attribute from the builtins module object (runtime helper or class).
    pub(super) fn emit_builtin_fetch(&mut self, name: &str) -> Temp {
        let t = self.temp_alloc();
        self.emit_cell_read(2);
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(name.as_bytes().to_vec()),
        });
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjGetAttr,
            arity: 2,
            source: self.sp(),
        });
        self.t_store(t);
        t
    }

    /// Calls an IR intrinsic directly with DynValue arguments.
    pub(super) fn emit_intrinsic(&mut self, name: &str, args: &[Temp]) -> Temp {
        let &(idx, _) = self
            .prog
            .intrinsics
            .funcs
            .get(name)
            .unwrap_or_else(|| panic!("missing IR intrinsic: {name}"));
        for a in args {
            self.t_load(*a);
        }
        self.fb.emit(InstructionV2::CallDirect { function: idx });
        let t = self.temp_alloc();
        self.t_store(t);
        t
    }

    /// Calls a Python-level runtime helper (DynVal::Func) with positional args.
    pub(super) fn emit_helper_call(&mut self, name: &str, args: &[Temp]) -> Temp {
        if std::env::var("PY3_TRACE_HELPERS").is_ok() {
            let msg = self.str_const(&format!("CALL {name}\n"));
            let _ = self.emit_intrinsic("__ut_stderr", &[msg]);
        }
        let f = self.emit_builtin_fetch(name);
        let args_t = self.temp_alloc();
        for a in args {
            self.t_load(*a);
        }
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: args.len(),
            source: self.sp(),
        });
        self.t_store(args_t);
        let kw_t = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeDict,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(kw_t);
        let res = self.temp_alloc();
        self.t_load(f);
        self.t_load(args_t);
        self.t_load(kw_t);
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::CallDyn,
            arity: 2,
            source: self.sp(),
        });
        self.t_store(res);
        self.temp_free(f);
        self.temp_free(args_t);
        self.temp_free(kw_t);
        res
    }
}

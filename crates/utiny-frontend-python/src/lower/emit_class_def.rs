use super::*;

impl<'a> FnCtx<'a> {
    pub(super) fn emit_class_def(&mut self, cd: &'a ClassDef) {
        let (cid, alloc_idx) = self.prog.class_alloc[&(self.module_idx, cd.name_span.start)];
        let mut base_vals = Vec::new();
        for b in &cd.bases {
            base_vals.push(self.emit_expr(b));
        }
        let bases = self.temp_alloc();
        for bv in &base_vals {
            self.t_load(*bv);
        }
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: base_vals.len(),
            source: self.sp(),
        });
        self.t_store(bases);
        for bv in base_vals {
            self.temp_free(bv);
        }
        let ns = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeDict,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(ns);
        // Fresh `__annotations__` dict for dataclass/typing introspection.
        self.t_load(ns);
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"__annotations__".to_vec()),
        });
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeDict,
            arity: 0,
            source: self.sp(),
        });
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::SetItem,
            arity: 3,
            source: self.sp(),
        });
        let prev_mode = self.class_mode.replace(ns);
        self.emit_stmts(&cd.body);
        self.class_mode = prev_mode;
        let name_t = self.str_const(&cd.name);
        let cid_t = self.int_const(i64::from(cid));
        let alloc_val = self.temp_alloc();
        self.fb.emit(InstructionV2::ConstFunc {
            ty: self.types.fn_plain_ty,
            function: alloc_idx,
        });
        self.fb.emit(InstructionV2::DynBox {
            from_ty: self.types.fn_plain_ty,
        });
        self.t_store(alloc_val);
        let mut cls =
            self.emit_helper_call("__utiny_make_class", &[name_t, cid_t, alloc_val, bases, ns]);
        self.temp_free(name_t);
        self.temp_free(cid_t);
        self.temp_free(alloc_val);
        self.temp_free(bases);
        self.temp_free(ns);
        for deco in cd.decorators.iter().rev() {
            let d = self.emit_expr(deco);
            let args = self.temp_alloc();
            self.t_load(cls);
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
            let nc = self.emit_py_call(d, args, kw);
            self.temp_free(d);
            self.temp_free(args);
            self.temp_free(kw);
            self.temp_free(cls);
            cls = nc;
        }
        self.emit_name_store(&cd.name, cls);
        self.temp_free(cls);
    }

    pub(super) fn emit_make_closure(
        &mut self,
        site_idx: usize,
        args: Option<&'a Arguments>,
    ) -> Temp {
        let (fn_index, _, n_cells, _) = self.prog.site_env[site_idx];
        let child_env_ty = self.prog.site_env_ptr_ty[site_idx];
        let child_env = self.fb.alloc_local(child_env_ty);
        self.fb.emit(InstructionV2::HeapAllocAt {
            ptr_ty: child_env_ty,
            count_on_stack: false,
            source: self.sp(),
        });
        self.fb.emit(InstructionV2::StoreLocal(child_env));
        // Copy the three fixed cells (globals, registry, builtins).
        for slot in 0..3usize {
            self.emit_copy_cell_ptr(child_env, child_env_ty, slot, slot);
        }
        // Copy captured cells by name.
        let captured = self.prog.site_captured[site_idx].clone();
        for name in &captured {
            let dst_slot = self.prog.site_cell_index(site_idx, name);
            let src_slot = *self
                .cell_index
                .get(name)
                .unwrap_or_else(|| panic!("capture {name} missing in site {site_idx} env"));
            self.emit_copy_cell_ptr(child_env, child_env_ty, dst_slot, src_slot);
        }
        // Defaults cells.
        let (has_defaults, has_kw_defaults) = self.prog.site_param_flags[site_idx];
        if has_defaults {
            let mut def_temps = Vec::new();
            if let Some(a) = args {
                for d in &a.defaults {
                    def_temps.push(self.emit_expr(d));
                }
            }
            let tup = self.temp_alloc();
            for t in &def_temps {
                self.t_load(*t);
            }
            self.fb.emit(InstructionV2::DynContainerAt {
                op: DynContainerOp::MakeTuple,
                arity: def_temps.len(),
                source: self.sp(),
            });
            self.t_store(tup);
            for t in def_temps {
                self.temp_free(t);
            }
            self.emit_store_value_cell_into(child_env, child_env_ty, 3, tup);
            self.temp_free(tup);
        }
        if has_kw_defaults {
            let kwdefs_slot = if has_defaults { 4 } else { 3 };
            let kwonly_count = args.map(|a| a.kwonlyargs.len()).unwrap_or(0);
            let mut def_temps = Vec::new();
            if let Some(a) = args {
                for d in &a.kw_defaults {
                    match d {
                        Some(e) => def_temps.push(self.emit_expr(e)),
                        None => {
                            let t = self.emit_builtin_fetch("_NO_KWDEF");
                            def_temps.push(t);
                        }
                    }
                }
            }
            let tup = self.temp_alloc();
            for t in &def_temps {
                self.t_load(*t);
            }
            self.fb.emit(InstructionV2::DynContainerAt {
                op: DynContainerOp::MakeTuple,
                arity: kwonly_count,
                source: self.sp(),
            });
            self.t_store(tup);
            for t in def_temps {
                self.temp_free(t);
            }
            self.emit_store_value_cell_into(child_env, child_env_ty, kwdefs_slot, tup);
            self.temp_free(tup);
        }
        let closure = self.temp_alloc();
        self.fb.emit(InstructionV2::LoadLocal(child_env));
        self.fb.emit(InstructionV2::MakeClosure {
            func_ty: self.types.fn_closure_ty,
            function: fn_index,
            env_ptr_ty: Some(child_env_ty),
        });
        self.fb.emit(InstructionV2::DynBox {
            from_ty: self.types.fn_closure_ty,
        });
        self.t_store(closure);
        let _ = n_cells;
        closure
    }

    /// Copies the cell *pointer* from this env's `src_slot` into another env's `dst_slot`.
    fn emit_copy_cell_ptr(
        &mut self,
        dst_env: usize,
        dst_ty: TypeId,
        dst_slot: usize,
        src_slot: usize,
    ) {
        self.fb.emit(InstructionV2::LoadLocal(dst_env));
        self.fb.emit(InstructionV2::FieldPtr {
            ptr_ty: dst_ty,
            field_idx: dst_slot,
            out_ptr_ty: self.ptr_ptr_dyn,
        });
        self.fb.emit(InstructionV2::LoadLocal(self.env_local));
        self.fb.emit(InstructionV2::FieldPtr {
            ptr_ty: self.env_ptr_ty,
            field_idx: src_slot,
            out_ptr_ty: self.ptr_ptr_dyn,
        });
        self.fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: self.ptr_ptr_dyn,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        self.fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: self.ptr_ptr_dyn,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
    }

    /// Creates a fresh cell holding `value` and installs it into another env's slot.
    fn emit_store_value_cell_into(
        &mut self,
        dst_env: usize,
        dst_ty: TypeId,
        dst_slot: usize,
        value: Temp,
    ) {
        self.t_load(value);
        let cp = self.emit_new_cell_from_stack();
        self.fb.emit(InstructionV2::LoadLocal(dst_env));
        self.fb.emit(InstructionV2::FieldPtr {
            ptr_ty: dst_ty,
            field_idx: dst_slot,
            out_ptr_ty: self.ptr_ptr_dyn,
        });
        self.fb.emit(InstructionV2::LoadLocal(cp));
        self.fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: self.ptr_ptr_dyn,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
    }
}

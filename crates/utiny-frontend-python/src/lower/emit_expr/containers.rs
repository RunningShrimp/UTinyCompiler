use super::*;

impl<'a> FnCtx<'a> {
    pub(super) fn emit_tuple_display(&mut self, elts: &'a [Expr]) -> Temp {
        if elts.iter().any(|x| matches!(x.kind, ExprKind::Starred(_))) {
            let lst = self.emit_list_display(elts);
            let res = self.emit_intrinsic("__ut_list_to_tuple", &[lst]);
            self.temp_free(lst);
            res
        } else {
            let mut vs = Vec::new();
            for elt in elts {
                vs.push(self.emit_expr(elt));
            }
            let res = self.temp_alloc();
            for v in &vs {
                self.t_load(*v);
            }
            self.fb.emit(InstructionV2::DynContainerAt {
                op: DynContainerOp::MakeTuple,
                arity: vs.len(),
                source: self.sp(),
            });
            self.t_store(res);
            for v in vs {
                self.temp_free(v);
            }
            res
        }
    }

    pub(super) fn emit_set_display(&mut self, elts: &'a [Expr]) -> Temp {
        if elts.iter().any(|x| matches!(x.kind, ExprKind::Starred(_))) {
            let lst = self.emit_list_display(elts);
            let set_cls = self.emit_global_read("set");
            let args = self.temp_alloc();
            self.t_load(lst);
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
            let res = self.emit_py_call(set_cls, args, kw);
            self.temp_free(lst);
            self.temp_free(set_cls);
            self.temp_free(args);
            self.temp_free(kw);
            res
        } else {
            let mut vs = Vec::new();
            for elt in elts {
                vs.push(self.emit_expr(elt));
            }
            let res = self.temp_alloc();
            for v in &vs {
                self.t_load(*v);
            }
            self.fb.emit(InstructionV2::DynContainerAt {
                op: DynContainerOp::MakeSet,
                arity: vs.len(),
                source: self.sp(),
            });
            self.t_store(res);
            for v in vs {
                self.temp_free(v);
            }
            res
        }
    }

    pub(super) fn emit_dict_display(
        &mut self,
        keys: &'a [Option<Expr>],
        values: &'a [Expr],
    ) -> Temp {
        let res = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeDict,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(res);
        for (k, v) in keys.iter().zip(values.iter()) {
            let val = self.emit_expr(v);
            match k {
                None => {
                    self.t_load(res);
                    self.t_load(val);
                    self.fb.emit(InstructionV2::DynContainerAt {
                        op: DynContainerOp::DictUpdate,
                        arity: 2,
                        source: self.sp(),
                    });
                }
                Some(ke) => {
                    let key = self.emit_expr(ke);
                    self.t_load(res);
                    self.t_load(key);
                    self.t_load(val);
                    self.fb.emit(InstructionV2::DynContainerAt {
                        op: DynContainerOp::SetItem,
                        arity: 3,
                        source: self.sp(),
                    });
                    self.temp_free(key);
                }
            }
            self.temp_free(val);
        }
        res
    }

    pub(super) fn emit_list_comp(
        &mut self,
        elt: &'a Expr,
        generators: &'a [Comprehension],
    ) -> Temp {
        let acc = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(acc);
        self.emit_comp_loop(
            generators,
            0,
            &|this, acc| {
                let v = this.emit_expr(elt);
                this.t_load(acc);
                this.t_load(v);
                this.fb.emit(InstructionV2::DynContainerAt {
                    op: DynContainerOp::ListPush,
                    arity: 2,
                    source: this.sp(),
                });
                this.temp_free(v);
            },
            acc,
        );
        acc
    }

    pub(super) fn emit_set_comp(&mut self, elt: &'a Expr, generators: &'a [Comprehension]) -> Temp {
        let acc = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeSet,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(acc);
        self.emit_comp_loop(
            generators,
            0,
            &|this, acc| {
                let v = this.emit_expr(elt);
                this.t_load(acc);
                this.t_load(v);
                this.fb.emit(InstructionV2::DynContainerAt {
                    op: DynContainerOp::SetAdd,
                    arity: 2,
                    source: this.sp(),
                });
                this.temp_free(v);
            },
            acc,
        );
        acc
    }

    pub(super) fn emit_dict_comp(
        &mut self,
        key: &'a Expr,
        value: &'a Expr,
        generators: &'a [Comprehension],
    ) -> Temp {
        let acc = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeDict,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(acc);
        self.emit_comp_loop(
            generators,
            0,
            &|this, acc| {
                let k = this.emit_expr(key);
                let v = this.emit_expr(value);
                this.t_load(acc);
                this.t_load(k);
                this.t_load(v);
                this.fb.emit(InstructionV2::DynContainerAt {
                    op: DynContainerOp::SetItem,
                    arity: 3,
                    source: this.sp(),
                });
                this.temp_free(k);
                this.temp_free(v);
            },
            acc,
        );
        acc
    }

    pub(super) fn emit_generator_exp(&mut self, e: &'a Expr) -> Temp {
        let site_idx = self.prog.anon_site[&(self.site_key, self.module_idx, e.span.start, 1)];
        let closure = self.emit_make_closure(site_idx, None);
        let args = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: 0,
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
        let gen_obj = self.emit_py_call(closure, args, kw);
        self.temp_free(closure);
        self.temp_free(args);
        self.temp_free(kw);
        gen_obj
    }
}

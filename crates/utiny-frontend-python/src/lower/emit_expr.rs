use super::*;

impl<'a> FnCtx<'a> {
    // ========================================================================
    // Expression lowering
    // ========================================================================
    pub(super) fn emit_expr(&mut self, e: &'a Expr) -> Temp {
        self.cur_span = e.span.clone();
        match &e.kind {
            ExprKind::Constant(c) => self.emit_constant(c),
            ExprKind::Name(n) => self.emit_name_read(n),
            ExprKind::BinOp { left, op, right } => {
                let l = self.emit_expr(left);
                let r = self.emit_expr(right);
                let res = self.emit_binop_fast(*op, l, r);
                self.temp_free(l);
                self.temp_free(r);
                res
            }
            ExprKind::UnaryOp { op, operand } => {
                let v = self.emit_expr(operand);
                let res = match op {
                    UnaryOp::Not => {
                        let b = self.emit_truthy_local(v);
                        let t = self.temp_alloc();
                        self.fb.emit(InstructionV2::LoadLocal(b));
                        self.fb.emit(InstructionV2::Not);
                        self.fb.emit(InstructionV2::DynBox {
                            from_ty: self.types.bool_ty,
                        });
                        self.t_store(t);
                        t
                    }
                    UnaryOp::Invert => self.emit_helper_call("__utiny_bitnot", &[v]),
                    UnaryOp::USub => self.emit_helper_call("__utiny_neg", &[v]),
                    UnaryOp::UAdd => self.emit_helper_call("__utiny_pos", &[v]),
                };
                self.temp_free(v);
                res
            }
            ExprKind::BoolOp { op, values } => {
                let res = self.emit_expr(&values[0]);
                let end_blk = self.fb.new_block();
                for v in &values[1..] {
                    let b = self.emit_truthy_local(res);
                    let cont_blk = self.fb.new_block();
                    self.fb.emit(InstructionV2::LoadLocal(b));
                    match op {
                        super::super::ast::BoolOp::And => self.fb.branch(cont_blk, end_blk),
                        super::super::ast::BoolOp::Or => self.fb.branch(end_blk, cont_blk),
                    }
                    self.fb.switch_to(cont_blk);
                    let nv = self.emit_expr(v);
                    self.t_load(nv);
                    self.t_store(res);
                    self.temp_free(nv);
                }
                self.fb.jump(end_blk);
                self.fb.switch_to(end_blk);
                res
            }
            ExprKind::Compare {
                left,
                ops,
                comparators,
            } => {
                let mut l = self.emit_expr(left);
                let res = self.temp_alloc();
                let end_blk = self.fb.new_block();
                let n = ops.len();
                for (i, (op, comp)) in ops.iter().zip(comparators.iter()).enumerate() {
                    let r = self.emit_expr(comp);
                    let cmp = self.emit_compare(*op, l, r);
                    if i + 1 < n {
                        let b = self.emit_truthy_local(cmp);
                        self.temp_free(cmp);
                        let cont_blk = self.fb.new_block();
                        let false_blk = self.fb.new_block();
                        self.fb.emit(InstructionV2::LoadLocal(b));
                        self.fb.branch(cont_blk, false_blk);
                        self.fb.switch_to(false_blk);
                        self.fb.emit(InstructionV2::DynConst {
                            lit: DynLiteral::Bool(false),
                        });
                        self.t_store(res);
                        self.fb.jump(end_blk);
                        self.fb.switch_to(cont_blk);
                        l = r;
                    } else {
                        self.t_load(cmp);
                        self.t_store(res);
                        self.temp_free(cmp);
                        self.temp_free(r);
                        self.fb.jump(end_blk);
                    }
                }
                self.fb.switch_to(end_blk);
                res
            }
            ExprKind::IfExp { test, body, orelse } => {
                let t = self.emit_expr(test);
                let b = self.emit_truthy_local(t);
                self.temp_free(t);
                let res = self.temp_alloc();
                let then_blk = self.fb.new_block();
                let else_blk = self.fb.new_block();
                let end_blk = self.fb.new_block();
                self.fb.emit(InstructionV2::LoadLocal(b));
                self.fb.branch(then_blk, else_blk);
                self.fb.switch_to(then_blk);
                let v1 = self.emit_expr(body);
                self.t_load(v1);
                self.t_store(res);
                self.temp_free(v1);
                self.fb.jump(end_blk);
                self.fb.switch_to(else_blk);
                let v2 = self.emit_expr(orelse);
                self.t_load(v2);
                self.t_store(res);
                self.temp_free(v2);
                self.fb.jump(end_blk);
                self.fb.switch_to(end_blk);
                res
            }
            ExprKind::Call {
                func,
                args,
                keywords,
            } => self.emit_call(func, args, keywords),
            ExprKind::Attribute { value, attr, .. } => {
                let obj = self.emit_expr(value);
                let name = self.str_const(attr);
                let res = self.emit_fast_call("__ut_fast_getattr", &[obj, name]);
                self.temp_free(name);
                self.temp_free(obj);
                res
            }
            ExprKind::Subscript { value, slice } => {
                let obj = self.emit_expr(value);
                let key = self.emit_subscript_key(slice);
                let res = self.emit_getitem_fast(obj, key);
                self.temp_free(key);
                self.temp_free(obj);
                res
            }
            ExprKind::List(elts) => self.emit_list_display(elts),
            ExprKind::Tuple(elts) => {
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
            ExprKind::Set(elts) => {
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
            ExprKind::Dict { keys, values } => {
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
            ExprKind::ListComp { elt, generators } => {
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
            ExprKind::SetComp { elt, generators } => {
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
            ExprKind::DictComp {
                key,
                value,
                generators,
            } => {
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
            ExprKind::GeneratorExp { .. } => {
                let site_idx =
                    self.prog.anon_site[&(self.site_key, self.module_idx, e.span.start, 1)];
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
            ExprKind::Lambda { .. } => {
                let site_idx =
                    self.prog.anon_site[&(self.site_key, self.module_idx, e.span.start, 0)];
                self.emit_make_closure(site_idx, None)
            }
            ExprKind::NamedExpr { target, value, .. } => {
                let v = self.emit_expr(value);
                self.emit_name_store(target, v);
                v
            }
            ExprKind::JoinedStr(parts) => self.emit_joined_str(parts),
            ExprKind::Yield(inner) => {
                if self.gstate.is_none() {
                    return self.null_const();
                }
                let v = match inner {
                    Some(x) => self.emit_expr(x),
                    None => self.null_const(),
                };
                self.emit_yield_value(v)
            }
            ExprKind::YieldFrom(inner) => {
                if self.gstate.is_none() {
                    return self.null_const();
                }
                self.emit_yield_from(inner);
                self.null_const()
            }
            ExprKind::Slice { .. } => self.emit_subscript_key(e),
            ExprKind::Starred(inner) => self.emit_expr(inner),
        }
    }
}

use super::*;

impl<'a> FnCtx<'a> {
    pub(super) fn emit_joined_str(&mut self, parts: &'a [FStringPart]) -> Temp {
        let mut acc: Option<Temp> = None;
        for p in parts {
            let piece = match p {
                FStringPart::Literal(s) => self.str_const(s),
                FStringPart::FormattedValue {
                    expr,
                    conversion,
                    format_spec,
                } => {
                    let v = self.emit_expr(expr);
                    match (conversion, format_spec) {
                        (None, None) => {
                            let r = self.emit_helper_call("__utiny_to_str", &[v]);
                            self.temp_free(v);
                            r
                        }
                        (Some('r'), None) | (Some('a'), None) => {
                            let r = self.emit_helper_call("__utiny_repr", &[v]);
                            self.temp_free(v);
                            r
                        }
                        (Some('s'), None) => {
                            let r = self.emit_helper_call("__utiny_to_str", &[v]);
                            self.temp_free(v);
                            r
                        }
                        (_, Some(spec_parts)) => {
                            let spec = self.emit_joined_str(spec_parts);
                            let conv_v = match conversion {
                                Some('r') | Some('a') => {
                                    self.emit_helper_call("__utiny_repr", &[v])
                                }
                                _ => v,
                            };
                            let fmt_fn = self.emit_global_read("format");
                            let fargs = self.temp_alloc();
                            self.t_load(conv_v);
                            self.t_load(spec);
                            self.fb.emit(InstructionV2::DynContainerAt {
                                op: DynContainerOp::MakeList,
                                arity: 2,
                                source: self.sp(),
                            });
                            self.t_store(fargs);
                            let fkw = self.temp_alloc();
                            self.fb.emit(InstructionV2::DynContainerAt {
                                op: DynContainerOp::MakeDict,
                                arity: 0,
                                source: self.sp(),
                            });
                            self.t_store(fkw);
                            let r = self.emit_py_call(fmt_fn, fargs, fkw);
                            self.temp_free(fmt_fn);
                            self.temp_free(fargs);
                            self.temp_free(fkw);
                            self.temp_free(spec);
                            if conversion.is_some() {
                                self.temp_free(conv_v);
                            } else {
                                self.temp_free(v);
                            }
                            r
                        }
                        (Some(_), None) => {
                            let r = self.emit_helper_call("__utiny_to_str", &[v]);
                            self.temp_free(v);
                            r
                        }
                    }
                }
            };
            acc = Some(match acc {
                None => piece,
                Some(prev) => {
                    let t = self.temp_alloc();
                    self.t_load(prev);
                    self.t_load(piece);
                    self.fb.emit(InstructionV2::DynBinaryAt {
                        op: DynBinaryOp::Add,
                        source: self.sp(),
                    });
                    self.t_store(t);
                    self.temp_free(prev);
                    self.temp_free(piece);
                    t
                }
            });
        }
        acc.unwrap_or_else(|| self.str_const(""))
    }

    pub(super) fn emit_comp_loop(
        &mut self,
        generators: &'a [Comprehension],
        idx: usize,
        body: &dyn Fn(&mut Self, Temp),
        acc: Temp,
    ) {
        if idx == generators.len() {
            body(self, acc);
            return;
        }
        let g = &generators[idx];
        let it_val = self.emit_expr(&g.iter);
        let it = self.emit_helper_call("__utiny_iter", &[it_val]);
        self.temp_free(it_val);
        let loop_blk = self.fb.new_block();
        let exc_blk = self.fb.new_block();
        let done_blk = self.fb.new_block();
        let rethrow_blk = self.fb.new_block();
        self.fb.jump(loop_blk);
        self.fb.switch_to(loop_blk);
        self.fb.emit(InstructionV2::TryPush {
            catch_block: exc_blk,
            exc_ty: self.packet_ty,
        });
        let v = self.emit_helper_call("__utiny_next", &[it]);
        self.fb.emit(InstructionV2::TryPop);
        self.emit_assign_target(&g.target, v);
        self.temp_free(v);
        let mut proceed = true;
        for cond in &g.ifs {
            let c = self.emit_expr(cond);
            let b = self.emit_truthy_local(c);
            self.temp_free(c);
            let cont_blk = self.fb.new_block();
            self.fb.emit(InstructionV2::LoadLocal(b));
            self.fb.branch(cont_blk, loop_blk);
            self.fb.switch_to(cont_blk);
            let _ = proceed;
            proceed = true;
        }
        self.emit_comp_loop(generators, idx + 1, body, acc);
        self.fb.jump(loop_blk);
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
        self.emit_stop_iteration_check(exc, done_blk, rethrow_blk);
        self.temp_free(exc);
        self.fb.switch_to(rethrow_blk);
        self.fb.emit(InstructionV2::RethrowAt { source: self.sp() });
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        self.fb.ret(1);
        self.fb.switch_to(done_blk);
        self.temp_free(it);
    }

    pub(super) fn emit_yield_value(&mut self, v: Temp) -> Temp {
        let k = {
            let Some(g) = &mut self.gstate else {
                return v;
            };
            let k = g.next_yield;
            g.next_yield += 1;
            k
        };
        self.emit_set_gen_state((k + 1) as i64);
        self.t_load(v);
        self.fb.ret(1);
        self.temp_free(v);
        let rb = self.fb.new_block();
        if let Some(g) = &mut self.gstate {
            g.resume_blocks.push(rb);
        }
        self.fb.switch_to(rb);
        let res = self.temp_alloc();
        let args_local = self.gstate.as_ref().map(|g| g.args_local).unwrap_or(1);
        self.fb.emit(InstructionV2::LoadLocal(args_local));
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt("1".to_owned()),
        });
        self.fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::GetItem,
            source: self.sp(),
        });
        self.t_store(res);
        res
    }

    pub(super) fn emit_yield_from(&mut self, inner: &'a Expr) {
        let it_val = self.emit_expr(inner);
        let it = self.emit_helper_call("__utiny_iter", &[it_val]);
        self.temp_free(it_val);
        let loop_blk = self.fb.new_block();
        let exc_blk = self.fb.new_block();
        let done_blk = self.fb.new_block();
        let rethrow_blk = self.fb.new_block();
        self.fb.jump(loop_blk);
        self.fb.switch_to(loop_blk);
        self.fb.emit(InstructionV2::TryPush {
            catch_block: exc_blk,
            exc_ty: self.packet_ty,
        });
        let v = self.emit_helper_call("__utiny_next", &[it]);
        self.fb.emit(InstructionV2::TryPop);
        let yr = self.emit_yield_value(v);
        self.temp_free(yr);
        self.fb.jump(loop_blk);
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
        self.emit_stop_iteration_check(exc, done_blk, rethrow_blk);
        self.temp_free(exc);
        self.fb.switch_to(rethrow_blk);
        self.fb.emit(InstructionV2::RethrowAt { source: self.sp() });
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        self.fb.ret(1);
        self.fb.switch_to(done_blk);
        self.temp_free(it);
    }

    pub(super) fn emit_function_def(&mut self, fd: &'a FunctionDef) {
        let site_idx = self.prog.def_site[&(
            self.site_key,
            self.module_idx,
            fd.name.clone(),
            fd.name_span.start,
        )];
        let mut closure = self.emit_make_closure(site_idx, Some(&fd.args));
        for deco in fd.decorators.iter().rev() {
            let d = self.emit_expr(deco);
            let args = self.temp_alloc();
            self.t_load(closure);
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
            self.temp_free(closure);
            closure = nc;
        }
        self.emit_name_store(&fd.name, closure);
        self.temp_free(closure);
    }
}

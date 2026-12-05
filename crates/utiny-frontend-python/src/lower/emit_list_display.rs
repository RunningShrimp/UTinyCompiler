use super::*;

impl<'a> FnCtx<'a> {
    pub(super) fn emit_list_display(&mut self, elts: &'a [Expr]) -> Temp {
        let res = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(res);
        for elt in elts {
            let v = self.emit_expr(elt);
            if matches!(elt.kind, ExprKind::Starred(_)) {
                self.t_load(res);
                self.t_load(v);
                self.fb.emit(InstructionV2::DynContainerAt {
                    op: DynContainerOp::ListExtend,
                    arity: 2,
                    source: self.sp(),
                });
            } else {
                self.t_load(res);
                self.t_load(v);
                self.fb.emit(InstructionV2::DynContainerAt {
                    op: DynContainerOp::ListPush,
                    arity: 2,
                    source: self.sp(),
                });
            }
            self.temp_free(v);
        }
        res
    }

    pub(super) fn emit_constant(&mut self, c: &Constant) -> Temp {
        let t = self.temp_alloc();
        match c {
            Constant::None => self.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Null,
            }),
            Constant::Bool(b) => self.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Bool(*b),
            }),
            Constant::Int(dec) => self.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::BigInt(dec.clone()),
            }),
            Constant::Float(f) => self.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Float(f.to_bits()),
            }),
            Constant::Complex(re, im) => self.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Complex {
                    re_bits: re.to_bits(),
                    im_bits: im.to_bits(),
                },
            }),
            Constant::Str(s) => self.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Str(s.as_bytes().to_vec()),
            }),
            Constant::Bytes(b) => self.fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Bytes(b.clone()),
            }),
            Constant::Ellipsis => {
                self.temp_free(t);
                return self.emit_intrinsic("__ut_new_ellipsis", &[]);
            }
        }
        self.t_store(t);
        t
    }

    pub(super) fn emit_compare(&mut self, op: CmpOp, l: Temp, r: Temp) -> Temp {
        match op {
            CmpOp::Is | CmpOp::IsNot => {
                let t = self.temp_alloc();
                self.t_load(l);
                self.t_load(r);
                self.fb.emit(InstructionV2::DynBinaryAt {
                    op: DynBinaryOp::Is,
                    source: self.sp(),
                });
                if op == CmpOp::IsNot {
                    self.fb.emit(InstructionV2::Not);
                }
                self.fb.emit(InstructionV2::DynBox {
                    from_ty: self.types.bool_ty,
                });
                self.t_store(t);
                t
            }
            CmpOp::In => self.emit_helper_call("__utiny_contains", &[r, l]),
            CmpOp::NotIn => {
                let c = self.emit_helper_call("__utiny_contains", &[r, l]);
                let b = self.emit_truthy_local(c);
                self.temp_free(c);
                let t = self.temp_alloc();
                self.fb.emit(InstructionV2::LoadLocal(b));
                self.fb.emit(InstructionV2::Not);
                self.fb.emit(InstructionV2::DynBox {
                    from_ty: self.types.bool_ty,
                });
                self.t_store(t);
                t
            }
            _ => self.emit_fast_call(fast_cmp_helper(op), &[l, r]),
        }
    }

    pub(super) fn emit_call(
        &mut self,
        func: &'a Expr,
        args: &'a [Expr],
        keywords: &'a [super::super::ast::Keyword],
    ) -> Temp {
        // Compiler intrinsic fast path: `__utiny_*` names bound directly to IR intrinsics.
        if let ExprKind::Name(n) = &func.kind {
            if let Some(ir_name) = intrinsic_binding(n) {
                if keywords.is_empty()
                    && !args.iter().any(|a| matches!(a.kind, ExprKind::Starred(_)))
                {
                    let mut temps = Vec::new();
                    for a in args {
                        temps.push(self.emit_expr(a));
                    }
                    let res = self.emit_intrinsic(ir_name, &temps);
                    for t in temps {
                        self.temp_free(t);
                    }
                    return res;
                }
            }
            if n == "super" && args.is_empty() && keywords.is_empty() {
                if let (Some(cls_name), Some(self_name)) =
                    (self.enclosing_class.clone(), self.self_name.clone())
                {
                    let cls = self.emit_name_read(&cls_name);
                    let this = self.emit_name_read(&self_name);
                    let res = self.emit_intrinsic("__ut_make_super", &[cls, this]);
                    self.temp_free(cls);
                    self.temp_free(this);
                    return res;
                }
            }
        }
        // Method-call fast path: `obj.attr(args...)` resolves + calls inline via
        // the shared `__ut_fast_call_method` IR helper (no bound-method alloc).
        if let ExprKind::Attribute { value, attr, .. } = &func.kind {
            let obj = self.emit_expr(value);
            let name_t = self.str_const(attr);
            let (args_t, kw_t) = self.emit_call_args(args, keywords);
            let res = self.emit_fast_call("__ut_fast_call_method", &[obj, name_t, args_t, kw_t]);
            self.temp_free(obj);
            self.temp_free(name_t);
            self.temp_free(args_t);
            self.temp_free(kw_t);
            return res;
        }
        let f = self.emit_expr(func);
        let (args_t, kw_t) = self.emit_call_args(args, keywords);
        let res = self.emit_py_call(f, args_t, kw_t);
        self.temp_free(f);
        self.temp_free(args_t);
        self.temp_free(kw_t);
        res
    }

    /// Builds the positional-args list and keyword-args dict for a call.
    fn emit_call_args(
        &mut self,
        args: &'a [Expr],
        keywords: &'a [super::super::ast::Keyword],
    ) -> (Temp, Temp) {
        let args_t = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(args_t);
        for a in args {
            let v = self.emit_expr(a);
            if matches!(a.kind, ExprKind::Starred(_)) {
                self.t_load(args_t);
                self.t_load(v);
                self.fb.emit(InstructionV2::DynContainerAt {
                    op: DynContainerOp::ListExtend,
                    arity: 2,
                    source: self.sp(),
                });
            } else {
                self.t_load(args_t);
                self.t_load(v);
                self.fb.emit(InstructionV2::DynContainerAt {
                    op: DynContainerOp::ListPush,
                    arity: 2,
                    source: self.sp(),
                });
            }
            self.temp_free(v);
        }
        let kw_t = self.temp_alloc();
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeDict,
            arity: 0,
            source: self.sp(),
        });
        self.t_store(kw_t);
        for k in keywords {
            let v = self.emit_expr(&k.value);
            match &k.name {
                Some(name) => {
                    self.t_load(kw_t);
                    self.fb.emit(InstructionV2::DynConst {
                        lit: DynLiteral::Str(name.as_bytes().to_vec()),
                    });
                    self.t_load(v);
                    self.fb.emit(InstructionV2::DynContainerAt {
                        op: DynContainerOp::SetItem,
                        arity: 3,
                        source: self.sp(),
                    });
                }
                None => {
                    self.t_load(kw_t);
                    self.t_load(v);
                    self.fb.emit(InstructionV2::DynContainerAt {
                        op: DynContainerOp::DictUpdate,
                        arity: 2,
                        source: self.sp(),
                    });
                }
            }
            self.temp_free(v);
        }
        (args_t, kw_t)
    }
}

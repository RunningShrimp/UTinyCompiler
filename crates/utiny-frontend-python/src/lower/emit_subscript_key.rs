use super::*;

impl<'a> FnCtx<'a> {
    pub(super) fn emit_subscript_key(&mut self, slice: &'a Expr) -> Temp {
        if let ExprKind::Slice { lower, upper, step } = &slice.kind {
            let lo = match lower {
                Some(e) => self.emit_expr(e),
                None => self.null_const(),
            };
            let hi = match upper {
                Some(e) => self.emit_expr(e),
                None => self.null_const(),
            };
            let st = match step {
                Some(e) => self.emit_expr(e),
                None => self.null_const(),
            };
            let t = self.emit_intrinsic("__ut_make_slice", &[lo, hi, st]);
            self.temp_free(lo);
            self.temp_free(hi);
            self.temp_free(st);
            t
        } else {
            self.emit_expr(slice)
        }
    }

    pub(super) fn emit_set_gen_state(&mut self, state: i64) {
        let Some(g) = &self.gstate else { return };
        let gen_local = g.gen_local;
        self.fb.emit(InstructionV2::LoadLocal(gen_local));
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"__state__".to_vec()),
        });
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt(state.to_string()),
        });
        self.fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjSetAttr,
            arity: 3,
            source: self.sp(),
        });
    }

    pub(super) fn emit_raise_stop_iteration(&mut self) {
        let cls = self.emit_global_read("StopIteration");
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
        let inst = self.emit_py_call(cls, empty_args, empty_kw);
        let r = self.emit_helper_call("__utiny_raise", &[inst]);
        self.temp_free(r);
        self.temp_free(inst);
        self.temp_free(cls);
        self.temp_free(empty_args);
        self.temp_free(empty_kw);
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        self.fb.ret(1);
    }
}

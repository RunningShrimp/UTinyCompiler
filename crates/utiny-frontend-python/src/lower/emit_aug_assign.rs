use super::*;

impl<'a> FnCtx<'a> {
    pub(super) fn emit_aug_assign(&mut self, target: &'a Expr, op: BinOp, value: &'a Expr) {
        match &target.kind {
            ExprKind::Name(n) => {
                let cur = self.emit_name_read(n);
                let v = self.emit_expr(value);
                let res = self.emit_aug_fast(op, cur, v);
                self.emit_name_store(n, res);
                self.temp_free(res);
                self.temp_free(v);
                self.temp_free(cur);
            }
            ExprKind::Attribute {
                value: obj, attr, ..
            } => {
                let o = self.emit_expr(obj);
                let name = self.str_const(attr);
                let cur = self.emit_fast_call("__ut_fast_getattr", &[o, name]);
                let v = self.emit_expr(value);
                let res = self.emit_helper_call(aug_helper(op), &[cur, v]);
                let r = self.emit_fast_call("__ut_fast_setattr", &[o, name, res]);
                self.temp_free(r);
                self.temp_free(res);
                self.temp_free(v);
                self.temp_free(cur);
                self.temp_free(name);
                self.temp_free(o);
            }
            ExprKind::Subscript { value: obj, slice } => {
                let o = self.emit_expr(obj);
                let key = self.emit_subscript_key(slice);
                let cur = self.emit_fast_call("__ut_fast_getitem", &[o, key]);
                let v = self.emit_expr(value);
                let res = self.emit_aug_fast(op, cur, v);
                let r = self.emit_fast_call("__ut_fast_setitem", &[o, key, res]);
                self.temp_free(r);
                self.temp_free(res);
                self.temp_free(v);
                self.temp_free(cur);
                self.temp_free(key);
                self.temp_free(o);
            }
            _ => {}
        }
    }

    /// Fast-path binary operator via the shared `__ut_fast_*` IR helper functions
    /// (raw VM op when both operands are non-objects, else dunder-aware fallback).
    pub(super) fn emit_binop_fast(&mut self, op: BinOp, l: Temp, r: Temp) -> Temp {
        if op == BinOp::MatMult {
            return self.emit_helper_call("__utiny_matmul", &[l, r]);
        }
        let name = match op {
            BinOp::Add => "__ut_fast_add",
            BinOp::Sub => "__ut_fast_sub",
            BinOp::Mult => "__ut_fast_mul",
            BinOp::Div => "__ut_fast_truediv",
            BinOp::FloorDiv => "__ut_fast_floordiv",
            BinOp::Mod => "__ut_fast_mod",
            BinOp::Pow => "__ut_fast_pow",
            BinOp::LShift => "__ut_fast_shl",
            BinOp::RShift => "__ut_fast_shr",
            BinOp::BitOr => "__ut_fast_bitor",
            BinOp::BitXor => "__ut_fast_bitxor",
            BinOp::BitAnd => "__ut_fast_bitand",
            BinOp::MatMult => unreachable!(),
        };
        self.emit_fast_call(name, &[l, r])
    }

    /// Fast augmented assignment operator: `__ut_fast_iadd` for `+`, else the shared
    /// `__ut_fast_*` op helper.
    fn emit_aug_fast(&mut self, op: BinOp, l: Temp, r: Temp) -> Temp {
        if op == BinOp::Add {
            return self.emit_fast_call("__ut_fast_iadd", &[l, r]);
        }
        self.emit_binop_fast(op, l, r)
    }

    /// Calls a shared `__ut_fast_*` helper: `(v1, v2, builtins_module) -> DynValue`.
    pub(super) fn emit_fast_call(&mut self, name: &str, args: &[Temp]) -> Temp {
        let &(idx, _) = self
            .prog
            .intrinsics
            .funcs
            .get(name)
            .unwrap_or_else(|| panic!("missing fast helper: {name}"));
        for a in args {
            self.t_load(*a);
        }
        self.emit_cell_read(2);
        self.fb.emit(InstructionV2::CallDirect { function: idx });
        let res = self.temp_alloc();
        self.t_store(res);
        res
    }

    /// Fast-path subscript via the shared `__ut_fast_getitem` IR helper.
    pub(super) fn emit_getitem_fast(&mut self, obj: Temp, key: Temp) -> Temp {
        self.emit_fast_call("__ut_fast_getitem", &[obj, key])
    }

    #[allow(dead_code)]
    fn emit_getitem_fast_guard(
        &mut self,
        obj: Temp,
        key: Temp,
        res: Temp,
        slow_blk: usize,
        end_blk: usize,
    ) {
        // key must be bool or int (tag 1 or 2), else slow.
        self.t_load(key);
        self.fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: self.sp(),
        });
        let ktag = self.fb.alloc_local(self.types.i32_ty);
        self.fb.emit(InstructionV2::StoreLocal(ktag));
        let key_int = self.fb.new_block();
        let key_bool = self.fb.new_block();
        let check_obj = self.fb.new_block();
        self.fb.emit(InstructionV2::LoadLocal(ktag));
        self.fb.emit(InstructionV2::ConstInt {
            ty: self.types.i32_ty,
            bits: 2,
        });
        self.fb.emit(InstructionV2::CompareAt {
            ty: self.types.i32_ty,
            op: CompareOpV2::Eq,
            source: self.sp(),
        });
        self.fb.branch(key_int, key_bool);
        self.fb.switch_to(key_bool);
        self.fb.emit(InstructionV2::LoadLocal(ktag));
        self.fb.emit(InstructionV2::ConstInt {
            ty: self.types.i32_ty,
            bits: 1,
        });
        self.fb.emit(InstructionV2::CompareAt {
            ty: self.types.i32_ty,
            op: CompareOpV2::Eq,
            source: self.sp(),
        });
        self.fb.branch(check_obj, slow_blk);
        self.fb.switch_to(key_int);
        self.fb.jump(check_obj);
        self.fb.switch_to(check_obj);
        // obj tag dispatch: dict (9) or sequence (5..8), else slow.
        self.t_load(obj);
        self.fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: self.sp(),
        });
        let otag = self.fb.alloc_local(self.types.i32_ty);
        self.fb.emit(InstructionV2::StoreLocal(otag));
        let dict_blk = self.fb.new_block();
        let not_dict = self.fb.new_block();
        self.fb.emit(InstructionV2::LoadLocal(otag));
        self.fb.emit(InstructionV2::ConstInt {
            ty: self.types.i32_ty,
            bits: 9,
        });
        self.fb.emit(InstructionV2::CompareAt {
            ty: self.types.i32_ty,
            op: CompareOpV2::Eq,
            source: self.sp(),
        });
        self.fb.branch(dict_blk, not_dict);
        // ---- dict fast path
        self.fb.switch_to(dict_blk);
        let dict_hit = self.fb.new_block();
        self.t_load(key);
        self.t_load(obj);
        self.fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Contains,
            source: self.sp(),
        });
        self.fb.branch(dict_hit, slow_blk);
        self.fb.switch_to(dict_hit);
        self.t_load(obj);
        self.t_load(key);
        self.fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::GetItem,
            source: self.sp(),
        });
        self.t_store(res);
        self.fb.jump(end_blk);
        // ---- sequence fast path: otag in {5,6,7,8}
        self.fb.switch_to(not_dict);
        let seq_ok = self.fb.new_block();
        let mut nxt = not_dict;
        for tag in [5_i64, 6, 7, 8] {
            let eq_blk = self.fb.new_block();
            self.fb.switch_to(nxt);
            nxt = self.fb.new_block();
            self.fb.emit(InstructionV2::LoadLocal(otag));
            self.fb.emit(InstructionV2::ConstInt {
                ty: self.types.i32_ty,
                bits: tag as u64,
            });
            self.fb.emit(InstructionV2::CompareAt {
                ty: self.types.i32_ty,
                op: CompareOpV2::Eq,
                source: self.sp(),
            });
            self.fb.branch(eq_blk, nxt);
            self.fb.switch_to(eq_blk);
            self.fb.jump(seq_ok);
        }
        self.fb.switch_to(nxt);
        self.fb.jump(slow_blk);
        self.fb.switch_to(seq_ok);
        // bounds: j = key; if j < 0: j += len; if j < 0 or j >= len: slow
        let j = Temp::Ir(self.fb.alloc_dyn_temp());
        let len_t = Temp::Ir(self.fb.alloc_dyn_temp());
        self.t_load(obj);
        self.fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::Len,
            source: self.sp(),
        });
        self.fb.emit(InstructionV2::DynBox {
            from_ty: self.types.i64_ty,
        });
        self.t_store(len_t);
        self.t_load(key);
        self.t_store(j);
        let neg_blk = self.fb.new_block();
        let nonneg = self.fb.new_block();
        self.t_load(j);
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt("0".to_owned()),
        });
        self.fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Lt,
            source: self.sp(),
        });
        self.fb.branch(neg_blk, nonneg);
        self.fb.switch_to(neg_blk);
        self.t_load(j);
        self.t_load(len_t);
        self.fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Add,
            source: self.sp(),
        });
        self.t_store(j);
        self.fb.jump(nonneg);
        self.fb.switch_to(nonneg);
        let lo_ok = self.fb.new_block();
        self.t_load(j);
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt("0".to_owned()),
        });
        self.fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Lt,
            source: self.sp(),
        });
        self.fb.branch(slow_blk, lo_ok);
        self.fb.switch_to(lo_ok);
        let get_blk = self.fb.new_block();
        self.t_load(j);
        self.t_load(len_t);
        self.fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Ge,
            source: self.sp(),
        });
        self.fb.branch(slow_blk, get_blk);
        self.fb.switch_to(get_blk);
        self.t_load(obj);
        self.t_load(j);
        self.fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::GetItem,
            source: self.sp(),
        });
        self.t_store(res);
        self.fb.jump(end_blk);
    }
}

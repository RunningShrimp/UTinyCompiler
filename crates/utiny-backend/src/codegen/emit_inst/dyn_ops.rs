use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    pub(super) fn emit_dyn_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::DynUnaryAt { op, .. } => {
                use utiny_ir::v2::inst::DynUnaryOp as U;
                let (_, a) = self.pop()?;
                // Result type depends on op (VM `eval_unary` parity): Truthy/TypeTag/
                // Len/ToStr/Repr yield STATIC values; the rest yield DynValue.
                match op {
                    U::Truthy => {
                        self.rt_str_fn("utiny_dyn_truthy_rt", "i32", &["ptr"]);
                        let c = self.v();
                        self.line(format!("{c} = call i32 @utiny_dyn_truthy_rt(ptr {a})"));
                        let r = self.v();
                        self.line(format!("{r} = icmp ne i32 {c}, 0"));
                        self.push(TypeId(1), r);
                    }
                    U::TypeTag => {
                        self.rt_str_fn("utiny_dyn_type_tag", "i32", &["ptr"]);
                        let r = self.v();
                        self.line(format!("{r} = call i32 @utiny_dyn_type_tag(ptr {a})"));
                        let i32_ty = self.find_int_ty(IntWidth::I32, true)?;
                        self.push(i32_ty, r);
                    }
                    U::Len => {
                        self.rt_str_fn("utiny_dyn_len", "i64", &["ptr"]);
                        let r = self.v();
                        self.line(format!("{r} = call i64 @utiny_dyn_len(ptr {a})"));
                        let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                        self.push(i64_ty, r);
                    }
                    U::ToStr | U::Repr => {
                        let repr = if matches!(op, U::Repr) { 1 } else { 0 };
                        // out-param {ptr, i64} string
                        self.rt_str_fn("utiny_dyn_to_str_rt", "void", &["ptr", "i32", "ptr"]);
                        let out = self.v();
                        self.line(format!("{out} = alloca {{ptr, i64}}, align 8"));
                        self.line(format!(
                            "call void @utiny_dyn_to_str_rt(ptr {a}, i32 {repr}, ptr {out})"
                        ));
                        let r = self.v();
                        self.line(format!("{r} = load {{ptr, i64}}, ptr {out}, align 8"));
                        let str_ty = self.find_type_id(TypeKind::String)?;
                        self.push(str_ty, r);
                    }
                    _ => {
                        let dyn_ty = self.dyn_ty()?;
                        self.rt_str_fn("utiny_dyn_unary_dispatch", "ptr", &["i32", "ptr"]);
                        let r = self.v();
                        let code = dyn_unary_opcode(*op);
                        self.line(format!(
                            "{r} = call ptr @utiny_dyn_unary_dispatch(i32 {code}, ptr {a})"
                        ));
                        self.push(dyn_ty, r);
                    }
                }
            }
            InstructionV2::DynBinaryAt { op, .. } => {
                use utiny_ir::v2::inst::DynBinaryOp as B;
                let (_, b) = self.pop()?;
                let (_, a) = self.pop()?;
                // Comparison / membership ops yield a STATIC bool (VM `eval_binary`);
                // arithmetic / getitem yield DynValue.
                let is_bool_op = matches!(
                    op,
                    B::Is | B::Eq | B::Ne | B::Lt | B::Le | B::Gt | B::Ge | B::Contains
                );
                if is_bool_op {
                    self.rt_str_fn("utiny_dyn_binary_bool", "i32", &["i32", "ptr", "ptr"]);
                    let code = dyn_binary_opcode(*op);
                    let c = self.v();
                    self.line(format!(
                        "{c} = call i32 @utiny_dyn_binary_bool(i32 {code}, ptr {a}, ptr {b})"
                    ));
                    let r = self.v();
                    self.line(format!("{r} = icmp ne i32 {c}, 0"));
                    self.push(TypeId(1), r);
                } else {
                    let dyn_ty = self.dyn_ty()?;
                    self.rt_str_fn("utiny_dyn_binary_dispatch", "ptr", &["i32", "ptr", "ptr"]);
                    let r = self.v();
                    let code = dyn_binary_opcode(*op);
                    self.line(format!(
                        "{r} = call ptr @utiny_dyn_binary_dispatch(i32 {code}, ptr {a}, ptr {b})"
                    ));
                    self.push(dyn_ty, r);
                }
            }
            InstructionV2::DynContainerAt { op, arity, .. } => {
                self.emit_dyn_container(*op, *arity)?;
            }
            _ => unreachable!("instruction is not part of the dyn family"),
        }
        Ok(())
    }
}

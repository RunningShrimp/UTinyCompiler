use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    /// `DynUnboxAt { to_ty }`: unbox a dynamic value into a static value
    /// (`unbox_dyn_value` parity). Type mismatch traps at runtime.
    pub(super) fn emit_dyn_unbox(
        &mut self,
        to_ty: TypeId,
        _source: &utiny_core::diagnostic::SourceSpan,
    ) -> DiagnosticResult<()> {
        let resolved = self.ctx.resolved(to_ty);
        let kind = self.ctx.kind(resolved)?.clone();
        let (_, val) = self.pop()?;
        let r = self.v();
        match &kind {
            TypeKind::Bool => {
                self.rt_str_fn("utiny_dyn_unbox_bool", "i32", &["ptr"]);
                let c = self.v();
                self.line(format!("{c} = call i32 @utiny_dyn_unbox_bool(ptr {val})"));
                self.line(format!("{r} = icmp ne i32 {c}, 0"));
                self.push(resolved, r);
            }
            TypeKind::Int { width, signed } => {
                self.rt_str_fn("utiny_dyn_unbox_i64", "i64", &["ptr"]);
                let v64 = self.v();
                self.line(format!("{v64} = call i64 @utiny_dyn_unbox_i64(ptr {val})"));
                let narrowed = if *width == IntWidth::I64 {
                    v64.clone()
                } else {
                    let t = self.v();
                    self.line(format!("{t} = trunc i64 {v64} to i{}", width.bits()));
                    t
                };
                let _ = signed;
                self.push(resolved, narrowed);
            }
            TypeKind::Float { width } => {
                self.rt_str_fn("utiny_dyn_unbox_f64_bits", "i64", &["ptr"]);
                let b = self.v();
                self.line(format!(
                    "{b} = call i64 @utiny_dyn_unbox_f64_bits(ptr {val})"
                ));
                let d = self.v();
                self.line(format!("{d} = bitcast i64 {b} to double"));
                match width {
                    FloatWidth::F64 => self.push(resolved, d),
                    FloatWidth::F32 => {
                        let f = self.v();
                        self.line(format!("{f} = fptrunc double {d} to float"));
                        self.push(resolved, f);
                    }
                }
            }
            TypeKind::Complex { elem } => {
                // out-param {re, im} f64 pair; narrow to f32 if needed
                self.rt_str_fn("utiny_dyn_unbox_complex_bits", "void", &["ptr", "ptr"]);
                let out = self.v();
                self.line(format!("{out} = alloca {{double, double}}, align 8"));
                self.line(format!(
                    "call void @utiny_dyn_unbox_complex_bits(ptr {val}, ptr {out})"
                ));
                match elem {
                    FloatWidth::F64 => {
                        let r2 = self.v();
                        self.line(format!(
                            "{r2} = load {{double, double}}, ptr {out}, align 8"
                        ));
                        self.push(resolved, r2);
                    }
                    FloatWidth::F32 => {
                        let re64 = self.v();
                        self.line(format!("{re64} = load double, ptr {out}, align 8"));
                        let imp = self.v();
                        self.line(format!("{imp} = getelementptr i8, ptr {out}, i64 8"));
                        let im64 = self.v();
                        self.line(format!("{im64} = load double, ptr {imp}, align 8"));
                        let re = self.v();
                        self.line(format!("{re} = fptrunc double {re64} to float"));
                        let im = self.v();
                        self.line(format!("{im} = fptrunc double {im64} to float"));
                        let a = self.v();
                        self.line(format!(
                            "{a} = insertvalue {{float, float}} undef, float {re}, 0"
                        ));
                        let r2 = self.v();
                        self.line(format!(
                            "{r2} = insertvalue {{float, float}} {a}, float {im}, 1"
                        ));
                        self.push(resolved, r2);
                    }
                }
            }
            TypeKind::String => {
                // returns {ptr, i64} via out-param to match the 16-byte aggregate ABI
                let out = self.v();
                self.line(format!("{out} = alloca {{ptr, i64}}, align 8"));
                self.rt_str_fn("utiny_dyn_unbox_str", "void", &["ptr", "ptr"]);
                self.line(format!(
                    "call void @utiny_dyn_unbox_str(ptr {val}, ptr {out})"
                ));
                let r2 = self.v();
                self.line(format!("{r2} = load {{ptr, i64}}, ptr {out}, align 8"));
                self.push(resolved, r2);
            }
            _ => {
                return Err(native_codegen_error(
                    "E-NATIVE-UNSUPPORTED-TYPE",
                    format!(
                        "DynUnbox to static type {kind:?} is not yet supported by native lowering"
                    ),
                    "supported: bool/int/float/complex/string",
                ));
            }
        }
        Ok(())
    }

    /// `DynContainerAt { op, arity }`: container construction/mutation/inspection.
    /// Mirrors the VM's `DynContainerAt` exactly: each op has a FIXED operand count
    /// and only value-producing ops push a result (mutations push nothing). `CallDyn`
    /// is handled separately (function-pointer dispatch table).
    pub(super) fn emit_dyn_container(
        &mut self,
        op: utiny_ir::v2::inst::DynContainerOp,
        arity: usize,
    ) -> DiagnosticResult<()> {
        use utiny_ir::v2::inst::DynContainerOp as O;
        let dyn_ty = self.dyn_ty()?;
        // VM `eval_container_non_call` pop_count / result-kind table (parity).
        // Result kinds: Dyn (boxed), I64 (static int), Bool (static bool), None (mutation).
        #[derive(Clone, Copy, PartialEq)]
        enum CR {
            Dyn,
            I64,
            Bool,
            None,
        }
        let (pop_count, result): (usize, CR) = match op {
            O::MakeTuple | O::MakeList | O::MakeSet => (arity, CR::Dyn),
            O::MakeDict => (arity * 2, CR::Dyn),
            O::MakeObject { .. } => (0, CR::Dyn),
            O::ObjGetAttr => (2, CR::Dyn),
            O::ObjHasAttr => (2, CR::Bool),
            O::ListPush
            | O::ListExtend
            | O::ListRemove
            | O::DelItem
            | O::DictUpdate
            | O::SetAdd
            | O::SetDiscard
            | O::ObjDelAttr => (2, CR::None),
            O::SetUnion | O::SetInter | O::SetDiff => (2, CR::Dyn),
            O::ListPop | O::DictKeys | O::DictValues | O::DictItems | O::ObjAttrsDict => {
                (1, CR::Dyn)
            }
            O::ObjClassId => (1, CR::I64),
            O::ListReverse | O::ListSort => (1, CR::None),
            O::ListInsert | O::SetItem | O::ObjSetAttr => (3, CR::None),
            O::DictGetDefault | O::DictPop => (3, CR::Dyn),
            O::SliceGet => (4, CR::Dyn),
            O::SliceSet => (5, CR::None),
            O::CallDyn => {
                return self.emit_dyn_call(arity);
            }
        };
        let mut args = Vec::with_capacity(pop_count);
        for _ in 0..pop_count {
            args.push(self.pop()?);
        }
        args.reverse();
        let code = dyn_container_opcode(&op);
        // MakeObject passes its class_id as argv[0] (boxed int) for the C dispatcher.
        let effective_arity = if matches!(op, O::MakeObject { .. }) {
            1
        } else {
            pop_count
        };
        let arr = self.v();
        self.line(format!("{arr} = alloca [{effective_arity} x ptr], align 8"));
        if let O::MakeObject { class_id } = op {
            // box the compile-time class_id as a DynValue int into argv[0]
            self.rt_str_fn("utiny_dyn_int_i64", "ptr", &["i64"]);
            let boxed = self.v();
            self.line(format!(
                "{boxed} = call ptr @utiny_dyn_int_i64(i64 {class_id})"
            ));
            let gp = self.v();
            self.line(format!(
                "{gp} = getelementptr [{effective_arity} x ptr], ptr {arr}, i64 0, i64 0"
            ));
            self.line(format!("store ptr {boxed}, ptr {gp}, align 8"));
        } else {
            for (i, (_, v)) in args.iter().enumerate() {
                let gp = self.v();
                self.line(format!(
                    "{gp} = getelementptr [{effective_arity} x ptr], ptr {arr}, i64 0, i64 {i}"
                ));
                self.line(format!("store ptr {v}, ptr {gp}, align 8"));
            }
        }
        self.rt_str_fn(
            "utiny_dyn_container_dispatch",
            "ptr",
            &["i32", "i64", "ptr"],
        );
        let r = self.v();
        self.line(format!(
            "{r} = call ptr @utiny_dyn_container_dispatch(i32 {code}, i64 {effective_arity}, ptr {arr})"
        ));
        match result {
            CR::Dyn => self.push(dyn_ty, r),
            CR::I64 => {
                // dispatcher boxed the int; unbox to a static i64 (VM returns Int{I64}).
                self.rt_str_fn("utiny_dyn_unbox_i64", "i64", &["ptr"]);
                let v = self.v();
                self.line(format!("{v} = call i64 @utiny_dyn_unbox_i64(ptr {r})"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, v);
            }
            CR::Bool => {
                self.rt_str_fn("utiny_dyn_unbox_bool", "i32", &["ptr"]);
                let c = self.v();
                self.line(format!("{c} = call i32 @utiny_dyn_unbox_bool(ptr {r})"));
                let v = self.v();
                self.line(format!("{v} = icmp ne i32 {c}, 0"));
                self.push(TypeId(1), v);
            }
            CR::None => {}
        }
        Ok(())
    }

    /// `CallDyn`: invoke a boxed function value with `arity` DynValue args.
    /// `argv` layout from the dispatcher: [callee, arg0..argN]. We pop callee last.
    pub(super) fn emit_dyn_call(&mut self, arity: usize) -> DiagnosticResult<()> {
        let dyn_ty = self.dyn_ty()?;
        // Pop args then the callee (VM pops args[rev] then callee).
        let mut args = Vec::with_capacity(arity);
        for _ in 0..arity {
            args.push(self.pop()?);
        }
        args.reverse();
        let (_, callee) = self.pop()?;
        // Build argv of the call args.
        let arr = self.v();
        self.line(format!("{arr} = alloca [{arity} x ptr], align 8"));
        for (i, (_, v)) in args.iter().enumerate() {
            let gp = self.v();
            self.line(format!(
                "{gp} = getelementptr [{arity} x ptr], ptr {arr}, i64 0, i64 {i}"
            ));
            self.line(format!("store ptr {v}, ptr {gp}, align 8"));
        }
        // `@utiny_dyn_call_dispatch` is defined module-locally in
        // `emit_dyn_call_dispatch`; a bare forward `call` suffices (no `declare`,
        // which would collide with the `define` flushed later).
        let r = self.v();
        self.line(format!(
            "{r} = call ptr @utiny_dyn_call_dispatch(ptr {callee}, i64 {arity}, ptr {arr})"
        ));
        self.push(dyn_ty, r);
        Ok(())
    }
}

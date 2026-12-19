use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    pub(super) fn emit_call_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::CallDirect { function } => {
                self.emit_call_direct(*function)?;
            }
            // W12-A: the LLVM text route carries no variadic call yet; the C
            // route does (`--backend c11-emit`). A diagnostic, never a panic.
            InstructionV2::CallDirectVariadic { .. }
            | InstructionV2::CallExternVariadic { .. }
            | InstructionV2::CallIndirectVariadic { .. } => {
                return Err(native_codegen_error(
                    "E-NATIVE-UNSUPPORTED-INST",
                    "variadic calls are not lowered by the llvm-ir backend".to_owned(),
                    "build with --backend c11-emit: its C text keeps the variadic tail (ABI-CC-07)",
                ));
            }
            InstructionV2::CallIndirectAt { func_ty, source } => {
                self.emit_call_indirect(*func_ty, source)?;
            }
            InstructionV2::CallExtern { import_idx } => {
                // Standalone-module cross-module call: resolve the import to its
                // extern symbol (emitted as a `declare` at module top). Whole-program
                // emission never sees CallExtern (the linker rewrites it to CallDirect).
                let (symbol, params, results) = self
                    .em
                    .module_imports
                    .get(*import_idx)
                    .cloned()
                    .ok_or_else(|| {
                        native_codegen_error(
                            "E-NATIVE-UNSUPPORTED-INST",
                            format!("CallExtern import index {import_idx} out of range"),
                            "module imports must cover every CallExtern",
                        )
                    })?;
                let mut args = Vec::with_capacity(params.len());
                for _ in &params {
                    args.push(self.pop()?);
                }
                args.reverse();
                let sig =
                    abi_aggregate::extern_sig(self.em.table, &self.em.triple, &params, &results)?;
                let mut hidden = Vec::with_capacity(args.len() + 1);
                let sret_slot = match sig.sret {
                    Some(_) => {
                        let slot = self.v();
                        self.line(format!(
                            "{slot} = alloca {}, align {}",
                            sig.sret_llvm, sig.sret_align
                        ));
                        hidden.push(format!(
                            "ptr sret({}) align {} {slot}",
                            sig.sret_llvm, sig.sret_align
                        ));
                        Some(slot)
                    }
                    None => None,
                };
                for ((t, v), arg) in args.iter().zip(&sig.args) {
                    let lt = self.ctx.ty(*t)?;
                    match arg {
                        abi_aggregate::ArgAbi::Plain => {
                            hidden.push(format!("{} {v}", abi_cc::typed(self.em.table, *t, &lt)));
                        }
                        abi_aggregate::ArgAbi::Pointer { byval, align } => {
                            let slot = self.v();
                            self.line(format!("{slot} = alloca {lt}, align {align}"));
                            self.line(format!("store {lt} {v}, ptr {slot}, align {align}"));
                            if *byval {
                                hidden.push(format!("ptr byval({lt}) align {align} {slot}"));
                            } else {
                                hidden.push(format!("ptr {slot}"));
                            }
                        }
                        abi_aggregate::ArgAbi::Split(chunks) => {
                            let slot = self.v();
                            self.line(format!("{slot} = alloca [2 x i64], align 8"));
                            self.line(format!("store {lt} {v}, ptr {slot}, align 8"));
                            for chunk in chunks {
                                let address = if chunk.offset == 0 {
                                    slot.clone()
                                } else {
                                    let address = self.v();
                                    self.line(format!(
                                        "{address} = getelementptr i8, ptr {slot}, i64 {}",
                                        chunk.offset
                                    ));
                                    address
                                };
                                let loaded = self.v();
                                self.line(format!(
                                    "{loaded} = load {}, ptr {address}, align 8",
                                    chunk.llvm
                                ));
                                hidden.push(format!("{} {loaded}", chunk.llvm));
                            }
                        }
                    }
                }
                let name = llvm_name(&symbol);
                let arg_text = hidden.join(", ");
                match (&sig.ret_abi, sig.sret, sret_slot) {
                    (abi_aggregate::RetAbi::Coerced { llvm }, _, _) => {
                        let value = self.v();
                        self.line(format!("{value} = call {llvm} {name}({arg_text})"));
                        let slot = self.v();
                        self.line(format!("{slot} = alloca [2 x i64], align 8"));
                        self.line(format!("store {llvm} {value}, ptr {slot}, align 8"));
                        let ty = results[0];
                        let aggregate = self.ctx.ty(ty)?;
                        let loaded = self.v();
                        self.line(format!("{loaded} = load {aggregate}, ptr {slot}, align 8"));
                        self.push(ty, loaded);
                    }
                    (_, Some(result_ty), Some(slot)) => {
                        self.line(format!("call void {name}({arg_text})"));
                        let llvm = self.ctx.ty(result_ty)?;
                        let value = self.v();
                        self.line(format!("{value} = load {llvm}, ptr {slot}"));
                        self.push(result_ty, value);
                    }
                    _ => self.push_call_result(&sig.ret, &results, |rcvr| {
                        if results.is_empty() {
                            format!("call void {name}({arg_text})")
                        } else {
                            format!("{rcvr} = call {} {name}({arg_text})", sig.ret)
                        }
                    })?,
                }
            }
            InstructionV2::MakeClosure {
                func_ty,
                function,
                env_ptr_ty,
            } => {
                let name = if env_ptr_ty.is_some() {
                    self.fn_ref_name(*function)
                } else if self.em.plan.trampoline.contains(function) {
                    self.fn_ref_clo_name(*function)
                } else {
                    self.fn_ref_name(*function)
                };
                let env = if env_ptr_ty.is_some() {
                    let (_, e) = self.pop()?;
                    e
                } else {
                    "null".to_owned()
                };
                let a = self.v();
                self.line(format!(
                    "{a} = insertvalue {{ptr, ptr}} undef, ptr {name}, 0"
                ));
                let b = self.v();
                self.line(format!("{b} = insertvalue {{ptr, ptr}} {a}, ptr {env}, 1"));
                // Record the aggregate value -> fn index so a later `DynBox` on this
                // closure recovers the compile-time index (env stays runtime).
                self.fn_val_to_idx.insert(b.clone(), *function);
                self.push(*func_ty, b);
            }
            InstructionV2::BuiltinAt { op, aux_ty, source } => {
                self.emit_builtin(*op, *aux_ty, source)?;
            }
            InstructionV2::SpawnGoroutineDirect { function, .. } => {
                let callee = &self.ir.functions[*function];
                let argc = callee.params.len();
                let mut args = Vec::with_capacity(argc);
                for _ in 0..argc {
                    args.push(self.pop()?);
                }
                args.reverse();
                // pack args into a heap-allocated struct
                let (argp, stub) = self.emit_spawn_stub_direct(*function, &args)?;
                self.em.spawn_stubs.push(stub);
                self.rt_str_fn("utiny_sched_spawn", "void", &["ptr", "ptr"]);
                self.line(format!(
                    "call void @utiny_sched_spawn(ptr @\"{}\", ptr {argp})",
                    stub_name_direct(*function)
                ));
            }
            InstructionV2::SpawnGoroutineIndirect { func_ty, .. } => {
                let (params, is_closure) =
                    match self.em.table.get(self.em.table.unwrap_named(*func_ty)) {
                        Some(TypeKind::Func {
                            params, is_closure, ..
                        }) => (params.clone(), *is_closure),
                        _ => unreachable!(),
                    };
                let mut args = Vec::with_capacity(params.len());
                for _ in 0..params.len() {
                    args.push(self.pop()?);
                }
                args.reverse();
                let (_, fval) = self.pop()?;
                let (argp, stub) =
                    self.emit_spawn_stub_indirect(*func_ty, &params, is_closure, &args, &fval)?;
                self.em.spawn_stubs.push(stub);
                self.rt_str_fn("utiny_sched_spawn", "void", &["ptr", "ptr"]);
                let stub_id = self.em.spawn_stubs.len() - 1;
                self.line(format!(
                    "call void @utiny_sched_spawn(ptr @\"__gostart_{stub_id}\", ptr {argp})"
                ));
            }
            _ => unreachable!("instruction is not part of the call family"),
        }
        Ok(())
    }
}

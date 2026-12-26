use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    pub(super) fn emit_interface_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::MakeInterface {
                iface_ty,
                concrete_ty,
                itable_idx,
            } => {
                let (vty, val) = self.pop()?;
                debug_assert_eq!(vty, *concrete_ty);
                // box the concrete value on the heap
                let size = self.ctx.size_of(*concrete_ty).max(1);
                let val_llvm = self.llvm_ty(*concrete_ty)?;
                self.em.decl_malloc();
                let p = self.v();
                self.line(format!("{p} = call ptr @malloc(i64 {size})"));
                let align = self.ctx.align_of(*concrete_ty);
                self.line(format!("store {val_llvm} {val}, ptr {p}, align {align}"));
                let hdr = match itable_idx {
                    Some(i) => format!("@\"__itab_{i}\""),
                    None => format!("@\"__idesc_{}\"", concrete_ty.0),
                };
                let a = self.v();
                self.line(format!(
                    "{a} = insertvalue {{ptr, ptr}} undef, ptr {hdr}, 0"
                ));
                let b = self.v();
                self.line(format!("{b} = insertvalue {{ptr, ptr}} {a}, ptr {p}, 1"));
                self.push(*iface_ty, b);
            }
            InstructionV2::CallInterfaceAt {
                iface_ty,
                method_idx,
                source: _,
            } => {
                let methods = match self.em.table.get(self.em.table.unwrap_named(*iface_ty)) {
                    Some(TypeKind::Interface { methods, .. }) => methods.clone(),
                    _ => unreachable!(),
                };
                let sig = &methods[*method_idx];
                let argc = sig.params.len();
                let mut args = Vec::with_capacity(argc);
                for _ in 0..argc {
                    args.push(self.pop()?);
                }
                args.reverse();
                let (_, iv) = self.pop()?;
                // nil interface check: hdr null OR payload null -> trap
                let hdr = self.v();
                self.line(format!("{hdr} = extractvalue {{ptr, ptr}} {iv}, 0"));
                let payload = self.v();
                self.line(format!("{payload} = extractvalue {{ptr, ptr}} {iv}, 1"));
                let hnull = self.v();
                self.line(format!("{hnull} = icmp ne ptr {hdr}, null"));
                let pnull = self.v();
                self.line(format!("{pnull} = icmp ne ptr {payload}, null"));
                let both = self.v();
                self.line(format!("{both} = and i1 {hnull}, {pnull}"));
                self.guard(both, "utiny_rt_trap_nil_iface");
                // method thunk ptr at hdr offset 8 + method_idx * 8
                let off = 8 + (*method_idx as u64) * 8;
                let mp = self.gep_byte_offset(&hdr, off);
                let mfn = self.v();
                self.line(format!("{mfn} = load ptr, ptr {mp}, align 8"));
                // call thunk(payload_ptr, sig_args...) — receiver unwrap happens in the thunk
                let results = sig.results.clone();
                let ret = self.ctx.ret_ty(&results)?;
                let mut arg_text = vec![format!("ptr {payload}")];
                for (t, v) in &args {
                    let lt = self.ctx.ty(*t)?;
                    arg_text.push(format!("{lt} {v}"));
                }
                self.push_call_result(&ret, &results, |rcvr| {
                    if results.is_empty() {
                        format!("call void {mfn}({})", arg_text.join(", "))
                    } else {
                        format!("{rcvr} = call {ret} {mfn}({})", arg_text.join(", "))
                    }
                })?;
            }
            InstructionV2::TypeAssertAt {
                target_ty, checked, ..
            } => {
                let (_src_iface, iv) = self.pop()?;
                let hdr = self.v();
                self.line(format!("{hdr} = extractvalue {{ptr, ptr}} {iv}, 0"));
                let payload = self.v();
                self.line(format!("{payload} = extractvalue {{ptr, ptr}} {iv}, 1"));
                let isnull = self.v();
                self.line(format!("{isnull} = icmp eq ptr {hdr}, null"));
                let n = self.trap_counter;
                self.trap_counter += 1;
                self.line(format!("br i1 {isnull}, label %ta_nil{n}, label %ta_nn{n}"));
                let _ = writeln!(self.out, "ta_nil{n}:");
                self.line(format!("br label %ta_m{n}"));
                let _ = writeln!(self.out, "ta_nn{n}:");
                let cp = self.v();
                self.line(format!("{cp} = getelementptr i8, ptr {hdr}, i64 0"));
                let ct_l = self.v();
                self.line(format!("{ct_l} = load i32, ptr {cp}, align 4"));
                self.line(format!("br label %ta_m{n}"));
                let _ = writeln!(self.out, "ta_m{n}:");
                let ct = self.v();
                self.line(format!(
                    "{ct} = phi i32 [ -1, %ta_nil{n} ], [ {ct_l}, %ta_nn{n} ]"
                ));
                let hdr_ok = self.v();
                self.line(format!("{hdr_ok} = icmp ne ptr {hdr}, null"));
                let target_resolved = self.ctx.resolved(*target_ty);
                let target_is_iface = matches!(
                    self.em.table.get(target_resolved),
                    Some(TypeKind::Interface { .. })
                );
                if target_is_iface {
                    // lookup (dst_iface, concrete) in registry; empty iface -> idesc
                    let dst_id = target_resolved.0;
                    let methods_empty = matches!(
                        self.em.table.get(target_resolved),
                        Some(TypeKind::Interface { methods, .. }) if methods.is_empty()
                    );
                    self.rt_str_fn("utiny_iface_lookup", "ptr", &["ptr", "i32", "i32"]);
                    let reg = if self.ir.itables.is_empty() {
                        "null".to_owned()
                    } else {
                        "@\"__itab_registry\"".to_owned()
                    };
                    let found = self.v();
                    self.line(format!(
                        "{found} = call ptr @utiny_iface_lookup(ptr {reg}, i32 {dst_id}, i32 {ct})"
                    ));
                    let new_hdr = if methods_empty {
                        self.rt_str_fn("utiny_iface_idesc", "ptr", &["ptr", "i32"]);
                        let idesc_tab = if self.em.idesc_types.is_empty() {
                            "null".to_owned()
                        } else {
                            "@\"__itab_idescs\"".to_owned()
                        };
                        let h = self.v();
                        self.line(format!(
                            "{h} = call ptr @utiny_iface_idesc(ptr {idesc_tab}, i32 {ct})"
                        ));
                        h
                    } else {
                        found
                    };
                    let hdr_nn = self.v();
                    self.line(format!("{hdr_nn} = icmp ne ptr {new_hdr}, null"));
                    let okc = self.v();
                    self.line(format!("{okc} = and i1 {hdr_ok}, {hdr_nn}"));
                    // checked=true -> comma-ok (value+bool, zero+false on miss);
                    // checked=false -> direct assertion (E-TRAP-TYPE-ASSERT on miss).
                    if *checked {
                        self.emit_iface_assert_comma_ok(target_resolved, &new_hdr, &payload, &okc)?;
                    } else {
                        self.guard(okc, "utiny_rt_trap_iface_conv");
                        let a = self.v();
                        self.line(format!(
                            "{a} = insertvalue {{ptr, ptr}} undef, ptr {new_hdr}, 0"
                        ));
                        let b = self.v();
                        self.line(format!(
                            "{b} = insertvalue {{ptr, ptr}} {a}, ptr {payload}, 1"
                        ));
                        self.push(target_resolved, b);
                    }
                } else {
                    // Use raw target_ty.0 to match MakeInterface / itables for named types.
                    let want = target_ty.0;
                    let okc = self.v();
                    self.line(format!("{okc} = icmp eq i32 {ct}, {want}"));
                    let ok2 = self.v();
                    self.line(format!("{ok2} = and i1 {okc}, {hdr_ok}"));
                    if *checked {
                        self.emit_concrete_assert_comma_ok(target_resolved, &payload, &ok2)?;
                    } else {
                        self.guard(ok2, "utiny_rt_trap_iface_conv");
                        let t_llvm = self.llvm_ty(target_resolved)?;
                        let align = self.ctx.align_of(target_resolved);
                        let loaded = self.v();
                        self.line(format!(
                            "{loaded} = load {t_llvm}, ptr {payload}, align {align}"
                        ));
                        self.push(target_resolved, loaded);
                    }
                }
            }
            InstructionV2::WidenInterface { dst_iface_ty, .. } => {
                let (_src_iface, iv) = self.pop()?;
                let hdr = self.v();
                self.line(format!("{hdr} = extractvalue {{ptr, ptr}} {iv}, 0"));
                let payload = self.v();
                self.line(format!("{payload} = extractvalue {{ptr, ptr}} {iv}, 1"));
                let isnull = self.v();
                self.line(format!("{isnull} = icmp eq ptr {hdr}, null"));
                let n = self.trap_counter;
                self.trap_counter += 1;
                self.line(format!("br i1 {isnull}, label %wi_nil{n}, label %wi_nn{n}"));
                let _ = writeln!(self.out, "wi_nil{n}:");
                self.line(format!("br label %wi_m{n}"));
                let _ = writeln!(self.out, "wi_nn{n}:");
                let cp = self.v();
                self.line(format!("{cp} = getelementptr i8, ptr {hdr}, i64 0"));
                let ct = self.v();
                self.line(format!("{ct} = load i32, ptr {cp}, align 4"));
                let dst_resolved = self.ctx.resolved(*dst_iface_ty);
                let methods_empty = matches!(
                    self.em.table.get(dst_resolved),
                    Some(TypeKind::Interface { methods, .. }) if methods.is_empty()
                );
                let new_hdr = if methods_empty {
                    self.rt_str_fn("utiny_iface_idesc", "ptr", &["ptr", "i32"]);
                    let idesc_tab = if self.em.idesc_types.is_empty() {
                        "null".to_owned()
                    } else {
                        "@\"__itab_idescs\"".to_owned()
                    };
                    let h = self.v();
                    self.line(format!(
                        "{h} = call ptr @utiny_iface_idesc(ptr {idesc_tab}, i32 {ct})"
                    ));
                    h
                } else {
                    self.rt_str_fn("utiny_iface_lookup", "ptr", &["ptr", "i32", "i32"]);
                    let reg = if self.ir.itables.is_empty() {
                        "null".to_owned()
                    } else {
                        "@\"__itab_registry\"".to_owned()
                    };
                    let h = self.v();
                    self.line(format!(
                        "{h} = call ptr @utiny_iface_lookup(ptr {reg}, i32 {}, i32 {ct})",
                        dst_resolved.0
                    ));
                    h
                };
                let a = self.v();
                self.line(format!(
                    "{a} = insertvalue {{ptr, ptr}} undef, ptr {new_hdr}, 0"
                ));
                let b = self.v();
                self.line(format!(
                    "{b} = insertvalue {{ptr, ptr}} {a}, ptr {payload}, 1"
                ));
                self.line(format!("br label %wi_m{n}"));
                let _ = writeln!(self.out, "wi_m{n}:");
                let res = self.v();
                self.line(format!(
                    "{res} = phi {{ptr, ptr}} [ zeroinitializer, %wi_nil{n} ], [ {b}, %wi_nn{n} ]"
                ));
                self.push(dst_resolved, res);
            }
            InstructionV2::InterfaceTypeId(_) => {
                let (_, iv) = self.pop()?;
                let hdr = self.v();
                self.line(format!("{hdr} = extractvalue {{ptr, ptr}} {iv}, 0"));
                let isnull = self.v();
                self.line(format!("{isnull} = icmp eq ptr {hdr}, null"));
                let n = self.trap_counter;
                self.trap_counter += 1;
                self.line(format!("br i1 {isnull}, label %it_nil{n}, label %it_nn{n}"));
                let _ = writeln!(self.out, "it_nil{n}:");
                self.line(format!("br label %it_m{n}"));
                let _ = writeln!(self.out, "it_nn{n}:");
                let cp = self.v();
                self.line(format!("{cp} = getelementptr i8, ptr {hdr}, i64 0"));
                let ct = self.v();
                self.line(format!("{ct} = load i32, ptr {cp}, align 4"));
                let z = self.v();
                self.line(format!("{z} = zext i32 {ct} to i64"));
                self.line(format!("br label %it_m{n}"));
                let _ = writeln!(self.out, "it_m{n}:");
                let r = self.v();
                self.line(format!(
                    "{r} = phi i64 [ 0, %it_nil{n} ], [ {z}, %it_nn{n} ]"
                ));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, r);
            }
            _ => unreachable!("instruction is not part of the interface family"),
        }
        Ok(())
    }
}

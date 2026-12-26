use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    pub(super) fn emit_compare_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::CompareAt { ty, op, .. } => {
                let (_, b) = self.pop()?;
                let (_, a) = self.pop()?;
                let resolved = self.ctx.resolved(*ty);
                let r = self.v();
                match self.ctx.kind(resolved)? {
                    TypeKind::Interface { .. } => {
                        // Interface equality (`vm_values_equal` parity, Phase 1 M3-d):
                        // both-nil → true; exactly-one-nil → false; both non-nil →
                        // structural deep equality of payloads via the per-type
                        // `__eq_<N>` family dispatched by `utiny_iface_deep_eq`.
                        match op {
                            CompareOpV2::Eq | CompareOpV2::Ne => {
                                let h1 = self.v();
                                self.line(format!("{h1} = extractvalue {{ptr, ptr}} {a}, 0"));
                                let p1 = self.v();
                                self.line(format!("{p1} = extractvalue {{ptr, ptr}} {a}, 1"));
                                let h2 = self.v();
                                self.line(format!("{h2} = extractvalue {{ptr, ptr}} {b}, 0"));
                                let p2 = self.v();
                                self.line(format!("{p2} = extractvalue {{ptr, ptr}} {b}, 1"));
                                let hn1 = self.v();
                                self.line(format!("{hn1} = icmp eq ptr {h1}, null"));
                                let hn2 = self.v();
                                self.line(format!("{hn2} = icmp eq ptr {h2}, null"));
                                let both_nil = self.v();
                                self.line(format!("{both_nil} = and i1 {hn1}, {hn2}"));
                                let one_nil = self.v();
                                self.line(format!("{one_nil} = xor i1 {hn1}, {hn2}"));
                                let not_one = self.v();
                                self.line(format!("{not_one} = xor i1 {one_nil}, 1"));
                                // `@utiny_iface_deep_eq` is defined module-locally in
                                // `emit_itables`; a bare forward `call` suffices (no
                                // `declare`, which would collide with the `define`).
                                let call = self.v();
                                self.line(format!(
                                    "{call} = call i1 @utiny_iface_deep_eq(ptr {h1}, ptr {p1}, ptr {h2}, ptr {p2})"
                                ));
                                let deep = self.v();
                                self.line(format!("{deep} = and i1 {not_one}, {call}"));
                                let eq = self.v();
                                self.line(format!("{eq} = or i1 {both_nil}, {deep}"));
                                if matches!(op, CompareOpV2::Ne) {
                                    self.line(format!("{r} = xor i1 {eq}, 1"));
                                } else {
                                    self.line(format!("{r} = and i1 {eq}, 1"));
                                }
                            }
                            _ => {
                                return Err(native_codegen_error(
                                    "E-NATIVE-UNSUPPORTED-INST",
                                    "ordered comparison on interface values is not supported",
                                    "Go forbids ordering on interface types",
                                ));
                            }
                        }
                    }
                    TypeKind::String => {
                        // deterministic byte-wise string comparison via rt_core
                        match op {
                            CompareOpV2::Eq | CompareOpV2::Ne => {
                                self.rt_str_fn("utiny_str_eq", "i8", &["{ptr, i64}", "{ptr, i64}"]);
                                let c = self.v();
                                self.line(format!(
                                    "{c} = call i8 @utiny_str_eq({{ptr, i64}} {a}, {{ptr, i64}} {b})"
                                ));
                                let e = self.v();
                                self.line(format!("{e} = icmp ne i8 {c}, 0"));
                                if matches!(op, CompareOpV2::Ne) {
                                    self.line(format!("{r} = xor i1 {e}, 1"));
                                } else {
                                    self.line(format!("{r} = and i1 {e}, 1"));
                                }
                            }
                            _ => {
                                self.rt_str_fn(
                                    "utiny_str_cmp",
                                    "i32",
                                    &["{ptr, i64}", "{ptr, i64}"],
                                );
                                let c = self.v();
                                self.line(format!(
                                    "{c} = call i32 @utiny_str_cmp({{ptr, i64}} {a}, {{ptr, i64}} {b})"
                                ));
                                let pred = match op {
                                    CompareOpV2::Lt => "slt",
                                    CompareOpV2::Le => "sle",
                                    CompareOpV2::Gt => "sgt",
                                    CompareOpV2::Ge => "sge",
                                    _ => unreachable!(),
                                };
                                self.line(format!("{r} = icmp {pred} i32 {c}, 0"));
                            }
                        }
                    }
                    TypeKind::Float { width } => {
                        let ft = match width {
                            FloatWidth::F32 => "float",
                            FloatWidth::F64 => "double",
                        };
                        let pred = match op {
                            CompareOpV2::Eq => "oeq",
                            CompareOpV2::Ne => "une",
                            CompareOpV2::Lt => "olt",
                            CompareOpV2::Le => "ole",
                            CompareOpV2::Gt => "ogt",
                            CompareOpV2::Ge => "oge",
                        };
                        self.line(format!("{r} = fcmp {pred} {ft} {a}, {b}"));
                    }
                    TypeKind::Complex { elem } => {
                        let ft = match elem {
                            FloatWidth::F32 => "float",
                            FloatWidth::F64 => "double",
                        };
                        let ct = format!("{{{ft}, {ft}}}");
                        let ar = self.v();
                        self.line(format!("{ar} = extractvalue {ct} {a}, 0"));
                        let ai = self.v();
                        self.line(format!("{ai} = extractvalue {ct} {a}, 1"));
                        let br = self.v();
                        self.line(format!("{br} = extractvalue {ct} {b}, 0"));
                        let bi = self.v();
                        self.line(format!("{bi} = extractvalue {ct} {b}, 1"));
                        match op {
                            CompareOpV2::Eq => {
                                let re = self.v();
                                self.line(format!("{re} = fcmp oeq {ft} {ar}, {br}"));
                                let im = self.v();
                                self.line(format!("{im} = fcmp oeq {ft} {ai}, {bi}"));
                                self.line(format!("{r} = and i1 {re}, {im}"));
                            }
                            CompareOpV2::Ne => {
                                let re = self.v();
                                self.line(format!("{re} = fcmp une {ft} {ar}, {br}"));
                                let im = self.v();
                                self.line(format!("{im} = fcmp une {ft} {ai}, {bi}"));
                                self.line(format!("{r} = or i1 {re}, {im}"));
                            }
                            _ => {
                                return Err(native_codegen_error(
                                    "E-NATIVE-UNSUPPORTED-INST",
                                    "ordered comparison on complex values is not supported",
                                    "",
                                ));
                            }
                        }
                    }
                    TypeKind::Func {
                        is_closure: true, ..
                    } => match op {
                        CompareOpV2::Eq | CompareOpV2::Ne => {
                            let fa = self.v();
                            self.line(format!("{fa} = extractvalue {{ptr, ptr}} {a}, 0"));
                            let fb = self.v();
                            self.line(format!("{fb} = extractvalue {{ptr, ptr}} {b}, 0"));
                            let pred = if matches!(op, CompareOpV2::Eq) {
                                "eq"
                            } else {
                                "ne"
                            };
                            self.line(format!("{r} = icmp {pred} ptr {fa}, {fb}"));
                        }
                        _ => {
                            return Err(native_codegen_error(
                                "E-NATIVE-UNSUPPORTED-INST",
                                "ordered comparison on function values is not supported",
                                "",
                            ));
                        }
                    },
                    TypeKind::Slice { .. } => match op {
                        CompareOpV2::Eq | CompareOpV2::Ne => {
                            let pa = self.v();
                            self.line(format!("{pa} = extractvalue {{ptr, i64, i64}} {a}, 0"));
                            let pb = self.v();
                            self.line(format!("{pb} = extractvalue {{ptr, i64, i64}} {b}, 0"));
                            let pred = if matches!(op, CompareOpV2::Eq) {
                                "eq"
                            } else {
                                "ne"
                            };
                            self.line(format!("{r} = icmp {pred} ptr {pa}, {pb}"));
                        }
                        _ => {
                            return Err(native_codegen_error(
                                "E-NATIVE-UNSUPPORTED-INST",
                                "ordered comparison on slice values is not supported",
                                "",
                            ));
                        }
                    },
                    TypeKind::Struct { .. } | TypeKind::Array { .. } => match op {
                        CompareOpV2::Eq | CompareOpV2::Ne => {
                            let ap = self.spill(resolved, &a)?;
                            let bp = self.spill(resolved, &b)?;
                            self.em.needed_eq_types.insert(resolved);
                            let id = resolved.0;
                            if matches!(op, CompareOpV2::Ne) {
                                let eq = self.v();
                                self.line(format!(
                                    "{eq} = call i1 @\"__eq_{id}\"(ptr {ap}, ptr {bp})"
                                ));
                                self.line(format!("{r} = xor i1 {eq}, 1"));
                            } else {
                                self.line(format!(
                                    "{r} = call i1 @\"__eq_{id}\"(ptr {ap}, ptr {bp})"
                                ));
                            }
                        }
                        _ => {
                            return Err(native_codegen_error(
                                "E-NATIVE-UNSUPPORTED-INST",
                                "ordered comparison on aggregate values is not supported",
                                "",
                            ));
                        }
                    },
                    TypeKind::Pointer { .. }
                    | TypeKind::Map { .. }
                    | TypeKind::Chan { .. }
                    | TypeKind::Rc { .. }
                    | TypeKind::RefCell { .. }
                    | TypeKind::Func {
                        is_closure: false, ..
                    } => {
                        // Byte-address ordering (`icmp ult/ule/ugt/uge`) matches the
                        // global pointer ordering for same-object comparisons.
                        let pred = match op {
                            CompareOpV2::Eq => "eq",
                            CompareOpV2::Ne => "ne",
                            CompareOpV2::Lt => "ult",
                            CompareOpV2::Le => "ule",
                            CompareOpV2::Gt => "ugt",
                            CompareOpV2::Ge => "uge",
                        };
                        let pt = self.llvm_ty(resolved)?;
                        // A literal `0` null-pointer constant must be `null`, not the
                        // integer `0`, or LLVM rejects `icmp ... ptr X, 0`.
                        let a_n = if a == "0" { "null" } else { &a };
                        let b_n = if b == "0" { "null" } else { &b };
                        self.line(format!("{r} = icmp {pred} {pt} {a_n}, {b_n}"));
                    }
                    _ => {
                        let (_, signed) = self.ctx.int_bits_signed(resolved)?;
                        let it = self.llvm_ty(resolved)?;
                        let pred = match (op, signed) {
                            (CompareOpV2::Eq, _) => "eq".to_owned(),
                            (CompareOpV2::Ne, _) => "ne".to_owned(),
                            (CompareOpV2::Lt, true) => "slt".to_owned(),
                            (CompareOpV2::Le, true) => "sle".to_owned(),
                            (CompareOpV2::Gt, true) => "sgt".to_owned(),
                            (CompareOpV2::Ge, true) => "sge".to_owned(),
                            (CompareOpV2::Lt, false) => "ult".to_owned(),
                            (CompareOpV2::Le, false) => "ule".to_owned(),
                            (CompareOpV2::Gt, false) => "ugt".to_owned(),
                            (CompareOpV2::Ge, false) => "uge".to_owned(),
                        };
                        self.line(format!("{r} = icmp {pred} {it} {a}, {b}"));
                    }
                }
                let bool_ty = TypeId(1);
                self.push(bool_ty, r);
            }
            InstructionV2::Not => {
                let (_, a) = self.pop()?;
                let r = self.v();
                self.line(format!("{r} = xor i1 {a}, 1"));
                self.push(TypeId(1), r);
            }
            _ => unreachable!("instruction is not part of the compare family"),
        }
        Ok(())
    }
}

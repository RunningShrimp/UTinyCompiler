use super::support::{invalid, unsupported_inst, unsupported_type};

use super::*;

impl Lowerer<'_> {
    pub(super) fn lower_inst_interface(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::MakeInterface {
                iface_ty,
                concrete_ty,
                ..
            } => {
                let methods = self.iface_method_set(*concrete_ty)?;
                let payload = self.pop(stack, "interface payload")?;
                let dst = self.fresh();
                self.emit(LirInst::Interface {
                    dst: Some(dst),
                    op: LirInterfaceOp::Make {
                        concrete_ty: concrete_ty.0,
                        methods,
                    },
                    args: vec![payload.reg],
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: *iface_ty,
                });
            }
            InstructionV2::WidenInterface { dst_iface_ty, .. } => {
                let handle = self.pop(stack, "interface widen")?;
                let dst = self.fresh();
                self.emit(LirInst::Interface {
                    dst: Some(dst),
                    op: LirInterfaceOp::Widen,
                    args: vec![handle.reg],
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: *dst_iface_ty,
                });
            }
            InstructionV2::CallInterfaceAt {
                iface_ty,
                method_idx,
                ..
            } => self.lower_interface_call(*iface_ty, *method_idx, stack)?,
            InstructionV2::TypeAssertAt {
                target_ty, checked, ..
            } => self.lower_type_assert(*target_ty, *checked, stack)?,
            InstructionV2::InterfaceTypeId(_) => {
                let handle = self.pop(stack, "interface type id")?;
                let dst = self.fresh();
                self.emit(LirInst::Interface {
                    dst: Some(dst),
                    op: LirInterfaceOp::TypeId,
                    args: vec![handle.reg],
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: self.table.i64_id(),
                });
            }
            _ => unreachable!("lower_inst_interface handles only interface instructions"),
        }
        Ok(())
    }

    fn lower_interface_call(
        &mut self,
        iface_ty: TypeId,
        method_idx: usize,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        let sig = self.kind(iface_ty)?.clone();
        let sig = match sig {
            TypeKind::Interface { methods, .. } => {
                methods.get(method_idx).cloned().ok_or_else(|| {
                    invalid(
                        "E-IR-ITABLE",
                        format!("method {method_idx} is out of bounds for the interface"),
                    )
                })?
            }
            other => {
                return Err(invalid(
                    "E-IR-TYPE",
                    format!("expected an interface type for a method call, got {other:?}"),
                ));
            }
        };
        if sig.results.len() > 1 {
            return Err(unsupported_inst(format!(
                "interface method {} returns {} values; multi-result calls are not yet lowerable",
                sig.name,
                sig.results.len()
            )));
        }
        let mut args = Vec::with_capacity(sig.params.len());
        for _ in 0..sig.params.len() {
            args.push(self.pop(stack, "interface call argument")?.reg);
        }
        args.reverse();
        let receiver = self.pop(stack, "interface call receiver")?;
        let mut lir_args = Vec::with_capacity(args.len() + 1);
        lir_args.push(receiver.reg);
        lir_args.extend(args);
        let params = sig
            .params
            .iter()
            .map(|&p| self.lir_ty(p))
            .collect::<DiagnosticResult<Vec<_>>>()?;
        let results = sig
            .results
            .iter()
            .map(|&r| self.lir_ty(r))
            .collect::<DiagnosticResult<Vec<_>>>()?;
        let method = LirIfaceMethodSig {
            name: sig.name,
            params,
            results,
        };
        match sig.results.first() {
            Some(&rty) => {
                if self.is_aggregate(rty) {
                    return Err(unsupported_type(format!(
                        "interface method {} returns an aggregate value",
                        method.name
                    )));
                }
                let lty = self.lir_ty(rty)?;
                let dst = self.fresh();
                self.emit(LirInst::Interface {
                    dst: Some(dst),
                    op: LirInterfaceOp::Call {
                        method,
                        result: Some(lty),
                    },
                    args: lir_args,
                });
                stack.push(TypedReg { reg: dst, ty: rty });
            }
            None => self.emit(LirInst::Interface {
                dst: None,
                op: LirInterfaceOp::Call {
                    method,
                    result: None,
                },
                args: lir_args,
            }),
        }
        Ok(())
    }

    fn lower_type_assert(
        &mut self,
        target_ty: TypeId,
        checked: bool,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        let (target, value_ty) = match self.kind(target_ty)? {
            TypeKind::Interface { methods, .. } => (
                LirIfaceTarget::Interface(self.method_sigs(methods)?),
                LirType::Ptr,
            ),
            _ => (
                LirIfaceTarget::Concrete(target_ty.0),
                self.lir_ty(target_ty)?,
            ),
        };
        let handle = self.pop(stack, "interface assertion")?;
        let value = self.fresh();
        self.emit(LirInst::Interface {
            dst: Some(value),
            op: LirInterfaceOp::Assert {
                target: target.clone(),
                checked,
                value: value_ty,
            },
            args: vec![handle.reg],
        });
        stack.push(TypedReg {
            reg: value,
            ty: target_ty,
        });
        if checked {
            let ok = self.fresh();
            self.emit(LirInst::Interface {
                dst: Some(ok),
                op: LirInterfaceOp::Has { target },
                args: vec![handle.reg],
            });
            stack.push(TypedReg {
                reg: ok,
                ty: self.table.bool_id(),
            });
        }
        Ok(())
    }

    /// Every method the concrete type implements, from the program itables.
    fn iface_method_set(&self, concrete: TypeId) -> DiagnosticResult<Vec<LirIfaceMethod>> {
        let concrete = self.table.unwrap_named(concrete);
        let mut out: Vec<LirIfaceMethod> = Vec::new();
        for it in self.itables {
            if self.table.unwrap_named(it.concrete_ty) != concrete {
                continue;
            }
            let sigs = match self.kind(it.interface_ty)? {
                TypeKind::Interface { methods, .. } => methods.clone(),
                other => {
                    return Err(invalid(
                        "E-IR-TYPE",
                        format!("itable interface type is not an interface: {other:?}"),
                    ));
                }
            };
            if sigs.len() != it.methods.len() {
                return Err(invalid(
                    "E-IR-ITABLE",
                    format!(
                        "itable lists {} method entries for {} interface signatures",
                        it.methods.len(),
                        sigs.len()
                    ),
                ));
            }
            for (sig, &function) in sigs.iter().zip(it.methods.iter()) {
                let params = sig
                    .params
                    .iter()
                    .map(|&p| self.lir_ty(p))
                    .collect::<DiagnosticResult<Vec<_>>>()?;
                let results = sig
                    .results
                    .iter()
                    .map(|&r| self.lir_ty(r))
                    .collect::<DiagnosticResult<Vec<_>>>()?;
                let method = LirIfaceMethod {
                    name: sig.name.clone(),
                    params,
                    results,
                    function,
                };
                match out.iter().find(|m| {
                    m.name == method.name
                        && m.params == method.params
                        && m.results == method.results
                }) {
                    Some(prev) if prev.function != method.function => {
                        return Err(invalid(
                            "E-IR-ITABLE",
                            format!(
                                "method {} is implemented by both function {} and function {}",
                                method.name, prev.function, method.function
                            ),
                        ));
                    }
                    Some(_) => {}
                    None => out.push(method),
                }
            }
        }
        if out.is_empty() {
            return Err(invalid(
                "E-IR-ITABLE",
                "the concrete type implements no interface registered in this program",
            ));
        }
        Ok(out)
    }

    fn method_sigs(
        &self,
        methods: &[InterfaceMethodSig],
    ) -> DiagnosticResult<Vec<LirIfaceMethodSig>> {
        methods
            .iter()
            .map(|sig| {
                Ok(LirIfaceMethodSig {
                    name: sig.name.clone(),
                    params: sig
                        .params
                        .iter()
                        .map(|&p| self.lir_ty(p))
                        .collect::<DiagnosticResult<Vec<_>>>()?,
                    results: sig
                        .results
                        .iter()
                        .map(|&r| self.lir_ty(r))
                        .collect::<DiagnosticResult<Vec<_>>>()?,
                })
            })
            .collect()
    }
}

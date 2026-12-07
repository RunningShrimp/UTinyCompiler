use std::collections::BTreeMap;

use utiny_lir::{LirIfaceTarget, LirInterfaceOp, LirType, Reg};

use super::{IfaceVal, InterpError, LirInterp, Val, mask};

impl LirInterp {
    /// Executes one interface operation against the handle side table.
    pub(super) fn exec_interface(
        &mut self,
        dst: &Option<Reg>,
        op: &LirInterfaceOp,
        args: &[Reg],
        regs: &mut BTreeMap<u32, Val>,
    ) -> Result<(), InterpError> {
        match op {
            LirInterfaceOp::Make {
                concrete_ty,
                methods,
            } => {
                let payload = Self::reg(regs, args[0])?;
                self.interfaces.push(IfaceVal {
                    concrete: *concrete_ty,
                    methods: methods.clone(),
                    payload,
                });
                // Handle 0 stays reserved so it can act as the nil interface.
                let bits = self.interfaces.len() as u64;
                if let Some(d) = dst {
                    regs.insert(
                        d.0,
                        Val {
                            ty: LirType::Ptr,
                            bits,
                        },
                    );
                }
            }
            LirInterfaceOp::Widen => {
                let handle = Self::reg(regs, args[0])?.bits;
                if let Some(d) = dst {
                    regs.insert(
                        d.0,
                        Val {
                            ty: LirType::Ptr,
                            bits: handle,
                        },
                    );
                }
            }
            LirInterfaceOp::Call { method, result } => {
                let handle = Self::reg(regs, args[0])?.bits;
                if handle == 0 {
                    return Err(InterpError::Trap("E-VM-NIL-INTERFACE".to_owned()));
                }
                let idx = (handle - 1) as usize;
                let iface = self.interfaces.get(idx).ok_or_else(|| {
                    InterpError::Other(format!("interface handle {handle} is not known"))
                })?;
                let target = iface
                    .methods
                    .iter()
                    .find(|m| {
                        m.name == method.name
                            && m.params == method.params
                            && m.results == method.results
                    })
                    .ok_or_else(|| InterpError::Trap("E-VM-NIL-INTERFACE".to_owned()))?;
                let payload = iface.payload;
                let function = target.function;
                let mut callee_args = Vec::with_capacity(args.len());
                callee_args.push(payload);
                for r in &args[1..] {
                    callee_args.push(Self::reg(regs, *r)?);
                }
                let name = self.order.get(function).cloned().ok_or_else(|| {
                    InterpError::Other(format!("function index {function} is not known"))
                })?;
                let values = self.call_symbol(&name, &callee_args)?;
                if let (Some(d), Some(ty)) = (dst, result) {
                    let bits = values.first().map(|v| mask(*ty, v.bits)).ok_or_else(|| {
                        InterpError::Other(format!("interface method {name} returned no value"))
                    })?;
                    regs.insert(d.0, Val { ty: *ty, bits });
                }
            }
            LirInterfaceOp::Assert {
                target,
                checked,
                value,
            } => {
                let handle = Self::reg(regs, args[0])?.bits;
                let ok = self.iface_matches(target, handle)?;
                if !ok && !*checked {
                    return Err(InterpError::Trap("E-VM-TYPE-ASSERT".to_owned()));
                }
                let bits = if ok {
                    match target {
                        LirIfaceTarget::Concrete(_) => {
                            self.interfaces[handle as usize - 1].payload.bits
                        }
                        LirIfaceTarget::Interface(_) => handle,
                    }
                } else {
                    0
                };
                if let Some(d) = dst {
                    regs.insert(d.0, Val { ty: *value, bits });
                }
            }
            LirInterfaceOp::Has { target } => {
                let handle = Self::reg(regs, args[0])?.bits;
                let ok = self.iface_matches(target, handle)?;
                if let Some(d) = dst {
                    regs.insert(
                        d.0,
                        Val {
                            ty: LirType::Bool,
                            bits: u64::from(ok),
                        },
                    );
                }
            }
            LirInterfaceOp::TypeId => {
                let handle = Self::reg(regs, args[0])?.bits;
                let bits = if handle == 0 {
                    0
                } else {
                    let idx = (handle - 1) as usize;
                    let iface = self.interfaces.get(idx).ok_or_else(|| {
                        InterpError::Other(format!("interface handle {handle} is not known"))
                    })?;
                    iface.concrete as u64
                };
                if let Some(d) = dst {
                    regs.insert(
                        d.0,
                        Val {
                            ty: LirType::I64,
                            bits,
                        },
                    );
                }
            }
        }
        Ok(())
    }

    fn iface_matches(&self, target: &LirIfaceTarget, handle: u64) -> Result<bool, InterpError> {
        if handle == 0 {
            return Ok(false);
        }
        let idx = (handle - 1) as usize;
        let iface = self
            .interfaces
            .get(idx)
            .ok_or_else(|| InterpError::Other(format!("interface handle {handle} is not known")))?;
        Ok(match target {
            LirIfaceTarget::Concrete(ty) => iface.concrete == *ty,
            LirIfaceTarget::Interface(sigs) => sigs.iter().all(|sig| {
                iface.methods.iter().any(|m| {
                    m.name == sig.name && m.params == sig.params && m.results == sig.results
                })
            }),
        })
    }
}

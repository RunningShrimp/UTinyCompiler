use super::frame::FrameV2;
use super::state::VmState;
use super::*;

pub(super) fn step_interface(
    verified: &VerifiedIrV2,
    st: &mut VmState,
    inst: &InstructionV2,
) -> DiagnosticResult<()> {
    let program = verified.program();
    let table = &program.type_table;
    let VmState {
        frames,
        stack,
        limits,
        ..
    } = st;
    match inst {
        InstructionV2::MakeClosure {
            function,
            env_ptr_ty,
            ..
        } => {
            let env = if env_ptr_ty.is_some() {
                let VmValue::Pointer { handle } = stack.pop().expect("stack") else {
                    unreachable!()
                };
                Some(handle)
            } else {
                None
            };
            stack.push(VmValue::Closure {
                function: Some(*function),
                env,
            });
        }
        InstructionV2::MakeInterface {
            concrete_ty,
            itable_idx,
            ..
        } => {
            let val = stack.pop().expect("stack");
            stack.push(VmValue::Interface {
                concrete_ty: Some(*concrete_ty),
                itable_idx: *itable_idx,
                payload: Some(Box::new(val)),
            });
        }
        InstructionV2::WidenInterface { dst_iface_ty, .. } => {
            let VmValue::Interface {
                concrete_ty,
                payload,
                ..
            } = stack.pop().expect("stack")
            else {
                unreachable!()
            };
            let dst_resolved = table.unwrap_named(*dst_iface_ty);
            let TypeKind::Interface { methods, .. } = table.get(dst_resolved).expect("dst iface")
            else {
                unreachable!()
            };
            match (concrete_ty, payload) {
                (Some(ct), Some(p)) => {
                    let new_it = if methods.is_empty() {
                        None
                    } else {
                        program.itables.iter().position(|it| {
                            table.unwrap_named(it.interface_ty) == dst_resolved
                                && it.concrete_ty == ct
                        })
                    };
                    stack.push(VmValue::Interface {
                        concrete_ty: Some(ct),
                        itable_idx: new_it,
                        payload: Some(p),
                    });
                }
                _ => stack.push(VmValue::Interface {
                    concrete_ty: None,
                    itable_idx: None,
                    payload: None,
                }),
            }
        }
        InstructionV2::CallInterfaceAt {
            iface_ty,
            method_idx,
            source,
        } => {
            let TypeKind::Interface { methods, .. } =
                table.get(table.unwrap_named(*iface_ty)).expect("iface ty")
            else {
                unreachable!()
            };
            let argc = methods[*method_idx].params.len();
            let arg_split = stack.len() - argc;
            let args = stack.split_off(arg_split);
            let VmValue::Interface {
                itable_idx,
                payload,
                ..
            } = stack.pop().expect("stack")
            else {
                unreachable!()
            };
            let (Some(it_idx), Some(recv)) = (itable_idx, payload) else {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-NIL-INTERFACE",
                    "method call on nil interface value",
                    "ensure the interface value holds a non-nil concrete value before calling",
                    Some(source),
                ));
            };
            let callee = program.itables[it_idx].methods[*method_idx];
            if frames.len() == limits.max_frames {
                return Err(Diagnostic::project_config(
                    "E-VM-FRAME-BUDGET",
                    "execution call depth budget is exhausted",
                    "increase max_frames or inspect recursive calls",
                ));
            }
            let mut called = FrameV2::new(verified, callee);
            called.locals[0] = Some(*recv);
            for (slot, arg) in called.locals[1..1 + argc].iter_mut().zip(args) {
                *slot = Some(arg);
            }
            called.is_defer_frame = frames.last().is_some_and(|f| f.is_defer_wrapper);
            called.stack_base = stack.len();
            frames.push(called);
        }
        InstructionV2::TypeAssertAt {
            target_ty,
            checked,
            source,
            ..
        } => {
            let VmValue::Interface {
                concrete_ty,
                payload,
                ..
            } = stack.pop().expect("stack")
            else {
                unreachable!()
            };
            let target_resolved = table.unwrap_named(*target_ty);
            let target_is_iface =
                matches!(table.get(target_resolved), Some(TypeKind::Interface { .. }));
            let matched: Option<VmValue> = match (concrete_ty, payload) {
                (Some(ct), Some(p)) if target_is_iface => {
                    let TypeKind::Interface { methods, .. } =
                        table.get(target_resolved).expect("iface")
                    else {
                        unreachable!()
                    };
                    if methods.is_empty() {
                        Some(VmValue::Interface {
                            concrete_ty: Some(ct),
                            itable_idx: None,
                            payload: Some(p),
                        })
                    } else {
                        program
                            .itables
                            .iter()
                            .position(|it| {
                                table.unwrap_named(it.interface_ty) == target_resolved
                                    && it.concrete_ty == ct
                            })
                            .map(|it_idx| VmValue::Interface {
                                concrete_ty: Some(ct),
                                itable_idx: Some(it_idx),
                                payload: Some(p),
                            })
                    }
                }
                (Some(ct), Some(p)) if ct == *target_ty => Some(*p),
                _ => None,
            };
            match matched {
                Some(val) => {
                    stack.push(val);
                    if *checked {
                        stack.push(VmValue::Bool { value: true });
                    }
                }
                None => {
                    if *checked {
                        stack.push(zero_value(table, *target_ty));
                        stack.push(VmValue::Bool { value: false });
                    } else {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-TYPE-ASSERT",
                            "interface type assertion failed",
                            "use comma-ok form `v, ok := x.(T)` or ensure dynamic type matches",
                            Some(source),
                        ));
                    }
                }
            }
        }
        InstructionV2::InterfaceTypeId(_) => {
            let VmValue::Interface { concrete_ty, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            stack.push(VmValue::Int {
                width: IntWidth::I64,
                signed: true,
                bits: concrete_ty.map_or(0, |t| u64::from(t.0)),
            });
        }
        _ => unreachable!("interface dispatch"),
    }
    Ok(())
}

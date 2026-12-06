use super::frame::FrameV2;
use super::state::VmState;
use super::*;

pub(super) fn step_enum_dyn(
    verified: &VerifiedIrV2,
    st: &mut VmState,
    inst: &InstructionV2,
) -> DiagnosticResult<()> {
    let program = verified.program();
    let table = &program.type_table;
    let VmState {
        dyn_arena,
        frames,
        stack,
        limits,
        ..
    } = st;
    match inst {
        InstructionV2::SliceFromArrayPtr {
            slice_ty,
            array_ptr_ty,
        } => {
            let VmValue::Pointer { handle } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let TypeKind::Slice { elem } =
                *table.get(table.unwrap_named(*slice_ty)).expect("slice")
            else {
                unreachable!()
            };
            let TypeKind::Pointer { target, .. } =
                *table.get(table.unwrap_named(*array_ptr_ty)).expect("ptr")
            else {
                unreachable!()
            };
            let TypeKind::Array { len, .. } =
                *table.get(table.unwrap_named(target)).expect("array")
            else {
                unreachable!()
            };
            stack.push(VmValue::Slice {
                elem_ty: elem,
                data: handle,
                len: len as usize,
                cap: len as usize,
            });
        }
        InstructionV2::MakeTaggedEnum { ty, variant_idx } => {
            let resolved = table.unwrap_named(*ty);
            let TypeKind::TaggedEnum { variants, .. } =
                table.get(resolved).expect("verified tagged enum")
            else {
                unreachable!()
            };
            let variant = &variants[*variant_idx];
            let mut fields = vec![VmValue::Bool { value: false }; variant.payload.len()];
            for slot in fields.iter_mut().rev() {
                *slot = stack.pop().expect("stack");
            }
            stack.push(VmValue::TaggedEnum {
                ty: resolved,
                tag: variant.tag,
                variant_idx: *variant_idx,
                fields,
            });
        }
        InstructionV2::TaggedEnumTag { .. } => {
            let VmValue::TaggedEnum { tag, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            stack.push(VmValue::Int {
                width: IntWidth::I32,
                signed: false,
                bits: u64::from(tag),
            });
        }
        InstructionV2::TaggedEnumPayloadAt {
            variant_idx,
            field_idx,
            source,
            ..
        } => {
            let VmValue::TaggedEnum {
                variant_idx: actual_idx,
                fields,
                ..
            } = stack.pop().expect("stack")
            else {
                unreachable!()
            };
            if actual_idx != *variant_idx {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-ENUM-TAG",
                    format!(
                        "tagged enum variant mismatch: expected variant #{variant_idx}, found #{actual_idx}"
                    ),
                    "check the active enum tag before extracting its payload",
                    Some(source),
                ));
            }
            stack.push(fields[*field_idx].clone());
        }
        InstructionV2::DynBox { .. } => {
            let val = stack.pop().expect("stack");
            stack.push(VmValue::Dyn(box_vm_value(val)));
        }
        InstructionV2::DynUnboxAt { to_ty, source } => {
            let VmValue::Dyn(d) = stack.pop().expect("stack") else {
                unreachable!()
            };
            stack.push(unbox_dyn_value(table, *to_ty, d, source)?);
        }
        InstructionV2::DynConst { lit } => {
            stack.push(VmValue::Dyn(eval_dyn_const(lit)));
        }
        InstructionV2::DynUnaryAt { op, source } => {
            let VmValue::Dyn(d) = stack.pop().expect("stack") else {
                unreachable!()
            };
            stack.push(dyn_arena.eval_unary(*op, d, source)?);
        }
        InstructionV2::DynBinaryAt { op, source } => {
            let VmValue::Dyn(rhs) = stack.pop().expect("stack") else {
                unreachable!()
            };
            let VmValue::Dyn(lhs) = stack.pop().expect("stack") else {
                unreachable!()
            };
            stack.push(dyn_arena.eval_binary(*op, lhs, rhs, source)?);
        }
        InstructionV2::DynContainerAt { op, arity, source } => {
            if *op == DynContainerOp::CallDyn {
                let mut call_args = vec![DynVal::Null; *arity];
                for slot in call_args.iter_mut().rev() {
                    let VmValue::Dyn(d) = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    *slot = d;
                }
                let VmValue::Dyn(callee) = stack.pop().expect("stack") else {
                    unreachable!()
                };
                let DynVal::Func { function, env } = callee else {
                    return Err(Diagnostic::runtime_fault(
                        "E-VM-DYN-TYPE",
                        "object is not callable",
                        "only functions or closures can be invoked via CallDyn",
                        Some(source),
                    ));
                };
                let callee_fn = program.functions.get(function).ok_or_else(|| {
                    Diagnostic::runtime_fault(
                        "E-VM-DYN-TYPE",
                        "invalid dynamic function index",
                        "rebuild with valid IR v2",
                        Some(source),
                    )
                })?;
                let env_offset = usize::from(env.is_some());
                if callee_fn.params.len() != call_args.len() + env_offset
                    || callee_fn.results.len() != 1
                {
                    return Err(Diagnostic::runtime_fault(
                        "E-VM-DYN-TYPE",
                        format!(
                            "dynamic call arity mismatch: expected {} args, got {}",
                            callee_fn.params.len().saturating_sub(env_offset),
                            call_args.len()
                        ),
                        "pass the exact number of arguments expected by the callable",
                        Some(source),
                    ));
                }
                if frames.len() >= limits.max_frames {
                    return Err(Diagnostic::project_config(
                        "E-VM-FRAME-BUDGET",
                        "execution call depth budget is exhausted",
                        "increase max_frames or inspect recursive calls",
                    ));
                }
                let mut called = FrameV2::new(verified, function);
                if let Some(handle) = env {
                    called.locals[0] = Some(VmValue::Pointer { handle });
                }
                for (i, arg) in call_args.into_iter().enumerate() {
                    called.locals[env_offset + i] = Some(VmValue::Dyn(arg));
                }
                called.stack_base = stack.len();
                frames.push(called);
            } else {
                let pop_count = match op {
                    DynContainerOp::MakeTuple
                    | DynContainerOp::MakeList
                    | DynContainerOp::MakeSet => *arity,
                    DynContainerOp::MakeDict => *arity * 2,
                    DynContainerOp::MakeObject { .. } => 0,
                    DynContainerOp::ListPush
                    | DynContainerOp::ListExtend
                    | DynContainerOp::ListRemove
                    | DynContainerOp::DelItem
                    | DynContainerOp::DictUpdate
                    | DynContainerOp::SetAdd
                    | DynContainerOp::SetDiscard
                    | DynContainerOp::ObjDelAttr
                    | DynContainerOp::SetUnion
                    | DynContainerOp::SetInter
                    | DynContainerOp::SetDiff
                    | DynContainerOp::ObjGetAttr
                    | DynContainerOp::ObjHasAttr => 2,
                    DynContainerOp::ListPop
                    | DynContainerOp::DictKeys
                    | DynContainerOp::DictValues
                    | DynContainerOp::DictItems
                    | DynContainerOp::ObjAttrsDict
                    | DynContainerOp::ListReverse
                    | DynContainerOp::ListSort
                    | DynContainerOp::ObjClassId => 1,
                    DynContainerOp::ListInsert
                    | DynContainerOp::SetItem
                    | DynContainerOp::ObjSetAttr
                    | DynContainerOp::DictGetDefault
                    | DynContainerOp::DictPop => 3,
                    DynContainerOp::SliceGet => 4,
                    DynContainerOp::SliceSet => 5,
                    DynContainerOp::CallDyn => unreachable!(),
                };
                let mut args = vec![DynVal::Null; pop_count];
                for slot in args.iter_mut().rev() {
                    let VmValue::Dyn(d) = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    *slot = d;
                }
                if let Some(res) = dyn_arena.eval_container_non_call(*op, args, source)? {
                    stack.push(res);
                }
            }
        }
        _ => unreachable!("enum_dyn dispatch"),
    }
    Ok(())
}

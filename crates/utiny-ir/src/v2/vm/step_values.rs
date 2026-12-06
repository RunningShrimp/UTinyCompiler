use super::stack::pop_bounds_index;
use super::state::VmState;
use super::value::normalize_bitfield;
use super::*;

pub(super) fn step_values(
    verified: &VerifiedIrV2,
    st: &mut VmState,
    inst: &InstructionV2,
) -> DiagnosticResult<()> {
    let program = verified.program();
    let table = &program.type_table;
    let VmState {
        mem, stack, frames, ..
    } = st;
    let frame = frames.last_mut().expect("active frame");
    match inst {
        InstructionV2::ConstUnit => {}
        InstructionV2::ConstBool(v) => stack.push(VmValue::Bool { value: *v }),
        InstructionV2::ConstInt { ty, bits } => {
            let TypeKind::Int { width, signed } = *table.get(*ty).expect("verified ty") else {
                unreachable!()
            };
            stack.push(VmValue::Int {
                width,
                signed,
                bits: truncate_bits(*bits, width.bits()),
            });
        }
        InstructionV2::ConstFloat { ty, bits } => match *table.get(*ty).expect("verified ty") {
            TypeKind::Float {
                width: FloatWidth::F32,
            } => stack.push(VmValue::Float32 {
                bits: canonicalize_f32(f32::from_bits(*bits as u32)),
            }),
            TypeKind::Float {
                width: FloatWidth::F64,
            } => stack.push(VmValue::Float64 {
                bits: canonicalize_f64(f64::from_bits(*bits)),
            }),
            _ => unreachable!(),
        },
        InstructionV2::ConstComplex {
            ty,
            re_bits,
            im_bits,
        } => match *table.get(*ty).expect("verified ty") {
            TypeKind::Complex {
                elem: FloatWidth::F32,
            } => stack.push(VmValue::Complex64 {
                re_bits: canonicalize_f32(f32::from_bits(*re_bits as u32)),
                im_bits: canonicalize_f32(f32::from_bits(*im_bits as u32)),
            }),
            TypeKind::Complex {
                elem: FloatWidth::F64,
            } => stack.push(VmValue::Complex128 {
                re_bits: canonicalize_f64(f64::from_bits(*re_bits)),
                im_bits: canonicalize_f64(f64::from_bits(*im_bits)),
            }),
            _ => unreachable!(),
        },
        InstructionV2::ConstString(bytes) => {
            stack.push(VmValue::String {
                bytes: bytes.clone(),
            });
        }
        InstructionV2::ConstNull(ty) => stack.push(zero_value(table, *ty)),
        InstructionV2::ConstFunc { function, .. } => {
            stack.push(VmValue::FuncPtr {
                function: Some(*function),
            });
        }
        InstructionV2::ZeroInit(ty) => stack.push(zero_value(table, *ty)),
        InstructionV2::Local(slot, _) => frame.locals[*slot] = None,
        InstructionV2::LoadLocal(slot) => {
            stack.push(frame.locals[*slot].clone().expect("verified init local"));
        }
        InstructionV2::StoreLocal(slot) => {
            frame.locals[*slot] = Some(stack.pop().expect("verified stack"));
        }
        InstructionV2::MakeArray { ty, len } => {
            let TypeKind::Array { elem, .. } = *table.get(*ty).expect("verified array") else {
                unreachable!()
            };
            let split = stack.len() - (*len as usize);
            let elems = stack.split_off(split);
            stack.push(VmValue::Array {
                elem_ty: elem,
                elems,
            });
        }
        InstructionV2::MakeStruct { ty } => {
            let TypeKind::Struct { fields: defs, .. } = table.get(*ty).expect("verified struct")
            else {
                unreachable!()
            };
            let split = stack.len() - defs.len();
            let mut fields = stack.split_off(split);
            for (val, def) in fields.iter_mut().zip(defs) {
                if let Some(bf) = def.bitfield {
                    *val = normalize_bitfield(val.clone(), bf);
                }
            }
            stack.push(VmValue::Struct { ty: *ty, fields });
        }
        InstructionV2::MakeUnion { ty, field_idx } => {
            let TypeKind::Union { fields, size, .. } = table.get(*ty).expect("verified union")
            else {
                unreachable!()
            };
            let fval = stack.pop().expect("stack");
            let dummy_span = SourceSpan {
                file: "union".to_owned(),
                start: 0,
                end: 0,
            };
            let (bytes, provenance) = encode_union_field(
                table,
                &mut *mem,
                *size as usize,
                fields[*field_idx].ty,
                &fval,
                &dummy_span,
            )?;
            stack.push(VmValue::Union {
                ty: *ty,
                bytes,
                provenance,
            });
        }
        InstructionV2::IndexArrayAt { source, .. } => {
            let idx_val = stack.pop().expect("stack");
            let VmValue::Array { elems, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let idx = pop_bounds_index(idx_val, elems.len(), "E-VM-ARRAY-BOUNDS", source)?;
            stack.push(elems[idx].clone());
        }
        InstructionV2::SetArrayElemAt { source, .. } => {
            let new_val = stack.pop().expect("stack");
            let idx_val = stack.pop().expect("stack");
            let VmValue::Array { elem_ty, mut elems } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let idx = pop_bounds_index(idx_val, elems.len(), "E-VM-ARRAY-BOUNDS", source)?;
            elems[idx] = new_val;
            stack.push(VmValue::Array { elem_ty, elems });
        }
        InstructionV2::ProjectField { ty, field_idx } => {
            let VmValue::Struct { fields, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let mut val = fields[*field_idx].clone();
            if let Some(TypeKind::Struct { fields: defs, .. }) = table.get(*ty) {
                if let Some(bf) = defs[*field_idx].bitfield {
                    val = normalize_bitfield(val, bf);
                }
            }
            stack.push(val);
        }
        InstructionV2::SetField { ty, field_idx } => {
            let mut new_val = stack.pop().expect("stack");
            let VmValue::Struct {
                ty: sty,
                mut fields,
            } = stack.pop().expect("stack")
            else {
                unreachable!()
            };
            if let Some(TypeKind::Struct { fields: defs, .. }) = table.get(*ty) {
                if let Some(bf) = defs[*field_idx].bitfield {
                    new_val = normalize_bitfield(new_val, bf);
                }
            }
            fields[*field_idx] = new_val;
            stack.push(VmValue::Struct { ty: sty, fields });
        }
        InstructionV2::ReadUnionFieldAt {
            ty,
            field_idx,
            source,
        } => {
            let TypeKind::Union { fields, .. } = table.get(*ty).expect("verified union") else {
                unreachable!()
            };
            let VmValue::Union {
                bytes, provenance, ..
            } = stack.pop().expect("stack")
            else {
                unreachable!()
            };
            let decoded = decode_union_field(
                table,
                &mut *mem,
                &bytes,
                provenance,
                fields[*field_idx].ty,
                source,
            )?;
            stack.push(decoded);
        }
        InstructionV2::WriteUnionFieldAt {
            ty,
            field_idx,
            source,
        } => {
            let TypeKind::Union { fields, size, .. } = table.get(*ty).expect("verified union")
            else {
                unreachable!()
            };
            let new_val = stack.pop().expect("stack");
            let _old_union = stack.pop().expect("stack");
            let (bytes, provenance) = encode_union_field(
                table,
                &mut *mem,
                *size as usize,
                fields[*field_idx].ty,
                &new_val,
                source,
            )?;
            stack.push(VmValue::Union {
                ty: *ty,
                bytes,
                provenance,
            });
        }
        InstructionV2::WrapNamed { .. } | InstructionV2::UnwrapNamed { .. } => {}
        _ => unreachable!("values dispatch"),
    }
    Ok(())
}

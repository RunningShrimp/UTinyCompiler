use super::*;

pub(super) fn eval_cast(
    table: &TypeTable,
    mem: &mut MemoryStore,
    value: VmValue,
    to_kind: &TypeKind,
    mode: CastMode,
    source: &SourceSpan,
) -> DiagnosticResult<VmValue> {
    match (mode, value, to_kind) {
        (CastMode::PtrToPtr, VmValue::Pointer { handle }, TypeKind::Pointer { .. }) => {
            Ok(VmValue::Pointer { handle })
        }
        (CastMode::BytesToString, VmValue::Slice { data, len, .. }, TypeKind::String) => {
            if len == 0 || data.is_null() {
                return Ok(VmValue::String { bytes: Vec::new() });
            }
            let raw = mem.read_raw(data, len, 1, source)?.to_vec();
            Ok(VmValue::String { bytes: raw })
        }
        (CastMode::StringToBytes, VmValue::String { bytes }, TypeKind::Slice { elem }) => {
            let len = bytes.len();
            let data = mem.alloc(len, 1, AllocKind::SliceBacking, false, source)?;
            if len > 0 {
                mem.write_raw(data, &bytes, 1, source)?;
            }
            Ok(VmValue::Slice {
                elem_ty: *elem,
                data,
                len,
                cap: len,
            })
        }
        (CastMode::RunesToString, VmValue::Slice { data, len, .. }, TypeKind::String) => {
            let mut out = String::new();
            for i in 0..len {
                let p = PtrHandle {
                    offset: data.offset + (i as i64) * 4,
                    ..data
                };
                let b = mem.read_raw(p, 4, 4, source)?;
                let code = i32::from_le_bytes(b.try_into().unwrap());
                let ch = u32::try_from(code)
                    .ok()
                    .and_then(char::from_u32)
                    .unwrap_or('\u{FFFD}');
                out.push(ch);
            }
            Ok(VmValue::String {
                bytes: out.into_bytes(),
            })
        }
        (CastMode::StringToRunes, VmValue::String { bytes }, TypeKind::Slice { elem }) => {
            let text = String::from_utf8_lossy(&bytes);
            let runes: Vec<i32> = text.chars().map(|c| c as i32).collect();
            let len = runes.len();
            let data = mem.alloc(len * 4, 4, AllocKind::SliceBacking, false, source)?;
            for (i, r) in runes.iter().enumerate() {
                let p = PtrHandle {
                    offset: data.offset + (i as i64) * 4,
                    ..data
                };
                mem.write_raw(p, &r.to_le_bytes(), 4, source)?;
            }
            Ok(VmValue::Slice {
                elem_ty: *elem,
                data,
                len,
                cap: len,
            })
        }
        (
            CastMode::RuneToString,
            VmValue::Int {
                width,
                signed,
                bits,
            },
            TypeKind::String,
        ) => {
            let code = if signed {
                sign_extend(bits, width.bits())
            } else {
                truncate_bits(bits, width.bits()) as i64
            };
            let ch = u32::try_from(code)
                .ok()
                .and_then(char::from_u32)
                .unwrap_or('\u{FFFD}');
            let mut buf = [0_u8; 4];
            let s = ch.encode_utf8(&mut buf);
            Ok(VmValue::String {
                bytes: s.as_bytes().to_vec(),
            })
        }
        (
            CastMode::IntToInt,
            VmValue::Int {
                width: fw,
                signed: fs,
                bits,
            },
            TypeKind::Int {
                width: tw,
                signed: ts,
            },
        ) => Ok(VmValue::Int {
            width: *tw,
            signed: *ts,
            bits: eval_int_cast(fw.bits(), fs, tw.bits(), bits),
        }),
        (
            CastMode::IntToFloat,
            VmValue::Int {
                width: fw,
                signed: fs,
                bits,
            },
            TypeKind::Float {
                width: FloatWidth::F32,
            },
        ) => Ok(VmValue::Float32 {
            bits: eval_int_to_f32(fw.bits(), fs, bits),
        }),
        (
            CastMode::IntToFloat,
            VmValue::Int {
                width: fw,
                signed: fs,
                bits,
            },
            TypeKind::Float {
                width: FloatWidth::F64,
            },
        ) => Ok(VmValue::Float64 {
            bits: eval_int_to_f64(fw.bits(), fs, bits),
        }),
        (CastMode::FloatToIntC11, VmValue::Float32 { bits }, TypeKind::Int { width, signed }) => {
            let out = eval_float_to_int_c11(f64::from(f32::from_bits(bits)), width.bits(), *signed)
                .map_err(|_| {
                    Diagnostic::runtime_fault(
                        "E-VM-FLOAT-TO-INT",
                        "float-to-integer conversion out of range or NaN",
                        "ensure the floating-point value fits within the target integer range",
                        Some(source),
                    )
                })?;
            Ok(VmValue::Int {
                width: *width,
                signed: *signed,
                bits: out,
            })
        }
        (CastMode::FloatToIntC11, VmValue::Float64 { bits }, TypeKind::Int { width, signed }) => {
            let out = eval_float_to_int_c11(f64::from_bits(bits), width.bits(), *signed).map_err(
                |_| {
                    Diagnostic::runtime_fault(
                        "E-VM-FLOAT-TO-INT",
                        "float-to-integer conversion out of range or NaN",
                        "ensure the floating-point value fits within the target integer range",
                        Some(source),
                    )
                },
            )?;
            Ok(VmValue::Int {
                width: *width,
                signed: *signed,
                bits: out,
            })
        }
        (CastMode::FloatToIntGo, VmValue::Float32 { bits }, TypeKind::Int { width, signed }) => {
            Ok(VmValue::Int {
                width: *width,
                signed: *signed,
                bits: eval_float_to_int_go(f64::from(f32::from_bits(bits)), width.bits(), *signed),
            })
        }
        (CastMode::FloatToIntGo, VmValue::Float64 { bits }, TypeKind::Int { width, signed }) => {
            Ok(VmValue::Int {
                width: *width,
                signed: *signed,
                bits: eval_float_to_int_go(f64::from_bits(bits), width.bits(), *signed),
            })
        }
        (
            CastMode::FloatToFloat,
            VmValue::Float32 { bits },
            TypeKind::Float {
                width: FloatWidth::F64,
            },
        ) => Ok(VmValue::Float64 {
            bits: eval_f32_to_f64(bits),
        }),
        (
            CastMode::FloatToFloat,
            VmValue::Float64 { bits },
            TypeKind::Float {
                width: FloatWidth::F32,
            },
        ) => Ok(VmValue::Float32 {
            bits: eval_f64_to_f32(bits),
        }),
        (CastMode::FloatToFloat, same, _) => Ok(same),
        (CastMode::ScalarToBool, val, TypeKind::Bool) => {
            let truthy = match val {
                VmValue::Bool { value } => value,
                VmValue::Int { width, bits, .. } => truncate_bits(bits, width.bits()) != 0,
                VmValue::Float32 { bits } => f32::from_bits(bits) != 0.0,
                VmValue::Float64 { bits } => f64::from_bits(bits) != 0.0,
                VmValue::Complex64 { re_bits, im_bits } => {
                    f32::from_bits(re_bits) != 0.0 || f32::from_bits(im_bits) != 0.0
                }
                VmValue::Complex128 { re_bits, im_bits } => {
                    f64::from_bits(re_bits) != 0.0 || f64::from_bits(im_bits) != 0.0
                }
                VmValue::Pointer { handle } => !handle.is_null(),
                VmValue::FuncPtr { function } => function.is_some(),
                _ => unreachable!(),
            };
            Ok(VmValue::Bool { value: truthy })
        }
        (CastMode::BoolToInt, VmValue::Bool { value }, TypeKind::Int { width, signed }) => {
            Ok(VmValue::Int {
                width: *width,
                signed: *signed,
                bits: u64::from(value),
            })
        }
        (
            CastMode::FloatToComplex,
            VmValue::Float32 { bits },
            TypeKind::Complex {
                elem: FloatWidth::F32,
            },
        ) => Ok(VmValue::Complex64 {
            re_bits: bits,
            im_bits: 0,
        }),
        (
            CastMode::FloatToComplex,
            VmValue::Float32 { bits },
            TypeKind::Complex {
                elem: FloatWidth::F64,
            },
        ) => Ok(VmValue::Complex128 {
            re_bits: eval_f32_to_f64(bits),
            im_bits: 0,
        }),
        (
            CastMode::FloatToComplex,
            VmValue::Float64 { bits },
            TypeKind::Complex {
                elem: FloatWidth::F32,
            },
        ) => Ok(VmValue::Complex64 {
            re_bits: eval_f64_to_f32(bits),
            im_bits: 0,
        }),
        (
            CastMode::FloatToComplex,
            VmValue::Float64 { bits },
            TypeKind::Complex {
                elem: FloatWidth::F64,
            },
        ) => Ok(VmValue::Complex128 {
            re_bits: bits,
            im_bits: 0,
        }),
        (
            CastMode::ComplexToComplex,
            VmValue::Complex64 { re_bits, im_bits },
            TypeKind::Complex {
                elem: FloatWidth::F64,
            },
        ) => Ok(VmValue::Complex128 {
            re_bits: eval_f32_to_f64(re_bits),
            im_bits: eval_f32_to_f64(im_bits),
        }),
        (
            CastMode::ComplexToComplex,
            VmValue::Complex128 { re_bits, im_bits },
            TypeKind::Complex {
                elem: FloatWidth::F32,
            },
        ) => Ok(VmValue::Complex64 {
            re_bits: eval_f64_to_f32(re_bits),
            im_bits: eval_f64_to_f32(im_bits),
        }),
        (CastMode::ChanToDir, VmValue::Chan { elem_ty, chan_id }, TypeKind::Chan { .. }) => {
            Ok(VmValue::Chan { elem_ty, chan_id })
        }
        (CastMode::ComplexToComplex, same, _) => Ok(same),
        _ => {
            let _ = table;
            unreachable!("verified cast combination")
        }
    }
}

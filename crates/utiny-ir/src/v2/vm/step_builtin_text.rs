use super::stack::pop_i64_int;
use super::*;

pub(super) fn step_builtin_text(
    op: &StdlibBuiltinOp,
    stack: &mut Vec<VmValue>,
) -> DiagnosticResult<()> {
    match op {
        StdlibBuiltinOp::FormatI64 => {
            let v = pop_i64_int(stack.pop().expect("stack"));
            stack.push(VmValue::String {
                bytes: v.to_string().into_bytes(),
            });
        }
        StdlibBuiltinOp::FormatU64 => {
            let VmValue::Int { bits, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            stack.push(VmValue::String {
                bytes: bits.to_string().into_bytes(),
            });
        }
        StdlibBuiltinOp::FormatF64 => {
            let VmValue::Float64 { bits } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let x = f64::from_bits(bits);
            let s = if x.is_nan() {
                "NaN".to_owned()
            } else if x.is_infinite() {
                if x.is_sign_positive() {
                    "+Inf".to_owned()
                } else {
                    "-Inf".to_owned()
                }
            } else {
                format!("{x}")
            };
            stack.push(VmValue::String {
                bytes: s.into_bytes(),
            });
        }
        StdlibBuiltinOp::FormatF64Prec => {
            let prec = pop_i64_int(stack.pop().expect("stack")).clamp(0, 32) as usize;
            let VmValue::Float64 { bits } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let x = f64::from_bits(bits);
            let s = if x.is_nan() {
                "nan".to_owned()
            } else if x.is_infinite() {
                if x.is_sign_positive() {
                    "inf".to_owned()
                } else {
                    "-inf".to_owned()
                }
            } else {
                format!("{x:.prec$}")
            };
            stack.push(VmValue::String {
                bytes: s.into_bytes(),
            });
        }
        StdlibBuiltinOp::ParseI64 => {
            let VmValue::String { bytes } = stack.pop().expect("stack") else {
                unreachable!()
            };
            match std::str::from_utf8(&bytes)
                .ok()
                .and_then(|s| s.trim().parse::<i64>().ok())
            {
                Some(v) => {
                    stack.push(VmValue::Int {
                        width: IntWidth::I64,
                        signed: true,
                        bits: v as u64,
                    });
                    stack.push(VmValue::Bool { value: true });
                }
                None => {
                    stack.push(VmValue::Int {
                        width: IntWidth::I64,
                        signed: true,
                        bits: 0,
                    });
                    stack.push(VmValue::Bool { value: false });
                }
            }
        }
        StdlibBuiltinOp::ParseF64 => {
            let VmValue::String { bytes } = stack.pop().expect("stack") else {
                unreachable!()
            };
            match std::str::from_utf8(&bytes)
                .ok()
                .and_then(|s| s.trim().parse::<f64>().ok())
            {
                Some(v) => {
                    stack.push(VmValue::Float64 {
                        bits: canonicalize_f64(v),
                    });
                    stack.push(VmValue::Bool { value: true });
                }
                None => {
                    stack.push(VmValue::Float64 { bits: 0 });
                    stack.push(VmValue::Bool { value: false });
                }
            }
        }
        StdlibBuiltinOp::Utf8CharLen => {
            let VmValue::String { bytes } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let count = String::from_utf8_lossy(&bytes).chars().count() as i64;
            stack.push(VmValue::Int {
                width: IntWidth::I64,
                signed: true,
                bits: count as u64,
            });
        }
        StdlibBuiltinOp::Utf8DecodeChar => {
            let offset = pop_i64_int(stack.pop().expect("stack"));
            let VmValue::String { bytes } = stack.pop().expect("stack") else {
                unreachable!()
            };
            if offset < 0 || (offset as usize) >= bytes.len() {
                stack.push(VmValue::Int {
                    width: IntWidth::I32,
                    signed: false,
                    bits: 0,
                });
                stack.push(VmValue::Int {
                    width: IntWidth::I64,
                    signed: true,
                    bits: 0,
                });
            } else {
                let slice = &bytes[offset as usize..];
                let s = String::from_utf8_lossy(slice);
                let ch = s.chars().next().unwrap_or('\u{FFFD}');
                let width = if std::str::from_utf8(&slice[..ch.len_utf8().min(slice.len())]).is_ok()
                {
                    ch.len_utf8() as i64
                } else {
                    1
                };
                stack.push(VmValue::Int {
                    width: IntWidth::I32,
                    signed: false,
                    bits: u64::from(ch as u32),
                });
                stack.push(VmValue::Int {
                    width: IntWidth::I64,
                    signed: true,
                    bits: width as u64,
                });
            }
        }
        StdlibBuiltinOp::Utf8EncodeChar => {
            let VmValue::Int { bits, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let ch = char::from_u32(bits as u32).unwrap_or('\u{FFFD}');
            let mut buf = [0_u8; 4];
            let s = ch.encode_utf8(&mut buf);
            stack.push(VmValue::String {
                bytes: s.as_bytes().to_vec(),
            });
        }
        _ => unreachable!("text builtin dispatch"),
    }
    Ok(())
}

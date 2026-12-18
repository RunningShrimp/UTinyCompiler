use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    // ------------------------------------------------------------- struct byte ops

    pub(super) fn load_struct_field_bytes(
        &mut self,
        _struct_ty: TypeId,
        slot: &str,
        f: &utiny_ir::v2::types::StructFieldDef,
    ) -> DiagnosticResult<String> {
        if let Some(bf) = &f.bitfield {
            let unit_bits = u32::from(bf.storage_unit_bytes) * 8;
            let unit_ty = format!("i{unit_bits}");
            let g = self.gep_byte_offset(slot, bf.storage_unit_offset);
            let raw = self.v();
            self.line(format!("{raw} = load {unit_ty}, ptr {g}, align 1"));
            let shifted = self.v();
            self.line(format!(
                "{shifted} = lshr {unit_ty} {raw}, {}",
                bf.bit_offset
            ));
            let mask = if bf.bit_width >= unit_bits {
                -1i64 as u64
            } else {
                (1u64 << bf.bit_width) - 1
            };
            let masked = self.v();
            self.line(format!("{masked} = and {unit_ty} {shifted}, {mask}"));
            let f_llvm = self.llvm_ty(f.ty)?;
            let (fbits, fsigned) = self.ctx.int_bits_signed(f.ty)?;
            let _ = fbits;
            let r = self.v();
            if bf.signed && fsigned {
                // sign-extend from bit_width
                let shift_left = 64 - bf.bit_width;
                let wide = self.v();
                self.line(format!("{wide} = zext {unit_ty} {masked} to i64"));
                let sl = self.v();
                self.line(format!("{sl} = shl i64 {wide}, {shift_left}"));
                let sr = self.v();
                self.line(format!("{sr} = ashr i64 {sl}, {shift_left}"));
                self.line(format!("{r} = trunc i64 {sr} to {f_llvm}"));
                Ok(r)
            } else if unit_ty == f_llvm {
                Ok(masked)
            } else {
                self.line(format!("{r} = zext {unit_ty} {masked} to {f_llvm}"));
                Ok(r)
            }
        } else {
            let g = self.gep_byte_offset(slot, f.byte_offset);
            let f_llvm = self.llvm_ty(f.ty)?;
            let align = self.ctx.align_of(f.ty);
            let r = self.v();
            self.line(format!("{r} = load {f_llvm}, ptr {g}, align {align}"));
            Ok(r)
        }
    }

    pub(super) fn store_struct_field_bytes(
        &mut self,
        _struct_ty: TypeId,
        slot: &str,
        f: &utiny_ir::v2::types::StructFieldDef,
        vty: TypeId,
        val: &str,
    ) -> DiagnosticResult<()> {
        if let Some(bf) = &f.bitfield {
            let unit_bits = u32::from(bf.storage_unit_bytes) * 8;
            let unit_ty = format!("i{unit_bits}");
            let g = self.gep_byte_offset(slot, bf.storage_unit_offset);
            let f_llvm = self.llvm_ty(vty)?;
            let z = if f_llvm == unit_ty {
                val.to_owned()
            } else {
                let z = self.v();
                self.line(format!("{z} = zext {f_llvm} {val} to {unit_ty}"));
                z
            };
            let mask_val = if bf.bit_width >= 64 {
                -1i64 as u64
            } else {
                (1u64 << bf.bit_width) - 1
            };
            let m = self.v();
            self.line(format!("{m} = and {unit_ty} {z}, {mask_val}"));
            let shl = self.v();
            self.line(format!("{shl} = shl {unit_ty} {m}, {}", bf.bit_offset));
            let keep_mask = !(mask_val << bf.bit_offset);
            let old = self.v();
            self.line(format!("{old} = load {unit_ty}, ptr {g}, align 1"));
            let cleared = self.v();
            self.line(format!("{cleared} = and {unit_ty} {old}, {keep_mask}"));
            let merged = self.v();
            self.line(format!("{merged} = or {unit_ty} {cleared}, {shl}"));
            self.line(format!("store {unit_ty} {merged}, ptr {g}, align 1"));
        } else {
            let g = self.gep_byte_offset(slot, f.byte_offset);
            let f_llvm = self.llvm_ty(f.ty)?;
            let align = self.ctx.align_of(f.ty);
            self.line(format!("store {f_llvm} {val}, ptr {g}, align {align}"));
        }
        Ok(())
    }

    // ------------------------------------------------------------- defer frame

    pub(super) fn emit_defer_frame_setup(&mut self, recover_block: usize) -> DiagnosticResult<()> {
        self.rt_str_fn("utiny_frame_push", "ptr", &["ptr"]);
        self.em.decl("declare i32 @setjmp(ptr) returns_twice");
        let jb = self.v();
        self.line(format!("{jb} = alloca [1024 x i8], align 16"));
        let f = self.v();
        self.line(format!("{f} = call ptr @utiny_frame_push(ptr {jb})"));
        let c = self.v();
        self.line(format!("{c} = call i32 @setjmp(ptr {jb}) returns_twice"));
        let isrec = self.v();
        self.line(format!("{isrec} = icmp eq i32 {c}, 1"));
        self.line(format!(
            "br i1 {isrec}, label %defer_recover, label %defer_body"
        ));
        let _ = writeln!(self.out, "defer_recover:");
        self.line(format!("br label %bb{recover_block}"));
        let _ = writeln!(self.out, "defer_body:");
        let _ = f;
        Ok(())
    }

    // ------------------------------------------------------------- terminators

    pub(super) fn emit_terminator(&mut self, term: &TerminatorV2) -> DiagnosticResult<()> {
        match term {
            TerminatorV2::Return { count } => {
                // RAII frame drain (VM: `Return` drains ALL remaining cleanups of the frame)
                if self.needs_cleanup_frame {
                    if let Some(slot) = self.cleanup_marker_slot.clone() {
                        self.rt_str_fn("utiny_cleanup_frame_exit", "void", &["ptr"]);
                        let m = self.v();
                        self.line(format!("{m} = load ptr, ptr {slot}, align 8"));
                        self.line(format!("call void @utiny_cleanup_frame_exit(ptr {m})"));
                    }
                }
                // frame chain hygiene for functions with a registered defer frame
                if self.has_defer_frame {
                    self.rt_str_fn("utiny_frame_pop", "void", &[]);
                    self.line("call void @utiny_frame_pop()");
                }
                if *count == 0 {
                    self.line("ret void");
                    return Ok(());
                }
                let mut vals = Vec::with_capacity(*count);
                for _ in 0..*count {
                    vals.push(self.pop()?);
                }
                vals.reverse();
                if *count == 1 {
                    let (ty, v) = &vals[0];
                    let lt = self.ctx.ty(*ty)?;
                    self.line(format!("ret {lt} {v}"));
                } else {
                    let results: Vec<TypeId> = vals.iter().map(|(t, _)| *t).collect();
                    let ret = self.ctx.ret_ty(&results)?;
                    let mut cur = "undef".to_owned();
                    for (i, (ty, v)) in vals.iter().enumerate() {
                        let lt = self.ctx.ty(*ty)?;
                        let n = self.v();
                        self.line(format!("{n} = insertvalue {ret} {cur}, {lt} {v}, {i}"));
                        cur = n;
                    }
                    self.line(format!("ret {ret} {cur}"));
                }
            }
            TerminatorV2::Jump { target } => {
                self.line(format!("br label %bb{target}"));
            }
            TerminatorV2::Branch { if_true, if_false } => {
                let (_, cond) = self.pop()?;
                self.line(format!(
                    "br i1 {cond}, label %bb{if_true}, label %bb{if_false}"
                ));
            }
            TerminatorV2::AsmGoto { .. } => {
                return Err(native_codegen_error(
                    "E-NATIVE-ASM",
                    "`asm goto` control flow is not representable in the llvm-ir backend",
                    "emit through c11-emit (c11-native profile) instead; the labeled asm instruction of this block is refused the same way",
                ));
            }
        }
        Ok(())
    }
}

// ============================================================================
// Utilities
// ============================================================================

pub(super) fn collect_local_tys(
    f: &FunctionIrV2,
    table: &TypeTable,
) -> DiagnosticResult<Vec<Option<TypeId>>> {
    let mut locals: Vec<Option<TypeId>> = f.params.iter().map(|&p| Some(p)).collect();
    for inst in f.blocks.iter().flat_map(|b| &b.instructions) {
        if let InstructionV2::Local(slot, ty) = *inst {
            if slot >= locals.len() {
                locals.resize(slot + 1, None);
            }
            locals[slot] = Some(ty);
        }
    }
    let _ = table;
    Ok(locals)
}

pub(super) fn mask_bits(bits: u64, width: u8) -> u64 {
    if width >= 64 {
        bits
    } else {
        bits & ((1u64 << width) - 1)
    }
}

pub(super) fn sign_bit_value(width: u8) -> i128 {
    match width {
        8 => i128::from(i8::MIN),
        16 => i128::from(i16::MIN),
        32 => i128::from(i32::MIN),
        _ => i128::from(i64::MIN),
    }
}

pub(super) fn float_hex_const(width: FloatWidth, bits: u64) -> String {
    match width {
        // LLVM hexadecimal float constants for `float` use the 16-digit DOUBLE
        // bit pattern (the value must be exactly representable as f32; f32->f64
        // widening is exact for every IEEE-754 single, including qNaN payloads).
        FloatWidth::F32 => {
            let v64 = f64::from(f32::from_bits(bits as u32));
            format!("0x{:016X}", v64.to_bits())
        }
        FloatWidth::F64 => format!("0x{bits:016X}"),
    }
}

pub(super) fn float_int_bounds(
    from_width: FloatWidth,
    tbits: u8,
    tsigned: bool,
) -> (String, String) {
    // Valid C11 float->int range: min (exclusive lower guard) and max+1 (exclusive).
    // Constants must be exactly representable in the SOURCE float width:
    // - f64 (53-bit mantissa): tight decimal bounds are exact;
    // - f32 (24-bit mantissa): only power-of-two bounds are exactly representable,
    //   and they coincide with the exact safe range at f32 granularity.
    let tight = matches!(from_width, FloatWidth::F64);
    let min = if tsigned {
        if tight {
            match tbits {
                8 => "-129.0".to_owned(),
                16 => "-32769.0".to_owned(),
                32 => "-2147483649.0".to_owned(),
                _ => "-9223372036854775809.0".to_owned(),
            }
        } else {
            match tbits {
                8 => "-128.0".to_owned(),
                16 => "-32768.0".to_owned(),
                32 => "-2147483648.0".to_owned(),
                _ => "-9223372036854775808.0".to_owned(),
            }
        }
    } else {
        "-1.0".to_owned()
    };
    let max_plus_1 = if tsigned {
        match tbits {
            8 => "128.0".to_owned(),
            16 => "32768.0".to_owned(),
            32 => "2147483648.0".to_owned(),
            _ => "9223372036854775808.0".to_owned(),
        }
    } else {
        match tbits {
            8 => "256.0".to_owned(),
            16 => "65536.0".to_owned(),
            32 => "4294967296.0".to_owned(),
            _ => "18446744073709551616.0".to_owned(),
        }
    };
    (min, max_plus_1)
}

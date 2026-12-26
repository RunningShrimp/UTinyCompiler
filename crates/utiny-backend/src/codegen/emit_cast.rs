use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    pub(super) fn emit_cast(
        &mut self,
        from: TypeId,
        to: TypeId,
        mode: CastMode,
        _source: &utiny_core::diagnostic::SourceSpan,
    ) -> DiagnosticResult<()> {
        let (_, v) = self.pop()?;
        let from_r = self.ctx.resolved(from);
        let to_r = self.ctx.resolved(to);
        let to_llvm = self.llvm_ty(to_r)?;
        match mode {
            CastMode::IntToInt => {
                let (fbits, fsigned) = self.ctx.int_bits_signed(from_r)?;
                let (tbits, _) = self.ctx.int_bits_signed(to_r)?;
                let from_llvm = self.llvm_ty(from_r)?;
                let r = self.v();
                if tbits < fbits {
                    self.line(format!("{r} = trunc {from_llvm} {v} to {to_llvm}"));
                } else if tbits > fbits {
                    if fsigned {
                        self.line(format!("{r} = sext {from_llvm} {v} to {to_llvm}"));
                    } else {
                        self.line(format!("{r} = zext {from_llvm} {v} to {to_llvm}"));
                    }
                } else {
                    self.push(to_r, v);
                    return Ok(());
                }
                self.push(to_r, r);
            }
            CastMode::IntToFloat => {
                let (_, fsigned) = self.ctx.int_bits_signed(from_r)?;
                let from_llvm = self.llvm_ty(from_r)?;
                let r = self.v();
                if fsigned {
                    self.line(format!("{r} = sitofp {from_llvm} {v} to {to_llvm}"));
                } else {
                    self.line(format!("{r} = uitofp {from_llvm} {v} to {to_llvm}"));
                }
                self.push(to_r, r);
            }
            CastMode::FloatToIntC11 => {
                let from_llvm = self.llvm_ty(from_r)?;
                let from_width = match self.ctx.kind(from_r)? {
                    TypeKind::Float { width } => *width,
                    _ => unreachable!(),
                };
                let (tbits, tsigned) = self.ctx.int_bits_signed(to_r)?;
                if self.em.opts.safety_checks {
                    let (min_fp, max_fp) = float_int_bounds(from_width, tbits, tsigned);
                    let c1 = self.v();
                    self.line(format!("{c1} = fcmp oge {from_llvm} {v}, {min_fp}"));
                    let c2 = self.v();
                    self.line(format!("{c2} = fcmp olt {from_llvm} {v}, {max_fp}"));
                    let c3 = self.v();
                    self.line(format!("{c3} = and i1 {c1}, {c2}"));
                    self.guard(c3, "utiny_rt_trap_cast");
                }
                let r = self.v();
                if tsigned {
                    self.line(format!("{r} = fptosi {from_llvm} {v} to {to_llvm}"));
                } else {
                    self.line(format!("{r} = fptoui {from_llvm} {v} to {to_llvm}"));
                }
                self.push(to_r, r);
            }
            CastMode::FloatToIntGo => {
                let from_llvm = self.llvm_ty(from_r)?;
                let from_width = match self.ctx.kind(from_r)? {
                    TypeKind::Float { width } => *width,
                    _ => unreachable!(),
                };
                let (tbits, tsigned) = self.ctx.int_bits_signed(to_r)?;
                let (min_fp, max_fp) = float_int_bounds(from_width, tbits, tsigned);
                let isnan = self.v();
                self.line(format!("{isnan} = fcmp uno {from_llvm} {v}, {v}"));
                let lo = self.v();
                self.line(format!("{lo} = fcmp olt {from_llvm} {v}, {min_fp}"));
                let hi = self.v();
                self.line(format!("{hi} = fcmp oge {from_llvm} {v}, {max_fp}"));
                let min_c = go_int_min_const(tbits, tsigned);
                let max_c = go_int_max_const(tbits, tsigned);
                // convert for the in-range case
                let conv = self.v();
                if tsigned {
                    self.line(format!("{conv} = fptosi {from_llvm} {v} to {to_llvm}"));
                } else {
                    self.line(format!("{conv} = fptoui {from_llvm} {v} to {to_llvm}"));
                }
                let s1b = self.v();
                self.line(format!(
                    "{s1b} = select i1 {lo}, {to_llvm} {min_c}, {to_llvm} {conv}"
                ));
                let s2 = self.v();
                self.line(format!(
                    "{s2} = select i1 {hi}, {to_llvm} {max_c}, {to_llvm} {s1b}"
                ));
                let s3 = self.v();
                self.line(format!(
                    "{s3} = select i1 {isnan}, {to_llvm} 0, {to_llvm} {s2}"
                ));
                self.push(to_r, s3);
            }
            CastMode::FloatToFloat => {
                let from_llvm = self.llvm_ty(from_r)?;
                let to_width = match self.ctx.kind(to_r)? {
                    TypeKind::Float { width } => *width,
                    _ => unreachable!(),
                };
                let from_width = match self.ctx.kind(from_r)? {
                    TypeKind::Float { width } => *width,
                    _ => unreachable!(),
                };
                if from_width == to_width {
                    self.push(to_r, v);
                    return Ok(());
                }
                let r = self.v();
                match (from_width, to_width) {
                    (FloatWidth::F64, FloatWidth::F32) => {
                        self.line(format!("{r} = fptrunc {from_llvm} {v} to {to_llvm}"));
                        let c = self.canon_nan(&r, FloatWidth::F32);
                        self.push(to_r, c);
                    }
                    _ => {
                        self.line(format!("{r} = fpext {from_llvm} {v} to {to_llvm}"));
                        self.push(to_r, r);
                    }
                }
            }
            CastMode::ScalarToBool => {
                let from_llvm = self.llvm_ty(from_r)?;
                let r = self.v();
                match self.ctx.kind(from_r)? {
                    TypeKind::Float { .. } => {
                        self.line(format!("{r} = fcmp une {from_llvm} {v}, 0.0"));
                    }
                    TypeKind::Complex { elem } => {
                        let ft = match elem {
                            FloatWidth::F32 => "float",
                            FloatWidth::F64 => "double",
                        };
                        let re = self.v();
                        self.line(format!("{re} = extractvalue {from_llvm} {v}, 0"));
                        let im = self.v();
                        self.line(format!("{im} = extractvalue {from_llvm} {v}, 1"));
                        let cre = self.v();
                        self.line(format!("{cre} = fcmp une {ft} {re}, 0.0"));
                        let cim = self.v();
                        self.line(format!("{cim} = fcmp une {ft} {im}, 0.0"));
                        self.line(format!("{r} = or i1 {cre}, {cim}"));
                    }
                    TypeKind::Pointer { .. }
                    | TypeKind::Func {
                        is_closure: false, ..
                    } => {
                        // `if (ptr)` truthiness is `ptr != null` (LLVM requires the
                        // null literal, not integer `0`, for a pointer comparison).
                        self.line(format!("{r} = icmp ne {from_llvm} {v}, null"));
                    }
                    _ => {
                        self.line(format!("{r} = icmp ne {from_llvm} {v}, 0"));
                    }
                }
                self.push(to_r, r);
            }
            CastMode::BoolToInt => {
                let r = self.v();
                self.line(format!("{r} = zext i1 {v} to {to_llvm}"));
                self.push(to_r, r);
            }
            CastMode::FloatToComplex => {
                let from_width = match self.ctx.kind(from_r)? {
                    TypeKind::Float { width } => *width,
                    _ => unreachable!(),
                };
                let to_width = match self.ctx.kind(to_r)? {
                    TypeKind::Complex { elem } => *elem,
                    _ => unreachable!(),
                };
                let ft = match to_width {
                    FloatWidth::F32 => "float",
                    FloatWidth::F64 => "double",
                };
                let re = match (from_width, to_width) {
                    (FloatWidth::F32, FloatWidth::F64) => {
                        let c = self.v();
                        self.line(format!("{c} = fpext float {v} to double"));
                        c
                    }
                    (FloatWidth::F64, FloatWidth::F32) => {
                        let c = self.v();
                        self.line(format!("{c} = fptrunc double {v} to float"));
                        self.canon_nan(&c, FloatWidth::F32)
                    }
                    _ => v,
                };
                let a = self.v();
                self.line(format!("{a} = insertvalue {to_llvm} undef, {ft} {re}, 0"));
                let b = self.v();
                self.line(format!("{b} = insertvalue {to_llvm} {a}, {ft} 0.0, 1"));
                self.push(to_r, b);
            }
            CastMode::ComplexToComplex => {
                let from_width = match self.ctx.kind(from_r)? {
                    TypeKind::Complex { elem } => *elem,
                    _ => unreachable!(),
                };
                let to_width = match self.ctx.kind(to_r)? {
                    TypeKind::Complex { elem } => *elem,
                    _ => unreachable!(),
                };
                if from_width == to_width {
                    self.push(to_r, v);
                    return Ok(());
                }
                let fft = match from_width {
                    FloatWidth::F32 => "float",
                    FloatWidth::F64 => "double",
                };
                let tft = match to_width {
                    FloatWidth::F32 => "float",
                    FloatWidth::F64 => "double",
                };
                let conv = if matches!((from_width, to_width), (FloatWidth::F64, FloatWidth::F32)) {
                    "fptrunc"
                } else {
                    "fpext"
                };
                let from_llvm = self.llvm_ty(from_r)?;
                let re = self.v();
                self.line(format!("{re} = extractvalue {from_llvm} {v}, 0"));
                let im = self.v();
                self.line(format!("{im} = extractvalue {from_llvm} {v}, 1"));
                let re2 = self.v();
                self.line(format!("{re2} = {conv} {fft} {re} to {tft}"));
                let im2 = self.v();
                self.line(format!("{im2} = {conv} {fft} {im} to {tft}"));
                let a = self.v();
                self.line(format!("{a} = insertvalue {to_llvm} undef, {tft} {re2}, 0"));
                let b = self.v();
                self.line(format!("{b} = insertvalue {to_llvm} {a}, {tft} {im2}, 1"));
                self.push(to_r, b);
            }
            CastMode::PtrToPtr => self.push(to_r, v),
            CastMode::PtrToInt => {
                let from_llvm = self.llvm_ty(from_r)?;
                let r = self.v();
                self.line(format!("{r} = ptrtoint {from_llvm} {v} to {to_llvm}"));
                self.push(to_r, r);
            }
            CastMode::StrToPtr => {
                // ConstString lowers to a {ptr, i64} fat value; a char* view is its address field.
                let fat = self.llvm_ty(from_r)?;
                let r = self.v();
                self.line(format!("{r} = extractvalue {fat} {v}, 0"));
                self.push(to_r, r);
            }
            CastMode::IntToPtr => {
                let from_llvm = self.llvm_ty(from_r)?;
                let r = self.v();
                self.line(format!("{r} = inttoptr {from_llvm} {v} to {to_llvm}"));
                self.push(to_r, r);
            }
            CastMode::BytesToString => self.emit_bytes_to_string(&v, to_r),
            CastMode::StringToBytes => self.emit_string_to_bytes(&v, to_r),
            CastMode::RunesToString => {
                // pops []rune slice -> build UTF-8 string via rt_core helper
                self.rt_str_fn("utiny_runes_to_str", "{ptr, i64}", &["ptr", "i64"]);
                let sp = self.v();
                self.line(format!("{sp} = extractvalue {{ptr, i64, i64}} {v}, 0"));
                let sl = self.v();
                self.line(format!("{sl} = extractvalue {{ptr, i64, i64}} {v}, 1"));
                let r = self.v();
                self.line(format!(
                    "{r} = call {{ptr, i64}} @utiny_runes_to_str(ptr {sp}, i64 {sl})"
                ));
                self.push(to_r, r);
            }
            CastMode::StringToRunes => {
                // 24-byte slice results are passed through an explicit out-pointer
                // (ABI-safe on arm64 & x86_64; avoids sret vs register-return mismatch).
                self.rt_str_fn("utiny_str_to_runes", "void", &["{ptr, i64}", "ptr"]);
                let slot = self.v();
                self.line(format!("{slot} = alloca {{ptr, i64, i64}}, align 8"));
                self.line(format!(
                    "call void @utiny_str_to_runes({{ptr, i64}} {v}, ptr {slot})"
                ));
                let r = self.v();
                self.line(format!("{r} = load {{ptr, i64, i64}}, ptr {slot}, align 8"));
                self.push(to_r, r);
            }
            CastMode::RuneToString => {
                self.rt_str_fn("utiny_utf8_encode", "{ptr, i64}", &["i32"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call {{ptr, i64}} @utiny_utf8_encode(i32 {v})"
                ));
                self.push(to_r, r);
            }
            CastMode::ChanToDir => {
                // Channel directionality is checked statically; the native handle is `ptr`.
                self.push(to_r, v);
            }
        }
        Ok(())
    }
}

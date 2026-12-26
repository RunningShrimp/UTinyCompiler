use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    // ------------------------------------------------------------- builtins

    pub(super) fn emit_builtin(
        &mut self,
        op: StdlibBuiltinOp,
        aux_ty: Option<TypeId>,
        _source: &utiny_base::diagnostic::SourceSpan,
    ) -> DiagnosticResult<()> {
        match op {
            StdlibBuiltinOp::WriteStdoutByte => {
                let (ity, v) = self.pop()?;
                let v32 = self.widen_i32(ity, &v)?;
                self.em.decl("declare i32 @putchar(i32)");
                self.line(format!("call i32 @putchar(i32 {v32})"));
                let i32_ty = self.find_int_ty(IntWidth::I32, true)?;
                self.push(i32_ty, v32);
            }
            StdlibBuiltinOp::WriteStdoutStr | StdlibBuiltinOp::WriteStderrStr => {
                let (_, s) = self.pop()?;
                let sp = self.v();
                self.line(format!("{sp} = extractvalue {{ptr, i64}} {s}, 0"));
                let sl = self.v();
                self.line(format!("{sl} = extractvalue {{ptr, i64}} {s}, 1"));
                self.em.decl("declare i64 @fwrite(ptr, i64, i64, ptr)");
                let stream_global = stdout_global(
                    &self.em.triple,
                    matches!(op, StdlibBuiltinOp::WriteStderrStr),
                );
                self.em
                    .decl(format!("@\"{stream_global}\" = external global ptr"));
                let sg = self.v();
                self.line(format!("{sg} = load ptr, ptr @\"{stream_global}\""));
                self.line(format!(
                    "call i64 @fwrite(ptr {sp}, i64 1, i64 {sl}, ptr {sg})"
                ));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, sl);
            }
            StdlibBuiltinOp::AllocBytes => {
                let (ity, v) = self.pop()?;
                let v64 = self.widen_i64(ity, &v)?;
                self.em.decl_malloc();
                let sz = self.v();
                self.line(format!("{sz} = call i64 @llvm.umax.i64(i64 {v64}, i64 1)"));
                self.em.decl("declare i64 @llvm.umax.i64(i64, i64)");
                let p = self.v();
                self.line(format!("{p} = call ptr @malloc(i64 {sz})"));
                self.push(aux_ty.unwrap_or(TypeId(13)), p);
            }
            StdlibBuiltinOp::ReallocBytes => {
                let (ity, sz) = self.pop()?;
                let (_, p) = self.pop()?;
                let sz64 = self.widen_i64(ity, &sz)?;
                self.em.decl("declare ptr @realloc(ptr, i64)");
                let r = self.v();
                self.line(format!("{r} = call ptr @realloc(ptr {p}, i64 {sz64})"));
                self.push(aux_ty.unwrap_or(TypeId(13)), r);
            }
            StdlibBuiltinOp::FreeBytes => {
                let (_, p) = self.pop()?;
                self.em.decl("declare void @free(ptr)");
                self.line(format!("call void @free(ptr {p})"));
            }
            StdlibBuiltinOp::MemCopy => {
                let (nty, n) = self.pop()?;
                let (_, src) = self.pop()?;
                let (_, dst) = self.pop()?;
                let n64 = self.widen_i64(nty, &n)?;
                self.em.decl("declare ptr @memcpy(ptr, ptr, i64)");
                self.line(format!("call ptr @memcpy(ptr {dst}, ptr {src}, i64 {n64})"));
                self.push(aux_ty.unwrap_or(TypeId(13)), dst);
            }
            StdlibBuiltinOp::MathSqrt
            | StdlibBuiltinOp::MathFloor
            | StdlibBuiltinOp::MathCeil
            | StdlibBuiltinOp::MathFabs
            | StdlibBuiltinOp::MathSin
            | StdlibBuiltinOp::MathCos
            | StdlibBuiltinOp::MathLog
            | StdlibBuiltinOp::MathExp
            | StdlibBuiltinOp::MathTan
            | StdlibBuiltinOp::MathRound
            | StdlibBuiltinOp::MathTrunc => {
                let (_, a) = self.pop()?;
                let name = match op {
                    StdlibBuiltinOp::MathSqrt => "sqrt",
                    StdlibBuiltinOp::MathFloor => "floor",
                    StdlibBuiltinOp::MathCeil => "ceil",
                    StdlibBuiltinOp::MathFabs => "fabs",
                    StdlibBuiltinOp::MathSin => "sin",
                    StdlibBuiltinOp::MathCos => "cos",
                    StdlibBuiltinOp::MathLog => "log",
                    StdlibBuiltinOp::MathExp => "exp",
                    StdlibBuiltinOp::MathTan => "tan",
                    StdlibBuiltinOp::MathRound => "round",
                    StdlibBuiltinOp::MathTrunc => "trunc",
                    _ => unreachable!(),
                };
                self.em.decl(format!("declare double @{name}(double)"));
                let r = self.v();
                self.line(format!("{r} = call double @{name}(double {a})"));
                let c = self.canon_nan(&r, FloatWidth::F64);
                let f64_ty = TypeId(11);
                self.push(f64_ty, c);
            }
            StdlibBuiltinOp::MathPow | StdlibBuiltinOp::MathFmod | StdlibBuiltinOp::MathAtan2 => {
                let (_, b) = self.pop()?;
                let (_, a) = self.pop()?;
                let name = match op {
                    StdlibBuiltinOp::MathPow => "pow",
                    StdlibBuiltinOp::MathFmod => "fmod",
                    StdlibBuiltinOp::MathAtan2 => "atan2",
                    _ => unreachable!(),
                };
                self.em
                    .decl(format!("declare double @{name}(double, double)"));
                let r = self.v();
                self.line(format!("{r} = call double @{name}(double {a}, double {b})"));
                let c = self.canon_nan(&r, FloatWidth::F64);
                self.push(TypeId(11), c);
            }
            StdlibBuiltinOp::FormatI64 => {
                let (ity, v) = self.pop()?;
                let v64 = self.widen_i64(ity, &v)?;
                self.rt_str_fn("utiny_format_i64", "{ptr, i64}", &["i64"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call {{ptr, i64}} @utiny_format_i64(i64 {v64})"
                ));
                self.push(TypeId(14), r);
            }
            StdlibBuiltinOp::FormatU64 => {
                let (_, v) = self.pop()?;
                let to = self.llvm_ty(TypeId(9))?;
                let mut val = v;
                if to != "i64" {
                    let r = self.v();
                    let from_ty = self.pop().map(|x| x.0).unwrap_or(TypeId(9));
                    let _ = from_ty;
                    self.line(format!("{r} = zext i32 {val} to i64"));
                    val = r;
                }
                self.rt_str_fn("utiny_format_u64", "{ptr, i64}", &["i64"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call {{ptr, i64}} @utiny_format_u64(i64 {val})"
                ));
                self.push(TypeId(14), r);
            }
            StdlibBuiltinOp::FormatF64 => {
                let (_, v) = self.pop()?;
                self.rt_str_fn("utiny_format_f64", "{ptr, i64}", &["double"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call {{ptr, i64}} @utiny_format_f64(double {v})"
                ));
                self.push(TypeId(14), r);
            }
            StdlibBuiltinOp::FormatF64Prec => {
                let (pty, pv) = self.pop()?;
                let (_, v) = self.pop()?;
                let p32 = self.widen_i32(pty, &pv)?;
                self.rt_str_fn("utiny_format_f64_prec", "{ptr, i64}", &["double", "i32"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call {{ptr, i64}} @utiny_format_f64_prec(double {v}, i32 {p32})"
                ));
                self.push(TypeId(14), r);
            }
            StdlibBuiltinOp::ParseI64 => {
                let (_, s) = self.pop()?;
                self.rt_str_fn("utiny_parse_i64", "{i64, i1}", &["{ptr, i64}"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call {{i64, i1}} @utiny_parse_i64({{ptr, i64}} {s})"
                ));
                let iv = self.v();
                self.line(format!("{iv} = extractvalue {{i64, i1}} {r}, 0"));
                let ok = self.v();
                self.line(format!("{ok} = extractvalue {{i64, i1}} {r}, 1"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, iv);
                self.push(TypeId(1), ok);
            }
            StdlibBuiltinOp::ParseF64 => {
                let (_, s) = self.pop()?;
                self.rt_str_fn("utiny_parse_f64", "{double, i1}", &["{ptr, i64}"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call {{double, i1}} @utiny_parse_f64({{ptr, i64}} {s})"
                ));
                let fv = self.v();
                self.line(format!("{fv} = extractvalue {{double, i1}} {r}, 0"));
                let ok = self.v();
                self.line(format!("{ok} = extractvalue {{double, i1}} {r}, 1"));
                self.push(TypeId(11), fv);
                self.push(TypeId(1), ok);
            }
            StdlibBuiltinOp::Utf8CharLen => {
                let (_, s) = self.pop()?;
                self.rt_str_fn("utiny_utf8_len", "i64", &["{ptr, i64}"]);
                let r = self.v();
                self.line(format!("{r} = call i64 @utiny_utf8_len({{ptr, i64}} {s})"));
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(i64_ty, r);
            }
            StdlibBuiltinOp::Utf8DecodeChar => {
                let (ity, iv) = self.pop()?;
                let (_, s) = self.pop()?;
                let off = self.widen_i64(ity, &iv)?;
                self.rt_str_fn("utiny_utf8_decode", "{i32, i64}", &["{ptr, i64}", "i64"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call {{i32, i64}} @utiny_utf8_decode({{ptr, i64}} {s}, i64 {off})"
                ));
                let cp = self.v();
                self.line(format!("{cp} = extractvalue {{i32, i64}} {r}, 0"));
                let w = self.v();
                self.line(format!("{w} = extractvalue {{i32, i64}} {r}, 1"));
                let u32_ty = self.find_int_ty(IntWidth::I32, false)?;
                let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
                self.push(u32_ty, cp);
                self.push(i64_ty, w);
            }
            StdlibBuiltinOp::Utf8EncodeChar => {
                let (ity, v) = self.pop()?;
                let v32 = self.widen_i32(ity, &v)?;
                self.rt_str_fn("utiny_utf8_encode", "{ptr, i64}", &["i32"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call {{ptr, i64}} @utiny_utf8_encode(i32 {v32})"
                ));
                self.push(TypeId(14), r);
            }
        }
        Ok(())
    }

    pub(super) fn widen_i32(&mut self, from_ty: TypeId, val: &str) -> DiagnosticResult<String> {
        let resolved = self.ctx.resolved(from_ty);
        let it = self.llvm_ty(resolved)?;
        if it == "i32" {
            return Ok(val.to_owned());
        }
        let r = self.v();
        match self.ctx.kind(resolved)? {
            TypeKind::Int { signed, .. } => {
                if *signed {
                    self.line(format!("{r} = sext {it} {val} to i32"));
                } else {
                    self.line(format!("{r} = zext {it} {val} to i32"));
                }
            }
            TypeKind::Bool => {
                self.line(format!("{r} = zext i1 {val} to i32"));
            }
            _ => {
                self.line(format!("{r} = trunc {it} {val} to i32"));
            }
        }
        Ok(r)
    }
}
